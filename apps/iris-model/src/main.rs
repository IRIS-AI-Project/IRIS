use anyhow::{Context, Result, bail, ensure};
use ort::{
    session::{
        Session,
        builder::GraphOptimizationLevel,
    },
    value::Tensor,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::UNIX_EPOCH,
};
mod accent;
mod delivery;
mod detect;
mod e5;
mod normalize;
mod russian;
mod stt;
mod tts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceMode {
    Cpu,
    DirectMl,
    Cuda,
    Auto,
}

impl DeviceMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cpu" => Self::Cpu,
            "directml" | "dml" => Self::DirectMl,
            "cuda" | "gpu" => Self::Cuda,
            _ => Self::Auto,
        }
    }

    pub fn from_env(primary: &str, legacy: &str, default: Self) -> Self {
        std::env::var(primary)
            .or_else(|_| std::env::var(legacy))
            .map(|v| Self::parse(&v))
            .unwrap_or(default)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::DirectMl => "directml",
            Self::Cuda => "cuda",
            Self::Auto => "auto",
        }
    }
}

struct Config {
    root: PathBuf,
    threads: usize,
    ort_kind: &'static str,
}
impl Config {
    fn open(&self, path: impl AsRef<Path>, cuda: bool) -> Result<Session> {
        let mode = if cuda { DeviceMode::Cuda } else { DeviceMode::Cpu };
        Ok(self.open_with_device(path, mode)?.0)
    }

    fn open_with_device(
        &self,
        path: impl AsRef<Path>,
        requested: DeviceMode,
    ) -> Result<(Session, &'static str, Option<String>)> {
        let path = path.as_ref();
        let build_cpu = |reason: Option<String>| -> Result<(Session, &'static str, Option<String>)> {
            let session = Session::builder()?
                .with_optimization_level(GraphOptimizationLevel::Level3)?
                .with_intra_threads(self.threads)?
                .with_inter_threads(1)?
                .with_config_entry("session.intra_op.allow_spinning", "0")?
                .with_config_entry("session.inter_op.allow_spinning", "0")?
                .commit_from_file(path)?;
            Ok((session, "cpu", reason))
        };

        if requested == DeviceMode::Cpu {
            return build_cpu(None);
        }

        let try_dml = || -> Result<Session> {
            Ok(Session::builder()?
                .with_optimization_level(GraphOptimizationLevel::Level3)?
                .with_memory_pattern(false)?
                .with_intra_threads(self.threads)?
                .with_inter_threads(1)?
                .with_execution_providers([
                    ort::execution_providers::DirectMLExecutionProvider::default()
                        .build()
                        .error_on_failure(),
                ])?
                .commit_from_file(path)?)
        };

        let try_cuda = || -> Result<Session> {
            Ok(Session::builder()?
                .with_optimization_level(GraphOptimizationLevel::Level3)?
                .with_intra_threads(self.threads)?
                .with_inter_threads(1)?
                .with_execution_providers([
                    ort::execution_providers::CUDAExecutionProvider::default()
                        .build()
                        .error_on_failure(),
                ])?
                .commit_from_file(path)?)
        };

        match (requested, self.ort_kind) {
            (DeviceMode::DirectMl, "directml") => match try_dml() {
                Ok(s) => Ok((s, "directml", None)),
                Err(e) => build_cpu(Some(format!("DirectML failed: {e}"))),
            },
            (DeviceMode::Cuda, "cuda") => match try_cuda() {
                Ok(s) => Ok((s, "cuda", None)),
                Err(e) => build_cpu(Some(format!("CUDA failed: {e}"))),
            },
            (DeviceMode::Auto, "cuda") => match try_cuda() {
                Ok(s) => Ok((s, "cuda", None)),
                Err(e) => build_cpu(Some(format!("CUDA unavailable: {e}"))),
            },
            (DeviceMode::Auto, "directml") => match try_dml() {
                Ok(s) => Ok((s, "directml", None)),
                Err(e) => build_cpu(Some(format!("DirectML unavailable: {e}"))),
            },
            (DeviceMode::DirectMl, _) => {
                build_cpu(Some("DirectML runtime not installed".into()))
            }
            (DeviceMode::Cuda, _) => {
                build_cpu(Some("CUDA runtime not installed".into()))
            }
            _ => build_cpu(None),
        }
    }

