use anyhow::{Context, Result, bail, ensure};
use ort::{session::Session, value::Tensor};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
mod accent;
mod delivery;
mod detect;
mod e5;
mod normalize;
mod russian;
mod stt;
mod tts;
struct Config {
    root: PathBuf,
    threads: usize,
}
impl Config {
    fn open(&self, path: impl AsRef<Path>, cuda: bool) -> Result<Session> {
        let mut builder = Session::builder()?
            .with_intra_threads(self.threads)?
            .with_inter_threads(1)?
            .with_config_entry("session.intra_op.allow_spinning", "0")?
            .with_config_entry("session.inter_op.allow_spinning", "0")?;
        if cuda {
            builder = builder.with_execution_providers([
                ort::execution_providers::CUDAExecutionProvider::default()
                    .build()
                    .error_on_failure(),
            ])?;
        }
        Ok(builder.commit_from_file(path)?)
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
fn verify(path: &Path, expected: &str) -> Result<()> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    ensure!(
        format!("{:x}", hash.finalize()) == expected,
        "model digest mismatch: {}",
        path.display()
    );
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
    let c = Config {
        root: args.next().context("missing root")?.into(),
        threads: args
            .next()
            .context("missing threads")?
            .parse::<usize>()?
            .clamp(1, 8),
    };
    check_pack(&c, &kind)?;
    let dll = c.asset("ORT_DYLIB_PATH", "onnxruntime.dll");
    ensure!(dll.is_absolute() && dll.is_file(), "ORT library required");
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
