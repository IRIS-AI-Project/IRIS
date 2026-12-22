use anyhow::{Context, Result, bail, ensure};
use ort::{session::Session, value::Tensor};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
mod detect;
mod e5;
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
        std::env::var_os(key)
            .map(PathBuf::from)
            .unwrap_or_else(|| self.root.join(path))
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
    let mut writer = io::stdout().lock();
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
        let bytes = serde_json::to_vec(&meta)?;
        writer.write_all(&(bytes.len() as u32).to_le_bytes())?;
        writer.write_all(&(out.len() as u32).to_le_bytes())?;
        writer.write_all(&bytes)?;
        writer.write_all(&out)?;
        writer.flush()?;
    }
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
    let dll = c.asset("ORT_DYLIB_PATH", "onnxruntime.dll");
    ensure!(dll.is_absolute() && dll.is_file(), "ORT library required");
    ort::init_from(dll.to_string_lossy())
        .with_name("iris-model")
        .commit()?;
    match kind.as_str() {
        "stt" => stt::start(&c),
        "vad" => detect::vad(&c),
        "turn" => detect::turn(&c),
        "tts" => tts::start(&c),
        "e5" => e5::start(&c),
        _ => bail!("unknown worker"),
    }
}