    fn asset(&self, key: &str, path: &str) -> PathBuf {
        std::env::var_os(key).map(PathBuf::from).unwrap_or_else(|| {
            let local = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join(path)));
            if key == "ORT_DYLIB_PATH" {
                return local.unwrap_or_default();
            }
            local
                .filter(|p| p.exists())
                .unwrap_or_else(|| self.root.join(path))
        })
    }
}

fn select_ort_dll(c: &Config, kind: &str) -> (PathBuf, &'static str) {
    let default_cpu = c.asset("ORT_DYLIB_PATH", "onnxruntime.dll");
    let requested = match kind {
        "stt" => DeviceMode::from_env("IRIS_STT_DEVICE", "VOICE_STT_DEVICE", DeviceMode::Auto),
        "tts" => DeviceMode::from_env("IRIS_TTS_DEVICE", "VOICE_TTS_DEVICE", DeviceMode::Cpu),
        "e5" => DeviceMode::from_env("IRIS_E5_DEVICE", "VOICE_E5_DEVICE", DeviceMode::Cpu),
        _ => DeviceMode::Cpu,
    };
    if requested == DeviceMode::Cpu {
        return (default_cpu, "cpu");
    }
    if let Some(explicit) = std::env::var_os("ORT_GPU_DYLIB_PATH").map(PathBuf::from) {
        if explicit.is_absolute() && explicit.is_file() {
            let inferred = if requested == DeviceMode::Cuda
                || explicit.to_string_lossy().to_ascii_lowercase().contains("cuda")
            {
                "cuda"
            } else {
                "directml"
            };
            return (explicit, inferred);
        }
    }
    let cuda_dll = c.root.join("runtime/cuda/onnxruntime.dll");
    let dml_dll = c.root.join("runtime/directml/onnxruntime.dll");
    match requested {
        DeviceMode::Cuda if cuda_dll.is_file() => (cuda_dll, "cuda"),
        DeviceMode::DirectMl if dml_dll.is_file() => (dml_dll, "directml"),
        DeviceMode::Auto if cuda_dll.is_file() => (cuda_dll, "cuda"),
        DeviceMode::Auto if dml_dll.is_file() => (dml_dll, "directml"),
        _ => (default_cpu, "cpu"),
    }
}
type Reply = Result<(Value, Vec<u8>)>;
fn pcm(data: &[u8]) -> Result<Vec<i16>> {
    ensure!(data.len() % 2 == 0, "unaligned PCM16");
    Ok(data
        .chunks_exact(2)
        .map(|p| i16::from_le_bytes([p[0], p[1]]))
        .collect())
}
fn serve(mut run: impl FnMut(&Value, &[u8]) -> Reply) -> Result<()> {
    let mut reader = io::stdin().lock();

    let mut data = Vec::new();
    loop {
        let mut frame = [0; 8];
        if reader.read_exact(&mut frame).is_err() {
            return Ok(());
        }
        let h = u32::from_le_bytes(frame[..4].try_into()?) as usize;
        let b = u32::from_le_bytes(frame[4..].try_into()?) as usize;
        ensure!(h <= 65536 && b <= 16 << 20);
        let mut header = vec![0; h];
        reader.read_exact(&mut header)?;
        let request: Value = serde_json::from_slice(&header)?;
        data.resize(b, 0);
        reader.read_exact(&mut data)?;
        let (mut meta, out) = if request["op"] == "load" {
            (json!({}), vec![])
        } else {
            run(&request, &data).unwrap_or_else(|e| (json!({"error":e.to_string()}), vec![]))
        };
        meta["id"] = request["id"].clone();
        send(&meta, &out)?;
    }
}
fn send(meta: &Value, out: &[u8]) -> Result<()> {
    let mut writer = io::stdout().lock();
    let bytes = serde_json::to_vec(meta)?;
    writer.write_all(&(bytes.len() as u32).to_le_bytes())?;
    writer.write_all(&(out.len() as u32).to_le_bytes())?;
    writer.write_all(&bytes)?;
    writer.write_all(out)?;
    writer.flush()?;
    Ok(())
}
fn verify_cache_path() -> PathBuf {
    std::env::temp_dir().join("iris-model-verify-cache-v1.json")
}

