use std::{
    fs::{self, File},
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, backup::Backup};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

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

pub(crate) fn delete(root: &Path, name: &str) -> Result<Value> {
    if !backup_name(name) {
        return Err(Error::invalid("Invalid backup name"));
    }
    let file = checked(root, &format!("backups/{name}"))
        .map_err(|_| Error::invalid("Invalid backup path"))?;
    fs::remove_file(file).map_err(|_| Error::unavailable("Could not remove backup"))?;
    Ok(json!({"deleted": true}))
}

pub(crate) struct PreparedBackup {
    _work: tempfile::TempDir,
    snapshot: PathBuf,
    directory: PathBuf,
    settings: Option<Vec<u8>>,
    dictionaries: Vec<(&'static str, Vec<u8>)>,
    timestamp: DateTime<Utc>,
}

pub(crate) fn prepare(profile: &mut Profile) -> Result<PreparedBackup> {
    prepare_snapshot(profile).map_err(|_| Error::unavailable("Could not create profile snapshot"))
}

fn prepare_snapshot(profile: &Profile) -> anyhow::Result<PreparedBackup> {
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
    }
    let timestamp = Utc::now();
    let settings = if profile.settings.exists() {
        let bytes = serde_json::to_vec(&profile.settings.backup_document())?;
        ensure!(bytes.len() <= 1024 * 1024, "Settings exceed ZIP v1 limits");
        Some(bytes)
    } else {
        None
    };
    let mut dictionaries = Vec::new();
    for &name in DICTIONARIES {
        let path = root.join(name);
        if path.exists() {
            ensure!(path.canonicalize()?.starts_with(root), "Dictionary path is outside profile");
            let mut raw = Vec::new();
            File::open(path)?.take(1024 * 1024 + 1).read_to_end(&mut raw)?;
            ensure!(
                raw.len() <= 1024 * 1024 && serde_json::from_slice::<Value>(&raw)?.is_object(),
                "Invalid dictionary format"
            );
            dictionaries.push((name, raw));
        }
    }
    Ok(PreparedBackup { _work: work, snapshot, directory, settings, dictionaries, timestamp })
}

pub(crate) fn finish(prepared: PreparedBackup) -> Result<Value> {
    finish_snapshot(prepared).map_err(|_| Error::unavailable("Could not create verified profile backup"))
}

