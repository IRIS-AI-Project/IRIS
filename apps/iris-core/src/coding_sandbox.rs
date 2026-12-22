use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug)]
pub struct Limits {
    pub max_files: usize,
    pub max_total_bytes: u64,
    pub max_file_bytes: u64,
    pub extensions: Vec<String>,
    pub memory_mb: u32,
    pub cpus: f32,
    pub pids: u32,
}
impl Default for Limits {
    fn default() -> Self {
        Self {max_files:10_000,max_total_bytes:128_000_000,max_file_bytes:500_000,
        extensions:".py,.pyi,.ts,.tsx,.js,.jsx,.json,.toml,.yaml,.yml,.md,.txt,.css,.html,.rs,.cs,.ini,.cfg".split(',').map(str::to_owned).collect(),
        memory_mb:2048,cpus:2.,pids:128}
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub project_root: Option<PathBuf>,
    pub files: BTreeMap<String, String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub change: String,
    pub before_hash: Option<String>,
    pub after_hash: Option<String>,
    pub size: Option<u64>,
}

pub struct Sandbox {
    base: PathBuf,
    work: PathBuf,
    manifest: Manifest,
    limits: Limits,
}

fn excluded(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        ".git"
            | ".hg"
            | ".svn"
            | ".venv"
            | "venv"
            | "node_modules"
            | "__pycache__"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".cache"
            | ".idea"
            | ".vscode"
            | "data"
            | "logs"
    )
}
fn allowed(path: &Path, limits: &Limits) -> bool {
    if path.to_string_lossy().contains(':')
        || path.as_os_str().is_empty()
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return false;
    }
    if path
        .components()
        .any(|c| excluded(&c.as_os_str().to_string_lossy()))
    {
        return false;
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if name.starts_with(".env")
        || [
            "secret",
            "credential",
            "password",
            "passwd",
            "api_key",
            "apikey",
            "token",
            "private",
        ]
        .iter()
        .any(|s| name.contains(s))
    {
        return false;
    }
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    limits
        .extensions
        .iter()
        .any(|e| e.eq_ignore_ascii_case(&format!(".{ext}")))
}
fn link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}
// Check every existing component without following symbolic links or junctions.
fn safe(root: &Path, relative: &Path) -> Result<PathBuf> {
    ensure!(
        relative
            .components()
            .all(|c| matches!(c, Component::Normal(_))),
        "Unsafe path"
    );
    let mut p = root.to_owned();
    for c in relative.components() {
        p.push(c.as_os_str());
        match fs::symlink_metadata(&p) {
            Ok(m) => ensure!(!link(&m), "Links are not allowed"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(p)
}
fn hash(path: &Path) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(fs::read(path)?)))
}
fn scan(root: &Path, limits: &Limits, strict: bool) -> Result<BTreeMap<String, String>> {
    ensure!(
        !link(&fs::symlink_metadata(root)?),
        "Linked root is not allowed"
    );
    let mut out = BTreeMap::new();
    let mut total = 0u64;
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for e in fs::read_dir(dir)? {
            let e = e?;
            let p = e.path();
            let meta = fs::symlink_metadata(&p)?;
            if link(&meta) {
                if strict {
                    bail!("Linked files are not allowed in a workspace")
                }
                continue;
            }
            let rel = p.strip_prefix(root)?;
            if meta.is_dir() {
                if !excluded(&e.file_name().to_string_lossy()) {
                    dirs.push(p)
                };
                continue;
            }
            if !meta.is_file() || !allowed(rel, limits) {
                continue;
            }
            ensure!(
                meta.len() <= limits.max_file_bytes,
                "File size limit exceeded"
            );
            total = total.checked_add(meta.len()).context("Size overflow")?;
            ensure!(
                out.len() < limits.max_files && total <= limits.max_total_bytes,
                "Snapshot limit exceeded"
            );
            let key = rel.to_str().context("Non-UTF8 path")?.replace('\\', "/");
            out.insert(key, hash(&p)?);
        }
    }
    Ok(out)
}
fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing parent")?;
    fs::create_dir_all(parent)?;
    let mut f = tempfile::NamedTempFile::new_in(parent)?;
    use std::io::Write;
    f.write_all(data)?;
    f.as_file().sync_all()?;
    f.persist(path).map_err(|e| e.error)?;
    Ok(())
}
impl Sandbox {
    pub fn read(&self, path: &str) -> Result<String> {
        let rel = Path::new(path);
        ensure!(allowed(rel, &self.limits), "File is excluded");
        let p = safe(&self.work, rel)?;
        let meta = fs::metadata(&p)?;
        ensure!(
            meta.is_file() && meta.len() <= self.limits.max_file_bytes,
            "Invalid file"
        );
        Ok(String::from_utf8_lossy(&fs::read(p)?).into_owned())
    }

