use super::*;
use ndarray::s;
use unicode_normalization::UnicodeNormalization;

// NumPy default_rng(seed).standard_normal uses 256 equal-area strips.
// Reconstruct the boundaries once per utterance instead of shipping tables.
fn noise(seed: u64, n: usize) -> Vec<f32> {
    const R: f64 = 3.654152885361009;
    const AREA: f64 = 0.004928673233974655;
    let mut x = [0f64; 257];
    let mut f = [1f64; 256];
    x[255] = R;
    f[255] = (-0.5 * R * R).exp();
    x[256] = AREA / f[255];
    for i in (1..255).rev() {
        f[i] = f[i + 1] + AREA / x[i + 1];
        x[i] = (-2. * f[i].ln()).sqrt();
    }
    let mut rng = pcg64_np::numpy_pcg64_from_seed(seed);
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let bits = rng.next_u64();
        let i = (bits & 255) as usize;
        let mag = (bits >> 9) & ((1u64 << 52) - 1);
        let z = mag as f64 / 4503599627370496. * x[if i == 0 { 256 } else { i }];
        let sign = if bits & 256 == 0 { 1. } else { -1. };
        if z < x[if i == 0 { 255 } else { i - 1 }] {
            out.push((sign * z) as f32);
        } else if i == 0 {
            loop {
                let a = -(-rng.gen_f64()).ln_1p() / R;
                let b = -(-rng.gen_f64()).ln_1p();
                if 2. * b > a * a {
                    out.push((if mag & 256 == 0 { R + a } else { -R - a }) as f32);
                    break;
                }
            }
        } else if f[i] + rng.gen_f64() * (f[i - 1] - f[i]) < (-0.5 * z * z).exp() {
            out.push((sign * z) as f32);
        }
    }
    out
}
#[test]
fn numpy_seed() {
    assert_eq!(
        noise(1234, 4),
        vec![-1.6038368, 0.064099915, 0.7408913, 0.1526192]
    );
}
fn style(path: PathBuf, shape: [usize; 3]) -> Result<Tensor<f32>> {
    let bytes = std::fs::read(path)?;
    ensure!(bytes.len() >= 10 && bytes.starts_with(b"\x93NUMPY\x01\x00"));
    let start = 10 + u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
    let header = std::str::from_utf8(bytes.get(10..start).context("npy")?)?;
    ensure!(
        header.contains("<f4")
            && header.contains("False")
            && header.contains(&format!("(1, {}, {})", shape[1], shape[2]))
    );
    Ok(Tensor::from_array((
        shape,
        bytes[start..]
            .chunks_exact(4)
            .map(|p| f32::from_le_bytes(p.try_into().unwrap()))
            .collect::<Vec<_>>(),
    ))?)
}
fn scale(r: &Value) -> f64 {
    let style = match r["style"].as_str() {
        Some("calm") => 1.18,
        Some("thoughtful") => 1.15,
        Some("energetic") => 0.88,
        Some("assertive") => 0.90,
        _ => 1.,
    };
    let strength = match r["expression"].as_str() {
        Some("minimal") => 0.45,
        Some("noticeable") => 1.6,
        _ => 1.,
    };
    (1f64 + (style - 1.) * strength).clamp(0.75, 1.3)
        / r["tempo"].as_f64().unwrap_or(1.).clamp(0.7, 1.3)
}
pub fn start(c: &Config) -> Result<()> {
    let root = c
        .root
        .join("teratts-v2/f05ea799094571a3553904a555df3834fb0b963b");
    let open = |name: &str| c.open(root.join("models").join(name), false);
    let mut encoder = open("text_encoder.onnx")?;
    let mut predictor = open("duration_predictor.onnx")?;
    let mut sampler = open(
        if std::env::var("IRIS_TTS_DIFFUSION")
            .or_else(|_| std::env::var("VOICE_TERATTS_DIFFUSION_MODEL"))
            .as_deref()
            == Ok("teacher")
        {
            "sampler_teacher_8step.onnx"
        } else {
            "sampler_distilled_cfg3_8step.onnx"
        },
    )?;
    let mut vocoder = open("vocoder.onnx")?;
    let table: Vec<i64> =
        serde_json::from_slice(&std::fs::read(root.join("unicode_indexer.json"))?)?;
    ensure!(table.len() == 65536);
    serve(|r, _| {
        let voice = r["voice"].as_str().unwrap_or("ru_f1");
        ensure!(
            !voice.is_empty()
                && voice
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || v == b'_')
        );
        let dir = root.join("styles").join(voice);
        let ttl = style(dir.join("style_ttl.npy"), [1, 50, 256])?;
        let dp = style(dir.join("style_dp.npy"), [1, 8, 16])?;
        let text = r["model_text"].as_str().context("requires prepared text")?;
        let tokens = |duration: bool| -> Result<_> {
            let ids = text
                .nfkd()
                .filter(|v| !duration || *v != '+')
                .map(|v| table.get(v as usize).copied().unwrap_or(-1))
                .collect::<Vec<_>>();
            let n = ids.len();
            ensure!(
                (1..=1024).contains(&n) && ids.iter().all(|&x| x >= 0),
                "invalid Tera tokens"
            );
            Ok((
                Tensor::from_array(([1, n], ids))?,
                Tensor::from_array(([1, 1, n], vec![1f32; n]))?,
            ))
        };
        let (ids, mask) = tokens(false)?;
        let (dur, dm) = tokens(true)?;
        let emb =
            encoder.run(ort::inputs!["text_ids"=>ids,"style_ttl"=>&ttl,"text_mask"=>&mask])?;
        let d = predictor.run(ort::inputs!["text_ids"=>dur,"style_dp"=>dp,"text_mask"=>dm])?;
        let seconds = d[0].try_extract_tensor::<f32>()?.1[0] as f64 * scale(r) / 1.05;
        ensure!(seconds > 0. && seconds <= 60., "invalid duration");
        let samples = (seconds * 44100.).round_ties_even() as usize;
        let n = (seconds * 44100. / 3072.).ceil() as usize;
        let z = noise(
            r["seed"]
                .as_u64()
                .or_else(|| std::env::var("VOICE_TERATTS_SEED").ok()?.parse().ok())
                .unwrap_or(1234),
            144 * n,
        );
        let y = sampler.run(ort::inputs![
            "initial_latent" => Tensor::from_array(([1,144,n],z))?,
            "text_emb" => &emb[0],
            "style_ttl" => ttl,
            "latent_mask" => Tensor::from_array(([1,1,n],vec![1f32;n]))?,
            "text_mask" => mask,
            "guidance" => Tensor::from_array(([1],vec![3f32]))?
        ])?;
        let latent = y[0].try_extract_array::<f32>()?;
        let streaming = r["stream"] == true && r["delivery"] != true;
        let mut pcm = Vec::new();
        let chunk = r["chunk_frames"]
            .as_u64()
            .or_else(|| {
                std::env::var("VOICE_TERATTS_CHUNK_FRAMES")
                    .ok()?
                    .parse()
                    .ok()
            })
            .unwrap_or(16)
            .clamp(1, 256) as usize;
        for i in (0..n).step_by(chunk) {
            let begin = i.saturating_sub(20);
            let end = (i + chunk).min(n);
            let input = latent.slice(s![.., .., begin..end]).to_owned();
            let decoded = vocoder.run(ort::inputs![Tensor::from_array(input)?])?;
            let data = decoded[0].try_extract_tensor::<f32>()?.1;
            let skip = (i - begin) * 3072;
            let take = ((end - i) * 3072).min(samples.saturating_sub(i * 3072));
            for &v in data
                .get(skip..skip + take)
                .context("short vocoder output")?
            {
                pcm.extend_from_slice(&((v.clamp(-1., 1.) * 32767.) as i16).to_le_bytes());
            }
            if streaming && end < n {
                send(&json!({"id":r["id"],"more":true,"sample_rate":44100}), &pcm)?;
                pcm.clear();
            }
        }
        if r["delivery"] == true {
            pcm = crate::delivery::apply(&pcm, r)?;
        }
        Ok((json!({"sample_rate":44100,"duration_scale":scale(r)}), pcm))
    })
}