fn finish_snapshot(prepared: PreparedBackup) -> anyhow::Result<Value> {
    let PreparedBackup { _work, snapshot, directory, settings, dictionaries, timestamp } = prepared;
    {
        let db = Connection::open_with_flags(&snapshot, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        check_db(&db)?;
    }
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
    if let Some(settings) = settings {
        add(&mut archive, &mut hashes, "settings.json", &settings[..])?;
    }
    for (name, raw) in dictionaries {
        add(&mut archive, &mut hashes, name, &raw[..])?;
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

const FILES: &[&str] = &[
    DB_NAME,
    "settings.json",
    "stt-terms.json",
    "tts-pronunciations.json",
];
const LIVE_FILES: &[&str] = &[
    DB_NAME,
    "data/neuroasist.sqlite3-wal",
    "data/neuroasist.sqlite3-shm",
    "settings.json",
    "stt-terms.json",
    "tts-pronunciations.json",
];
const MAX_ARCHIVE: u64 = 2 * 1024 * 1024 * 1024;

// All paths used below are fixed names or validated identifiers. Reject links
// and junctions in existing ancestors of the selected profile.
fn checked(root: &Path, relative: &str) -> anyhow::Result<std::path::PathBuf> {
    let path = root.join(relative);
    ensure!(
        path.starts_with(root) && path != root,
        "Invalid profile path"
    );
    let mut current = root.to_path_buf();
    for component in Path::new(relative).components() {
        let std::path::Component::Normal(name) = component else {
            anyhow::bail!("Invalid profile path");
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                ensure!(!meta.file_type().is_symlink(), "Profile contains a link");
                ensure!(
                    current.canonicalize()? == current,
                    "Profile contains a junction"
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}

fn atomic_copy(source: &Path, target: &Path) -> anyhow::Result<()> {
    let parent = target.parent().context("Missing parent")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut File::open(source)?, tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    tmp.persist(target)?;
    Ok(())
}

fn write_json(path: &Path, value: &Value) -> anyhow::Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Missing parent")?)?;
    serde_json::to_writer(tmp.as_file_mut(), value)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

fn validate_archive(path: &Path, staging: &Path) -> anyhow::Result<()> {
    ensure!(
        fs::metadata(path)?.len() <= MAX_ARCHIVE,
        "Backup is too large"
    );
    let mut archive = ZipArchive::new(File::open(path)?)?;
    ensure!(archive.len() <= FILES.len() + 1, "Too many backup entries");
    let mut seen = std::collections::BTreeSet::new();
    let mut hashes = Map::new();
    let mut manifest = None;
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name().to_owned();
        ensure!(
            name == "manifest.json" || FILES.contains(&name.as_str()),
            "Unknown backup entry"
        );
        ensure!(
            seen.insert(name.clone()) && entry.is_file(),
            "Duplicate or invalid backup entry"
        );
        ensure!(
            entry.unix_mode().is_none_or(|m| m & 0o170000 != 0o120000),
            "Linked backup entry"
        );
        total = total
            .checked_add(entry.size())
            .context("Backup size overflow")?;
        ensure!(total <= MAX_ARCHIVE, "Expanded backup is too large");
        if name != DB_NAME {
            ensure!(entry.size() <= 1024 * 1024, "Backup JSON is too large");
        }
        if name == "manifest.json" {
            let mut raw = Vec::new();
            (&mut entry).take(1024 * 1024 + 1).read_to_end(&mut raw)?;
            ensure!(raw.len() <= 1024 * 1024, "Manifest is too large");
            manifest = Some(serde_json::from_slice::<Value>(&raw)?);
            continue;
        }
        let target = staging.join(&name);
        fs::create_dir_all(target.parent().context("Missing parent")?)?;
        let mut output = File::create(&target)?;
        let mut hash = Sha256::new();
        let mut buffer = [0u8; 65536];
        let mut written = 0u64;
        loop {
            let n = entry.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            written += n as u64;
            ensure!(
                written <= MAX_ARCHIVE && (name == DB_NAME || written <= 1024 * 1024),
                "Expanded entry is too large"
            );
            hash.update(&buffer[..n]);
            output.write_all(&buffer[..n])?;
        }
        ensure!(written == entry.size(), "Invalid backup entry size");
        output.sync_all()?;
        hashes.insert(name.clone(), json!(format!("{:x}", hash.finalize())));
        if name != DB_NAME {
            ensure!(
                serde_json::from_slice::<Value>(&fs::read(target)?)?.is_object(),
                "Invalid backup JSON"
            );
        }
    }
    ensure!(seen.contains(DB_NAME), "Missing Iris database");
    if let Some(manifest) = manifest {
        ensure!(
            manifest["format_version"] == 1 && manifest["files"] == Value::Object(hashes),
            "Invalid backup manifest or checksum"
        );
    }
    let db = Connection::open_with_flags(
        staging.join(DB_NAME),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    check_db(&db)?;
    let version: i64 = db.query_row(
        "SELECT COALESCE(MAX(version),0) FROM schema_migrations",
        [],
        |r| r.get(0),
    )?;
    ensure!(version == 22, "Unsupported database schema {version}");
    let messages: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='conversation_messages')", [], |r| r.get(0))?;
    ensure!(messages, "Missing Iris conversation data");
    Ok(())
}

/// Import a validated archive under a fresh name without replacing a backup.
pub fn maintenance_import(root: &Path, source: &Path) -> anyhow::Result<Value> {
    let root = root.canonicalize()?;
    let directory = checked(&root, "backups")?;
    fs::create_dir_all(&directory)?;
    let staging = tempfile::tempdir_in(&directory)?;
    validate_archive(source, staging.path())?;
    let mut file = tempfile::NamedTempFile::new_in(&directory)?;
    let copied = std::io::copy(
        &mut File::open(source)?.take(MAX_ARCHIVE + 1),
        file.as_file_mut(),
    )?;
    ensure!(copied <= MAX_ARCHIVE, "Backup is too large");
    file.as_file().sync_all()?;
    let name = format!("neuroasist-{}.zip", Utc::now().format("%Y%m%dT%H%M%S%6fZ"));
    // Validate the exact copy that will be published.
    let verify = tempfile::tempdir_in(&directory)?;
    validate_archive(file.path(), verify.path())?;
    file.persist_noclobber(directory.join(&name))?;
    Ok(json!({"ok":true,"name":name}))
}

/// Recover a stopped profile after a crash. The caller must hold the profile writer lock.
pub(crate) fn recover(root: &Path) -> anyhow::Result<()> {
    let root = root.canonicalize()?;
    let transaction = checked(&root, ".restore-transaction")?;
    let journal = checked(&root, ".restore-transaction/journal.json")?;
    if !journal.exists() {
        // A crash before publishing the journal cannot have changed live
        // files. Preserve the incomplete copy and allow another restore.
        if transaction.exists() {
            ensure!(transaction.is_dir(), "Invalid recovery directory");
            let id = uuid::Uuid::new_v4().simple().to_string();
            let target = checked(&root, &format!("recovery-snapshots/incomplete-{id}"))?;
            fs::create_dir_all(target.parent().context("Missing parent")?)?;
            fs::rename(transaction, target)?;
        }
        return Ok(());
    }
    let payload: Value = serde_json::from_slice(&fs::read(&journal)?)?;
    let previous = payload["previous"]
        .as_object()
        .context("Invalid recovery journal")?;
    ensure!(
        previous.len() == LIVE_FILES.len()
            && LIVE_FILES
                .iter()
                .all(|p| previous.get(*p).and_then(Value::as_bool).is_some()),
        "Invalid recovery journal"
    );
    let id = payload["snapshot_id"]
        .as_str()
        .context("Invalid recovery snapshot")?;
    ensure!(
        id.len() == 32
            && id
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "Invalid recovery snapshot"
    );
    match payload["phase"].as_str() {
        Some("pending") => {
            for name in LIVE_FILES {
                let target = checked(&root, name)?;
                if previous[*name] == true {
                    let source = checked(&root, &format!(".restore-transaction/previous/{name}"))?;
                    atomic_copy(&source, &target)?;
                } else if target.exists() {
                    fs::remove_file(target)?;
                }
            }
        }
        Some("committed") => {
            let source = checked(&root, ".restore-transaction/previous")?;
            let target = checked(&root, &format!("recovery-snapshots/{id}"))?;
            if source.exists() {
                ensure!(!target.exists(), "Recovery snapshot already exists");
                fs::create_dir_all(target.parent().context("Missing parent")?)?;
                fs::rename(source, target)?;
            }
        }
        _ => anyhow::bail!("Invalid recovery phase"),
    }
    fs::remove_dir_all(transaction)?;
    Ok(())
}

/// Restore only known profile files, retaining the previous state for recovery.
/// The caller must stop Core and acquire the shared profile writer lock.
pub fn maintenance_restore(root: &Path, name: &str) -> anyhow::Result<Value> {
    ensure!(backup_name(name), "Invalid backup name");
    let root = root.canonicalize()?;
    let _writer = crate::config::writer_lock(&root)?;
    recover(&root)?;
    let archive = checked(&root, &format!("backups/{name}"))?;
    let staging = tempfile::tempdir_in(&root)?;
    validate_archive(&archive, staging.path())?;
    // Reset machine-specific settings and disable executable plugins on import.
    let settings = staging.path().join("settings.json");
    let mut document: Value = if settings.exists() {
        serde_json::from_slice(&fs::read(&settings)?)?
    } else {
        json!({"schema_version":1,"settings":{}})
    };
    ensure!(
        document["schema_version"] == 1 && document["settings"].is_object(),
        "Unsupported settings"
    );
    let prefs = document["settings"].as_object_mut().unwrap();
    for key in [
        "voice_input_device_id",
        "voice_output_device_id",
        "coding_project_root",
    ] {
        prefs.insert(key.into(), json!(""));
    }
    if let Some(plugins) = prefs
        .get_mut("skill_plugins")
        .and_then(Value::as_object_mut)
    {
        for value in plugins.values_mut() {
            *value = json!(false);
        }
    }
    prefs.insert("skill_plugin_disabling".into(), json!({}));
    write_json(&settings, &document)?;
    {
        let db = Connection::open(staging.path().join(DB_NAME))?;
        db.execute_batch("UPDATE coding_tasks SET status='cancelled', cancellation_requested=1 WHERE status IN ('pending','running','waiting_for_input','review_ready','conflicted'); UPDATE background_jobs SET status='cancelled', lease_owner=NULL, lease_until=NULL WHERE type='coding_task' AND status IN ('pending','running');")?;
        check_db(&db)?;
    }
    let transaction = checked(&root, ".restore-transaction")?;
    ensure!(
        !transaction.exists(),
        "Unfinished recovery directory exists"
    );
    let previous_dir = transaction.join("previous");
    fs::create_dir_all(&previous_dir)?;
    let mut previous = Map::new();
    for name in LIVE_FILES {
        let source = checked(&root, name)?;
        let exists = source.exists();
        previous.insert((*name).into(), json!(exists));
        if exists {
            atomic_copy(&source, &previous_dir.join(name))?;
        }
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let journal = transaction.join("journal.json");
    write_json(
        &journal,
        &json!({"phase":"pending","snapshot_id":id,"previous":previous}),
    )?;
    let result = (|| -> anyhow::Result<()> {
        for name in LIVE_FILES {
            let target = checked(&root, name)?;
            let source = staging.path().join(name);
            if source.exists() {
                atomic_copy(&source, &target)?;
            } else if target.exists() {
                fs::remove_file(target)?;
            }
        }
        write_json(
            &journal,
            &json!({"phase":"committed","snapshot_id":id,"previous":previous}),
        )
    })();
    if let Err(error) = result {
        recover(&root).context("Restore failed; recovery needs attention")?;
        return Err(error);
    }
    recover(&root)?;
    Ok(json!({"ok":true,"restored":name,"preserved_snapshot":id,"devices_reset":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let db = Connection::open(path).unwrap();
        db.execute_batch(include_str!("schema_v22.sql")).unwrap();
    }

    fn archive(path: &Path, db: &Path, extra: Option<&str>) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        let mut hashes = Map::new();
        add(&mut zip, &mut hashes, DB_NAME, File::open(db).unwrap()).unwrap();
        let settings = br#"{"schema_version":1,"settings":{"coding_project_root":"C:/unsafe"}}"#;
        add(&mut zip, &mut hashes, "settings.json", &settings[..]).unwrap();
        zip.start_file("manifest.json", SimpleFileOptions::default())
            .unwrap();
        serde_json::to_writer(&mut zip, &json!({"format_version":1,"files":hashes})).unwrap();
        if let Some(name) = extra {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"unexpected").unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn prepared_snapshot_is_verified_before_publication() {
        let dir = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir_in(dir.path()).unwrap();
        let snapshot = work.path().join("snapshot.sqlite3");
        database(&snapshot);
        let prepared = PreparedBackup {
            _work: work,
            snapshot,
            directory: dir.path().to_owned(),
            settings: None,
            dictionaries: vec![("stt-terms.json", b"{}".to_vec())],
            timestamp: Utc::now(),
        };
        let result = finish_snapshot(prepared).unwrap();
        let archive = dir.path().join(result["name"].as_str().unwrap());
        let staging = tempfile::tempdir().unwrap();
        assert!(validate_archive(&archive, staging.path()).is_ok());

        let work = tempfile::tempdir_in(dir.path()).unwrap();
        let snapshot = work.path().join("broken.sqlite3");
        fs::write(&snapshot, b"invalid database").unwrap();
        let prepared = PreparedBackup {
            _work: work,
            snapshot,
            directory: dir.path().to_owned(),
            settings: None,
            dictionaries: vec![],
            timestamp: Utc::now(),
        };
        assert!(finish_snapshot(prepared).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn reject_unknown_entries_before_touching_profile() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("source.sqlite3");
        database(&db);
        let zip = dir.path().join("bad.zip");
        archive(&zip, &db, Some("../settings.json"));
        let staging = tempfile::tempdir().unwrap();
        assert!(validate_archive(&zip, staging.path()).is_err());
        assert!(maintenance_import(dir.path(), &zip).is_err());
    }

    #[test]
    fn restore_keeps_previous_profile_and_resets_local_settings() {
        let dir = tempfile::tempdir().unwrap();
        database(&dir.path().join(DB_NAME));
        fs::write(dir.path().join("settings.json"), b"previous").unwrap();
        let source = dir.path().join("source.sqlite3");
        database(&source);
        let zip = dir.path().join("input.zip");
        archive(&zip, &source, None);
        let imported = maintenance_import(dir.path(), &zip).unwrap();
        let restored = maintenance_restore(dir.path(), imported["name"].as_str().unwrap()).unwrap();
        let snapshot = dir
            .path()
            .join("recovery-snapshots")
            .join(restored["preserved_snapshot"].as_str().unwrap());
        assert_eq!(
            fs::read(snapshot.join("settings.json")).unwrap(),
            b"previous"
        );
        let settings: Value =
            serde_json::from_slice(&fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
        assert_eq!(settings["settings"]["coding_project_root"], "");
        assert!(!dir.path().join(".restore-transaction").exists());
    }

    #[test]
    fn interrupted_restore_rolls_back_and_preserves_unjournalled_copy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let previous = root.join(".restore-transaction/previous");
        fs::create_dir_all(&previous).unwrap();
        fs::write(previous.join("settings.json"), b"original").unwrap();
        fs::write(root.join("settings.json"), b"partial").unwrap();
        let mut files = Map::new();
        for name in LIVE_FILES {
            files.insert((*name).into(), json!(*name == "settings.json"));
        }
        write_json(
            &root.join(".restore-transaction/journal.json"),
            &json!({"phase":"pending","snapshot_id":"0123456789abcdef0123456789abcdef","previous":files}),
        )
        .unwrap();
        recover(root).unwrap();
        assert_eq!(fs::read(root.join("settings.json")).unwrap(), b"original");
        fs::create_dir(root.join(".restore-transaction")).unwrap();
        recover(root).unwrap();
        assert!(!root.join(".restore-transaction").exists());
        assert_eq!(fs::read_dir(root.join("recovery-snapshots")).unwrap().count(), 1);
    }
}