    pub fn delete(&self, path: &str) -> Result<()> {
        let rel = Path::new(path);
        ensure!(allowed(rel, &self.limits), "File is excluded");
        fs::remove_file(safe(&self.work, rel)?)?;
        Ok(())
    }
    pub fn write(&self, path: &str, text: &str) -> Result<()> {
        let rel = Path::new(path);
        ensure!(allowed(rel, &self.limits), "File is excluded");
        ensure!(
            text.len() as u64 <= self.limits.max_file_bytes,
            "File size limit exceeded"
        );
        let p = safe(&self.work, rel)?;
        write_atomic(&p, text.as_bytes())
    }

    pub fn list(&self) -> Result<Vec<String>> {
        Ok(scan(&self.work, &self.limits, true)?.into_keys().collect())
    }
    pub fn snapshot(
        workspace: &Path,
        project: Option<&Path>,
        requested: &[String],
        limits: Limits,
    ) -> Result<Self> {
        let project = project.map(fs::canonicalize).transpose()?;
        let parent = workspace.parent().context("Workspace needs parent")?;
        fs::create_dir_all(parent)?;
        let base =
            fs::canonicalize(parent)?.join(workspace.file_name().context("Invalid workspace")?);
        if let Some(p) = &project {
            ensure!(
                !base.starts_with(p) && !p.starts_with(&base),
                "Workspace overlaps project"
            )
        }
        fs::create_dir(&base)?;
        let snapshot = base.join("snapshot");
        let work = base.join("work");
        fs::create_dir(&snapshot)?;
        fs::create_dir(&work)?;
        let mut files = if let Some(p) = &project {
            scan(p, &limits, false)?
        } else {
            BTreeMap::new()
        };
        if !requested.is_empty() {
            let wanted: BTreeSet<_> = requested.iter().map(|s| s.replace('\\', "/")).collect();
            for s in &wanted {
                ensure!(
                    allowed(Path::new(s), &limits) && files.contains_key(s),
                    "Requested file excluded"
                )
            }
            files.retain(|k, _| wanted.contains(k));
        }
        if project.is_some() {
            ensure!(!files.is_empty(), "No approved files")
        }
        for (rel, digest) in &files {
            let source = safe(project.as_ref().unwrap(), Path::new(rel))?;
            let data = fs::read(source)?;
            ensure!(
                format!("{:x}", Sha256::digest(&data)) == *digest,
                "Source changed"
            );
            for root in [&snapshot, &work] {
                let dst = safe(root, Path::new(rel))?;
                write_atomic(&dst, &data)?;
            }
        }
        let manifest = Manifest {
            version: 1,
            project_root: project,
            files,
        };
        write_atomic(
            &base.join("manifest.json"),
            &serde_json::to_vec_pretty(&manifest)?,
        )?;
        Ok(Self {
            work: base.join("work"),
            base,
            manifest,
            limits,
        })
    }
    pub fn open(
        workspace: &Path,
        project: Option<&Path>,
        manifest: Manifest,
        limits: Limits,
    ) -> Result<Self> {
        let base = fs::canonicalize(workspace)?;
        let project = project.map(fs::canonicalize).transpose()?;
        ensure!(
            manifest.version == 1 && manifest.project_root == project,
            "Manifest mismatch"
        );
        if let Some(p) = &project {
            ensure!(
                !base.starts_with(p) && !p.starts_with(&base),
                "Workspace overlaps project"
            )
        }
        for (p, h) in &manifest.files {
            ensure!(
                allowed(Path::new(p), &limits)
                    && h.len() == 64
                    && h.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid manifest"
            )
        }
        ensure!(
            scan(&base.join("snapshot"), &limits, true)? == manifest.files,
            "Snapshot changed"
        );
        safe(&base, Path::new("work"))?;
        Ok(Self {
            work: base.join("work"),
            base,
            manifest,
            limits,
        })
    }
    pub fn manifest(&self) -> Manifest {
        self.manifest.clone()
    }
    pub fn work_root(&self) -> &Path {
        &self.work
    }
    pub fn changes(&self) -> Result<Vec<Change>> {
        let root = self.base.join("work");
        safe(&self.base, Path::new("work"))?;
        let current = scan(&root, &self.limits, true)?;
        let keys: BTreeSet<_> = self
            .manifest
            .files
            .keys()
            .chain(current.keys())
            .cloned()
            .collect();
        let mut out = Vec::new();
        for path in keys {
            let before = self.manifest.files.get(&path).cloned();
            let after = current.get(&path).cloned();
            if before == after {
                continue;
            }
            let size = if after.is_some() {
                Some(fs::metadata(safe(&root, Path::new(&path))?)?.len())
            } else {
                None
            };
            out.push(Change {
                change: if before.is_none() {
                    "created"
                } else if after.is_none() {
                    "deleted"
                } else {
                    "modified"
                }
                .into(),
                path,
                before_hash: before,
                after_hash: after,
                size,
            });
        }
        Ok(out)
    }
    pub fn diff_text(&self, max: usize) -> Result<String> {
        let mut out = String::new();
        for c in self.changes()? {
            let read = |root: &str, present: bool| -> Result<String> {
                if !present {
                    return Ok(String::new());
                }
                let p = safe(&self.base.join(root), Path::new(&c.path))?;
                Ok(String::from_utf8_lossy(&fs::read(p)?).into_owned())
            };
            let before = read("snapshot", c.before_hash.is_some())?;
            let after = read("work", c.after_hash.is_some())?;
            let old: Vec<&str> = before.lines().collect();
            let new: Vec<&str> = after.lines().collect();
            out.push_str(&format!(
                "--- a/{0}\n+++ b/{0}\n",
                c.path,
            ));
            let diff = unified_diff(&old, &new, 3);
            if diff.is_empty() {
                continue;
            }
            let remaining = max.saturating_sub(out.len());
            if diff.len() > remaining {
                out.push_str(&diff[..remaining]);
                break;
            }
            out.push_str(&diff);
            if out.len() >= max {
                break;
            }
        }
        if out.len() > max {
            let mut n = max;
            while !out.is_char_boundary(n) {
                n -= 1
            }
            out.truncate(n)
        }
        Ok(out)
    }
    pub fn apply(&self, reviewed: &[Change]) -> Result<Vec<Change>> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK
            .lock()
            .map_err(|_| anyhow::anyhow!("Apply lock poisoned"))?;
        let changes = self.changes()?;
        ensure!(
            changes == reviewed,
            "Reviewed changes no longer match workspace"
        );
        let Some(project) = &self.manifest.project_root else {
            return Ok(changes);
        };
        ensure!(
            fs::canonicalize(project)? == *project,
            "Project root changed"
        );
        self.recover(project)?;
        for (rel, expected) in &self.manifest.files {
            let p = safe(project, Path::new(rel))?;
            ensure!(
                p.is_file() && hash(&p)? == *expected,
                "Source changed: {rel}"
            );
        }
        let backup = self.base.join("apply-backup");
        if backup.exists() {
            bail!("Apply backup exists; review prior transaction")
        }
        fs::create_dir(&backup)?;
        for c in &changes {
            let p = safe(project, Path::new(&c.path))?;
            let actual = if p.is_file() { Some(hash(&p)?) } else { None };
            ensure!(actual == c.before_hash, "Source changed: {}", c.path);
            if let Some(h) = &actual {
                let data = fs::read(p)?;
                ensure!(
                    format!("{:x}", Sha256::digest(&data)) == *h,
                    "Source changed during backup"
                );
                write_atomic(&safe(&backup, Path::new(&c.path))?, &data)?;
            }
            if let Some(h) = &c.after_hash {
                ensure!(
                    hash(&safe(&self.base.join("work"), Path::new(&c.path))?)? == *h,
                    "Task changed"
                );
            }
        }
        let journal = self.base.join("apply-transaction.json");
        #[derive(Serialize, Deserialize)]
        struct Journal {
            project_root: PathBuf,
            state: String,
            changes: Vec<Change>,
        }
        let mut record = Journal {
            project_root: project.clone(),
            state: "applying".into(),
            changes: changes.clone(),
        };
        write_atomic(&journal, &serde_json::to_vec(&record)?)?;
        let result = (|| -> Result<()> {
            for c in &changes {
                let target = safe(project, Path::new(&c.path))?;
                let actual = if target.is_file() {
                    Some(hash(&target)?)
                } else {
                    None
                };
                ensure!(actual == c.before_hash, "Source changed during apply");
                if let Some(expected) = &c.after_hash {
                    let data = fs::read(safe(&self.base.join("work"), Path::new(&c.path))?)?;
                    ensure!(
                        format!("{:x}", Sha256::digest(&data)) == *expected,
                        "Task changed"
                    );
                    write_atomic(&target, &data)?;
                } else {
                    fs::remove_file(target)?
                }
            }
            record.state = "committed".into();
            write_atomic(&journal, &serde_json::to_vec(&record)?)?;
            Ok(())
        })();
        if result.is_err() {
            self.recover(project)
                .context("Apply failed; recovery needs review")?;
        }
        result?;
        Ok(changes)
    }
    fn recover(&self, project: &Path) -> Result<()> {
        #[derive(Deserialize)]
        struct Journal {
            project_root: PathBuf,
            state: String,
            changes: Vec<Change>,
        }
        let journal = self.base.join("apply-transaction.json");
        if !journal.exists() {
            return Ok(());
        }
        let record: Journal = serde_json::from_slice(&fs::read(&journal)?)?;
        ensure!(record.project_root == project, "Journal project mismatch");
        if record.state == "committed" {
            bail!("Task already applied")
        }
        ensure!(
            record.state == "applying",
            "Apply transaction requires review"
        );
        for c in record.changes.iter().rev() {
            ensure!(
                allowed(Path::new(&c.path), &self.limits),
                "Unsafe journal path"
            );
            let p = safe(project, Path::new(&c.path))?;
            let actual = if p.is_file() { Some(hash(&p)?) } else { None };
            if actual == c.before_hash {
                continue;
            }
            ensure!(actual == c.after_hash, "Source changed during recovery");
            if let Some(h) = &c.before_hash {
                let backup = safe(&self.base.join("apply-backup"), Path::new(&c.path))?;
                ensure!(hash(&backup)? == *h, "Backup changed");
                write_atomic(&p, &fs::read(backup)?)?;
            } else if p.exists() {
                fs::remove_file(p)?;
            }
        }
        Ok(())
    }
    pub fn docker_command(&self, image: &str, args: &[String]) -> Result<Command> {
        ensure!(
            !image.is_empty()
                && !image.starts_with('-')
                && image
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".:/_-@".contains(&b)),
            "Invalid image"
        );
        ensure!(
            !args.is_empty()
                && matches!(
                    args[0].as_str(),
                    "python" | "python3" | "pytest" | "node" | "npm" | "npx"
                ),
            "Executable not allowed"
        );
        for a in &args[1..] {
            ensure!(
                !a.is_empty()
                    && a.len() <= 500
                    && !a.contains('\0')
                    && !matches!(
                        a.to_ascii_lowercase().as_str(),
                        "install" | "ci" | "publish" | "login" | "logout" | "config" | "exec"
                    )
                    && !a.starts_with(['/', '\\'])
                    && !a.contains(".."),
                "Invalid argument"
            );
        }
        let work = safe(&self.base, Path::new("work"))?;
        ensure!(work.is_dir(), "Missing workspace");
        let work = fs::canonicalize(work)?;
        let mount = work.to_str().context("Invalid workspace path")?;
        ensure!(!mount.contains(','), "Invalid mount");
        ensure!(
            self.limits.cpus.is_finite()
                && self.limits.cpus > 0.
                && self.limits.memory_mb > 0
                && self.limits.pids > 0,
            "Invalid limits"
        );
        let mut cmd = Command::new("docker");
        cmd.args([
            "run",
            "--rm",
            "--name",
            &format!("iris-{}", self.base.file_name().unwrap().to_string_lossy()),
            "--pull=never",
            "--network",
            "none",
            "--read-only",
            "--tmpfs",
            "/tmp:rw,noexec,nosuid,size=256m",
            "--mount",
            &format!("type=bind,src={mount},dst=/workspace"),
            "--workdir",
            "/workspace",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--pids-limit",
            &self.limits.pids.to_string(),
            "--memory",
            &format!("{}m", self.limits.memory_mb),
            "--cpus",
            &self.limits.cpus.to_string(),
            "--user",
            "10001:10001",
            image,
        ]);
        for (i, a) in args.iter().enumerate() {
            cmd.arg(if i == 0 && a == "python" {
                "python3"
            } else {
                a
            });
        }
        Ok(cmd)
    }
}
fn unified_diff(old: &[&str], new: &[&str], context: usize) -> String {
    let n = old.len();
    let m = new.len();
    // Compute minimal edit script using LCS for typical source files; fall back to full replace if huge.
    let ops: Vec<(char, usize, usize)> = if n * m <= 2_500_000 {
        let mut dp = vec![0u32; (n + 1) * (m + 1)];
        let w = m + 1;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i * w + j] = if old[i] == new[j] {
                    dp[(i + 1) * w + (j + 1)] + 1
                } else {
                    dp[(i + 1) * w + j].max(dp[i * w + (j + 1)])
                };
            }
        }
        let mut ops = Vec::with_capacity(n + m);
        let (mut i, mut j) = (0usize, 0usize);
        while i < n && j < m {
            if old[i] == new[j] {
                ops.push((' ', i, j));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * w + j] >= dp[i * w + (j + 1)] {
                ops.push(('-', i, j));
                i += 1;
            } else {
                ops.push(('+', i, j));
                j += 1;
            }
        }
        while i < n {
            ops.push(('-', i, j));
            i += 1;
        }
        while j < m {
            ops.push(('+', i, j));
            j += 1;
        }
        ops
    } else {
        let mut ops = Vec::with_capacity(n + m);
        for i in 0..n {
            ops.push(('-', i, 0));
        }
        for j in 0..m {
            ops.push(('+', n, j));
        }
        ops
    };

    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(idx, (tag, _, _))| (*tag != ' ').then_some(idx))
        .collect();
    if changed.is_empty() {
        return String::new();
    }
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for idx in changed {
        let start = idx.saturating_sub(context);
        let end = (idx + context + 1).min(ops.len());
        if let Some(last) = ranges.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        ranges.push((start, end));
    }
    let mut out = String::new();
    for (start, end) in ranges {
        let slice = &ops[start..end];
        let old_start = slice[0].1 + 1;
        let new_start = slice[0].2 + 1;
        let old_len = slice.iter().filter(|(t, _, _)| *t != '+').count();
        let new_len = slice.iter().filter(|(t, _, _)| *t != '-').count();
        let old_hdr = if old_len == 0 { old_start.saturating_sub(1) } else { old_start };
        let new_hdr = if new_len == 0 { new_start.saturating_sub(1) } else { new_start };
        out.push_str(&format!("@@ -{old_hdr},{old_len} +{new_hdr},{new_len} @@\n"));
        for &(tag, oi, ni) in slice {
            out.push(tag);
            out.push_str(if tag == '+' { new[ni] } else { old[oi] });
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_apply_conflict_and_docker() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let project = tmp.path().join("project");
        fs::create_dir(&project)?;
        fs::write(project.join("a.py"), "old")?;
        fs::write(project.join(".env"), "secret")?;
        let s = Sandbox::snapshot(
            &tmp.path().join("task"),
            Some(&project),
            &[],
            Limits::default(),
        )?;
        assert_eq!(s.manifest().files.len(), 1);
        fs::write(s.base.join("work/a.py"), "new")?;
        assert_eq!(s.changes()?.len(), 1);
        assert!(s.docker_command("image", &["sh".into()]).is_err());
        let cmd = s.docker_command("image", &["python".into(), "a.py".into()])?;
        assert!(format!("{cmd:?}").contains("--network"));
        fs::write(project.join("a.py"), "other")?;
        assert!(s.apply(&s.changes()?).is_err());
        assert_eq!(fs::read_to_string(project.join("a.py"))?, "other");
        fs::write(project.join("a.py"), "old")?;
        s.apply(&s.changes()?)?;
        assert_eq!(fs::read_to_string(project.join("a.py"))?, "new");
        Ok(())
    }
}
