use std::{
    fs::{self, File},
    io::{BufReader, Read, Write},
    path::Path,
    time::Duration,
};

use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, backup::Backup};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::{
    VERSION,
    core::{Error, Result},
    storage::{Profile, check_db},
};

const DB_NAME: &str = "data/neuroasist.sqlite3";
const DICTIONARIES: &[&str] = &["stt-terms.json", "tts-pronunciations.json"];

pub(crate) fn list(root: &Path) -> Result<Value> {
    let directory = root.join("backups");
    let snapshots = (|| -> anyhow::Result<Vec<Value>> {
        if !directory.exists() {
            return Ok(Vec::new());
        }
        ensure!(
            directory.canonicalize()?.starts_with(root),
            "Invalid backup directory"
        );
        let mut items = Vec::new();
        for entry in directory.read_dir()? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if backup_name(&name) && entry.file_type()?.is_file() {
                let info = entry.metadata()?;
                items.push(json!({"name":name, "size_bytes":info.len(),
                    "created_at":DateTime::<Utc>::from(info.modified()?).to_rfc3339()}));
            }
        }
        items.sort_by(|a, b| b["name"].as_str().cmp(&a["name"].as_str()));
        Ok(items)
    })()
    .map_err(|_| Error::unavailable("Could not list backups"))?;
    Ok(json!(snapshots))
}

pub(crate) fn create(profile: &mut Profile) -> Result<Value> {
    snapshot(profile).map_err(|_| Error::unavailable("Could not create verified profile backup"))
}

fn snapshot(profile: &Profile) -> anyhow::Result<Value> {
    let root = &profile.root;
    let directory = root.join("backups");
    fs::create_dir_all(&directory)?;
    ensure!(
        directory.canonicalize()?.starts_with(root),
        "Invalid backup directory"
    );
    let work = tempfile::tempdir_in(&directory)?;
    let snapshot = work.path().join("neuroasist.sqlite3");
    {
        let mut target = Connection::open(&snapshot)?;
        Backup::new(&profile.db, &mut target)?.run_to_completion(128, Duration::ZERO, None)?;
        check_db(&target)?;
    }
    let timestamp = Utc::now();
    let name = format!("neuroasist-{}.zip", timestamp.format("%Y%m%dT%H%M%S%6fZ"));
    let mut temporary = tempfile::NamedTempFile::new_in(&directory)?;
    let mut archive = ZipWriter::new(temporary.as_file_mut());
    let mut hashes = Map::new();
    let snapshot_len = fs::metadata(&snapshot)?.len();
    ensure!(
        snapshot_len <= 2 * 1024 * 1024 * 1024 - 4 * 1024 * 1024,
        "Database exceeds ZIP v1 limits"
    );
    add(
        &mut archive,
        &mut hashes,
        DB_NAME,
        BufReader::new(File::open(&snapshot)?),
    )?;
    if profile.settings.exists() {
        let settings = serde_json::to_vec(&profile.settings.backup_document())?;
        ensure!(
            settings.len() <= 1024 * 1024,
            "Settings exceed ZIP v1 limits"
        );
        add(&mut archive, &mut hashes, "settings.json", &settings[..])?;
    }
    for name in DICTIONARIES {
        let path = root.join(name);
        if path.exists() {
            ensure!(
                path.canonicalize()?.starts_with(root),
                "Dictionary path is outside profile"
            );
            let mut raw = Vec::new();
            File::open(path)?
                .take(1024 * 1024 + 1)
                .read_to_end(&mut raw)?;
            ensure!(
                raw.len() <= 1024 * 1024 && serde_json::from_slice::<Value>(&raw)?.is_object(),
                "Invalid dictionary format"
            );
            add(&mut archive, &mut hashes, name, &raw[..])?;
        }
    }
    archive.start_file("manifest.json", SimpleFileOptions::default())?;
    serde_json::to_writer(
        &mut archive,
        &json!({
            "format_version":1,"app_version":VERSION,"created_at":timestamp.to_rfc3339(),"files":hashes
        }),
    )?;
    archive.finish()?;
    temporary.as_file().sync_all()?;
    let size = temporary.as_file().metadata()?.len();
    ensure!(
        size <= 2 * 1024 * 1024 * 1024,
        "Archive exceeds ZIP v1 limits"
    );
    temporary
        .persist_noclobber(directory.join(&name))
        .context("Could not publish snapshot")?;
    Ok(json!({"name":name,"size_bytes":size,"created_at":timestamp.to_rfc3339()}))
}

fn add<W: Write + std::io::Seek>(
    archive: &mut ZipWriter<W>,
    hashes: &mut Map<String, Value>,
    name: &str,
    mut input: impl Read,
) -> anyhow::Result<()> {
    archive.start_file(
        name,
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
    )?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
        archive.write_all(&buffer[..read])?;
    }
    hashes.insert(name.to_owned(), json!(format!("{:x}", hash.finalize())));
    Ok(())
}

fn backup_name(name: &str) -> bool {
    let Some(stamp) = name
        .strip_prefix("neuroasist-")
        .and_then(|n| n.strip_suffix("Z.zip"))
    else {
        return false;
    };
    let Some((date, time)) = stamp.split_once('T') else {
        return false;
    };
    date.len() == 8
        && matches!(time.len(), 6 | 12)
        && date.bytes().chain(time.bytes()).all(|b| b.is_ascii_digit())
}
