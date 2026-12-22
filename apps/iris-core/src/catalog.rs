//! Managed files are selected exclusively from the embedded, pinned catalog.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

static PACKS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let mut entries: Vec<Value> =
        serde_json::from_str(include_str!("../../backend/app/model_manager/catalog.json")).unwrap();
    entries
        .extend(serde_json::from_str::<Vec<Value>>(include_str!("native-catalog.json")).unwrap());
    entries
});
fn files(pack: &Value) -> &[Value] {
    pack["files"].as_array().unwrap()
}
fn total(pack: &Value) -> u64 {
    files(pack)
        .iter()
        .map(|f| f["size_bytes"].as_u64().unwrap())
        .sum()
}
fn lookup(id: &str) -> Result<&'static Value> {
    PACKS
        .iter()
        .find(|p| p["id"] == id)
        .context("Unknown model")
}
fn path(root: &Path, p: &Value, f: &Value) -> Result<PathBuf> {
    let mut out = root.to_owned();
    for part in [
        p["relative_path"].as_str().unwrap(),
        f["path"].as_str().unwrap(),
    ]
    .into_iter()
    .flat_map(|x| x.split('/'))
    {
        ensure!(
            !part.is_empty() && part != "." && part != ".." && !part.contains(['\\', ':']),
            "Invalid catalog path"
        );
        out.push(part);
        match fs::symlink_metadata(&out) {
            Ok(m) => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(m.file_attributes() & 0x400 == 0, "Reparse point");
                }
                ensure!(!m.is_symlink(), "Symlink");
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(out)
}
fn verify(file: &Path, f: &Value, cancel: &CancellationToken) -> Result<bool> {
    if !file.is_file() || file.metadata()?.len() != f["size_bytes"].as_u64().unwrap() {
        return Ok(false);
    }
    let mut input = fs::File::open(file)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    loop {
        ensure!(!cancel.is_cancelled(), "Cancelled");
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(format!("{:x}", hash.finalize()) == f["sha256"])
}
pub fn remove(root: &Path, id: &str) -> Result<()> {
    let p = lookup(id)?;
    for f in files(p) {
        let file = path(root, p, f)?;
        if verify(&file, f, &CancellationToken::new())? {
            fs::remove_file(file)?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Job {
    status: &'static str,
    done: u64,
    cancel: CancellationToken,
}
#[derive(Default, Clone)]
pub struct Catalog(Arc<Mutex<HashMap<String, Job>>>);
impl Catalog {
    pub fn close(&self) {
        for job in self.0.lock().unwrap().values() {
            job.cancel.cancel();
        }
    }

    pub fn list(&self, root: &Path) -> Value {
        Value::Array(
            PACKS
                .iter()
                .map(|p| self.run(root, p["id"].as_str().unwrap(), "list").unwrap())
                .collect(),
        )
    }
    pub fn run(&self, root: &Path, id: &str, action: &str) -> Result<Value> {
        let p = lookup(id)?;
        let mut jobs = self.0.lock().unwrap();
        let job = jobs.entry(id.to_owned()).or_default();
        let busy = matches!(job.status, "downloading" | "verifying");
        if action == "cancel" && busy {
            job.cancel.cancel();
        }
        if job.status.is_empty() || (action == "install" && !busy) {
            let download = action == "install";
            *job = Job {
                status: if download { "downloading" } else { "verifying" },
                ..Job::default()
            };
            let token = job.cancel.clone();
            let root = root.to_owned();
            let state = self.clone();
            let id = id.to_owned();
            // Hashing and synchronous filesystem operations stay off the HTTP executor.
            tokio::task::spawn_blocking(move || {
                let result = tokio::runtime::Handle::current()
                    .block_on(state.transfer(&root, p, &id, &token, download));
                let mut jobs = state.0.lock().unwrap();
                let job = jobs.get_mut(&id).unwrap();
                job.status = match result {
                    Ok(true) => "installed",
                    _ if token.is_cancelled() => "cancelled",
                    Ok(false) => "not_installed",
                    Err(_) => "failed",
                };
            });
        }
        let mut item = p.clone();
        item.as_object_mut().unwrap().remove("files");
        let sha_summary = files(p)
            .first()
            .and_then(|f| f["sha256"].as_str())
            .unwrap_or("")
            .to_owned();
        let rel = p["relative_path"].as_str().unwrap_or("");
        item["version"] = json!(p["revision"].as_str().or_else(|| p["version"].as_str()).unwrap_or("1"));
        item["location"] = json!(if job.status == "installed" && !rel.is_empty() {
            Some(root.join(rel).to_string_lossy().into_owned())
        } else {
            None
        });
        item["sha256"] = json!(sha_summary);
        item["restart_required"] = json!(id.contains("e5"));
        item["size_bytes"] = json!(total(p));
        item["total_bytes"] = json!(total(p));
        item["downloaded_bytes"] = json!(job.done);
        item["status"] = json!(job.status);
        item["installed"] = json!(job.status == "installed");
        if job.status == "failed" {
            item["error"] = json!(
                "Не удалось проверить или загрузить файлы. Проверьте сеть и свободное место и повторите попытку."
            );
        }
        Ok(item)
    }
    async fn transfer(
        &self,
        root: &Path,
        p: &Value,
        id: &str,
        token: &CancellationToken,
        download: bool,
    ) -> Result<bool> {
        let mut client = None;
        for f in files(p) {
            ensure!(!token.is_cancelled(), "Cancelled");
            let dest = path(root, p, f)?;
            let size = f["size_bytes"].as_u64().unwrap();
            if verify(&dest, f, token)? {
                self.0.lock().unwrap().get_mut(id).unwrap().done += size;
                continue;
            }
            if !download {
                return Ok(false);
            }
            let parent = dest.parent().unwrap();
            fs::create_dir_all(parent)?;
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            let url = f["url"].as_str().context("Missing URL")?;
            ensure!(
                url.starts_with("https://huggingface.co/"),
                "Invalid upstream"
            );
            if client.is_none() {
                client = Some(
                    reqwest::Client::builder()
                        .https_only(true)
                        .connect_timeout(Duration::from_secs(20))
                        .read_timeout(Duration::from_secs(90))
                        .build()?,
                );
            }
            let mut response = tokio::select! {_=token.cancelled()=>anyhow::bail!("Cancelled"),r=client.as_ref().unwrap().get(url).send()=>r?.error_for_status()?};
            let mut received = 0u64;
            let mut hash = Sha256::new();
            while let Some(chunk) = tokio::select! {_=token.cancelled()=>anyhow::bail!("Cancelled"),r=response.chunk()=>r?}
            {
                received += chunk.len() as u64;
                ensure!(received <= size, "Oversize");
                tmp.write_all(&chunk)?;
                hash.update(&chunk);
                self.0.lock().unwrap().get_mut(id).unwrap().done += chunk.len() as u64;
            }
            ensure!(
                received == size && format!("{:x}", hash.finalize()) == f["sha256"],
                "Integrity check failed"
            );
            tmp.as_file().sync_all()?;
            ensure!(!token.is_cancelled(), "Cancelled");
            if dest.exists() {
                // Preserve mismatching user files for recovery, including interrupted upgrades.
                let backup = dest.with_extension(format!("{}.bak", uuid::Uuid::new_v4()));
                fs::hard_link(&dest, backup)?;
            }
            tmp.persist(&dest)?;
        }
        Ok(true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_paths_and_removal() {
        let tmp = tempfile::tempdir().unwrap();
        for p in PACKS.iter() {
            assert!(total(p) > 0);
            for f in files(p) {
                assert!(path(tmp.path(), p, f).unwrap().starts_with(tmp.path()));
                assert!(
                    f["url"]
                        .as_str()
                        .unwrap()
                        .starts_with("https://huggingface.co/")
                );
            }
        }
        let dir = tmp.path().join("multilingual-e5-small");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("model.onnx"), b"mine").unwrap();
        assert!(remove(tmp.path(), "..").is_err());
        remove(tmp.path(), "multilingual-e5-small").unwrap();
        assert_eq!(fs::read(dir.join("model.onnx")).unwrap(), b"mine");
    }
}