fn load_verify_cache() -> HashMap<String, Value> {
    std::fs::read(verify_cache_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_verify_cache(cache: &HashMap<String, Value>) {
    if let Ok(bytes) = serde_json::to_vec(cache) {
        let path = verify_cache_path();
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

static VERIFY_CACHE: std::sync::OnceLock<Mutex<HashMap<String, Value>>> = std::sync::OnceLock::new();

fn verify(path: &Path, expected: &str) -> Result<()> {
    use sha2::{Digest, Sha256};
    let use_cache = std::env::var("IRIS_DISABLE_VERIFY_CACHE").as_deref() != Ok("1");
    let meta = std::fs::metadata(path)?;
    let size = meta.len();
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().to_string())
        .unwrap_or_else(|| "0".into());
    let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf()).to_string_lossy().into_owned();
    let cache = VERIFY_CACHE.get_or_init(|| Mutex::new(load_verify_cache()));
    if use_cache {
        if let Ok(guard) = cache.lock() {
            if let Some(entry) = guard.get(&key) {
                if entry["size"].as_u64() == Some(size)
                    && entry["mtime_ns"].as_str() == Some(mtime_ns.as_str())
                    && entry["sha256"].as_str() == Some(expected)
                {
                    return Ok(());
                }
            }
        }
    }
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 512 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let actual = format!("{:x}", hash.finalize());
    ensure!(
        actual == expected,
        "model digest mismatch: {}",
        path.display()
    );
    if use_cache {
        if let Ok(mut guard) = cache.lock() {
            guard.insert(key, json!({"size": size, "mtime_ns": mtime_ns, "sha256": expected}));
            save_verify_cache(&guard);
        }
    }
    Ok(())
}
fn check_pack(c: &Config, kind: &str) -> Result<()> {
    match kind {
        "e5" => {
            let d = c.asset("IRIS_E5_DIR", "multilingual-e5-small");
            verify(
                &d.join("model.onnx"),
                "ca456c06b3a9505ddfd9131408916dd79290368331e7d76bb621f1cba6bc8665",
            )?;
            verify(
                &d.join("tokenizer.json"),
                "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39",
            )?;
        }
        "vad" => verify(
            &c.asset("IRIS_SILERO", "silero-vad/6.2.1/silero_vad.onnx"),
            "1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3",
        )?,
        "turn" => verify(
            &c.root.join("smart-turn/3.2/smart-turn-v3.2-cpu.onnx"),
            "2bb026316b14a660486a75b1733cd3fbab8c2fd0314dc9af7be49f8cca967e4f",
        )?,
        "stt" | "tts" | "accent" => {
            if kind == "stt" {
                verify(
                    &c.asset("IRIS_GIGA_FRONTEND", "gigaam_v3.onnx"),
                    "919c3bc8a434b6e733e5fe5dcd247974d0a7b1f2bc5b6995b6ad55f7225e014d",
                )?;
            }
            let catalog: Value =
                serde_json::from_str(include_str!("../../backend/app/model_manager/catalog.json"))?;
            let id = if kind == "stt" {
                "gigaam-v3-rnnt"
            } else {
                "teratts-v2"
            };
            let entry = catalog
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["id"] == id)
                .context("catalog")?;
            let dir = c.root.join(entry["relative_path"].as_str().unwrap());
            for f in entry["files"].as_array().unwrap() {
                let path = f["path"].as_str().unwrap();
                let needed = match kind {
                    "accent" => path.starts_with("ruaccent/"),
                    "tts" => {
                        path.starts_with("models/")
                            || path.starts_with("styles/")
                            || path == "unicode_indexer.json"
                    }
                    _ => path.ends_with(".onnx") || path.ends_with(".txt"),
                };
                if needed {
                    verify(&dir.join(path), f["sha256"].as_str().unwrap())?;
                }
            }
        }
        _ => bail!("unknown worker"),
    }
    Ok(())
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let kind = args.next().context("missing model")?;
    let mut c = Config {
        root: args.next().context("missing root")?.into(),
        threads: args
            .next()
            .context("missing threads")?
            .parse::<usize>()?
            .clamp(1, 8),
        ort_kind: "cpu",
    };
    check_pack(&c, &kind)?;
    let (dll, ort_kind) = select_ort_dll(&c, &kind);
    ensure!(dll.is_absolute() && dll.is_file(), "ORT library required");
    c.ort_kind = ort_kind;
    ort::init_from(dll.to_string_lossy())
        .with_name("iris-model")
        .commit()?;
    match kind.as_str() {
        "accent" => accent::start(&c),
        "stt" => stt::start(&c),
        "vad" => detect::vad(&c),
        "turn" => detect::turn(&c),
        "tts" => tts::start(&c),
        "e5" => e5::start(&c),
        _ => bail!("unknown worker"),
    }
}
