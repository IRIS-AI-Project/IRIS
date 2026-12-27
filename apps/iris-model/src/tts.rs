use super::*;
use ndarray::s;
use unicode_normalization::UnicodeNormalization;

use std::collections::HashMap;
use std::sync::OnceLock;

// NumPy default_rng(seed).standard_normal uses 256 equal-area strips.
// Precompute the strip boundaries once per process.
fn ziggurat_tables() -> &'static ([f64; 257], [f64; 256]) {
    static TABLES: OnceLock<([f64; 257], [f64; 256])> = OnceLock::new();
    TABLES.get_or_init(|| {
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
        (x, f)
    })
}

fn noise(seed: u64, n: usize) -> Vec<f32> {
    const R: f64 = 3.654152885361009;
    let (x, f) = ziggurat_tables();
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

#[test]
fn sanitize_strips_unsupported_chars_and_preserves_tags() {
    let mut table = vec![-1i64; 65536];
    for ch in "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZабвгдеёжзийклмнопрстуфхцчшщъыьэюяАБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯ0123456789 .,!?:;+-'\"()<>/".chars() {
        for c in ch.nfkd() {
            table[c as usize] = 1;
        }
    }
    let (cleaned, has_alnum) = sanitize_model_text_for_table(
        "<ru>Прив+ет — „мир“ [тест] {ok} 😀 50%</ru>",
        &table,
    );
    assert!(has_alnum);
    assert_eq!(cleaned, "<ru>Прив+ет  мир тест ok  50</ru>");
    let (_, only_sym) = sanitize_model_text_for_table("<ru>— 😀 [ ]</ru>", &table);
    assert!(!only_sym);
}

#[test]
fn scale_applies_tighter_styles_and_tempo() {
    assert!((scale(&json!({"style": "normal", "tempo": 1.0})) - 1.0).abs() < 1e-6);
    assert!((scale(&json!({"style": "calm", "expression": "natural", "tempo": 1.0})) - 1.10).abs() < 1e-6);
    assert!((scale(&json!({"style": "thoughtful", "expression": "natural", "tempo": 1.0})) - 1.08).abs() < 1e-6);
    assert!(scale(&json!({"style": "normal", "tempo": 1.2})) < 0.85);
}
fn load_style_vec(path: PathBuf, shape: [usize; 3]) -> Result<Vec<f32>> {
    let bytes = std::fs::read(path)?;
    ensure!(bytes.len() >= 10 && bytes.starts_with(b"\x93NUMPY\x01\x00"));
    let start = 10 + u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
    let header = std::str::from_utf8(bytes.get(10..start).context("npy")?)?;
    ensure!(
        header.contains("<f4")
            && header.contains("False")
            && header.contains(&format!("(1, {}, {})", shape[1], shape[2]))
    );
    Ok(bytes[start..]
        .chunks_exact(4)
        .map(|p| f32::from_le_bytes(p.try_into().unwrap()))
        .collect())
}
fn sanitize_model_text_for_table(text: &str, table: &[i64]) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let mut has_alnum = false;
    let mut rest = text;
    while !rest.is_empty() {
        let tag = ["<ru>", "</ru>", "<en>", "</en>"]
            .into_iter()
            .find(|t| rest.starts_with(t));
        if let Some(t) = tag {
            out.push_str(t);
            rest = &rest[t.len()..];
            continue;
        }
        let ch = rest.chars().next().unwrap();
        let supported = ch
            .nfd() // NFKD handled below for exact parity with encoder
            .next()
            .is_some()
            && ch
                .nfkd()
                .all(|c| table.get(c as usize).copied().unwrap_or(-1) >= 0);
        if supported {
            if ch.is_alphanumeric() {
                has_alnum = true;
            }
            out.push(ch);
        }
        rest = &rest[ch.len_utf8()..];
    }
    (out, has_alnum)
}

fn truncate_model_text_for_tokens(text: &str, table: &[i64], max_tokens: usize) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut count = 0usize;
    let mut open_tag: Option<&'static str> = None;
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(t) = ["<ru>", "</ru>", "<en>", "</en>"]
            .into_iter()
            .find(|t| rest.starts_with(t))
        {
            let t_len = t.nfkd().count();
            let close_reserve = if t == "<ru>" || t == "<en>" { 5 } else { 0 };
            if count + t_len + close_reserve > max_tokens {
                break;
            }
            kept.push_str(t);
            count += t_len;
            open_tag = match t {
                "<ru>" => Some("</ru>"),
                "<en>" => Some("</en>"),
                _ => None,
            };
            rest = &rest[t.len()..];
            continue;
        }
        let ch = rest.chars().next().unwrap();
        let ch_len = ch.nfkd().count();
        let close_reserve = open_tag.map_or(0, str::len);
        if count + ch_len + close_reserve > max_tokens {
            if let Some(pos) = kept.rfind(char::is_whitespace) {
                if pos > open_tag.map_or(0, |_| 4) {
                    kept.truncate(pos);
                }
            }
            break;
        }
        if ch.nfkd().all(|c| table.get(c as usize).copied().unwrap_or(-1) >= 0) {
            kept.push(ch);
            count += ch_len;
        }
        rest = &rest[ch.len_utf8()..];
    }
    if let Some(close) = open_tag {
        kept.push_str(close);
    }
    kept
}

fn scale(r: &Value) -> f64 {
    let style = match r["style"].as_str() {
        Some("calm") => 1.10,
        Some("thoughtful") => 1.08,
        Some("energetic") => 0.90,
        Some("assertive") => 0.92,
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
    let mode = DeviceMode::from_env("IRIS_TTS_DEVICE", "VOICE_TTS_DEVICE", DeviceMode::Cpu);
    let open_cpu = |name: &str| c.open(root.join("models").join(name), false);
    let mut encoder = open_cpu("text_encoder.onnx")?;
    let mut predictor = open_cpu("duration_predictor.onnx")?;
    let sampler_name = if std::env::var("IRIS_TTS_DIFFUSION")
        .or_else(|_| std::env::var("VOICE_TERATTS_DIFFUSION_MODEL"))
        .as_deref()
        == Ok("teacher")
    {
        "sampler_teacher_8step.onnx"
    } else {
        "sampler_distilled_cfg3_8step.onnx"
    };
    let (mut sampler, mut active_device, mut fallback_reason) =
        c.open_with_device(root.join("models").join(sampler_name), mode)?;
    let (mut vocoder, voc_dev, voc_fb) =
        c.open_with_device(root.join("models").join("vocoder.onnx"), mode)?;
    if active_device == "cpu" && voc_dev != "cpu" {
        active_device = voc_dev;
    }
    if fallback_reason.is_none() {
        fallback_reason = voc_fb;
    }
    let table: Vec<i64> =
        serde_json::from_slice(&std::fs::read(root.join("unicode_indexer.json"))?)?;
    ensure!(table.len() == 65536);
    let mut style_cache: HashMap<String, (Vec<f32>, Vec<f32>)> = HashMap::new();
    serve(|r, _| {
        let voice = r["voice"].as_str().unwrap_or("ru_f1");
        ensure!(
            !voice.is_empty()
                && voice
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || v == b'_')
        );
        if !style_cache.contains_key(voice) {
            let dir = root.join("styles").join(voice);
            let ttl_v = load_style_vec(dir.join("style_ttl.npy"), [1, 50, 256])?;
            let dp_v = load_style_vec(dir.join("style_dp.npy"), [1, 8, 16])?;
            style_cache.insert(voice.to_owned(), (ttl_v, dp_v));
        }
        let (ttl_vec, dp_vec) = &style_cache[voice];
        let ttl = Tensor::from_array(([1, 50, 256], ttl_vec.clone()))?;
        let dp = Tensor::from_array(([1, 8, 16], dp_vec.clone()))?;
        let raw_text = r["model_text"].as_str().context("requires prepared text")?;
        let (filtered_text, has_alnum) = sanitize_model_text_for_table(raw_text, &table);
        if !has_alnum {
            return Ok((
                json!({
                    "sample_rate": 44100,
                    "skipped": true,
                    "device": active_device,
                    "fallback_reason": fallback_reason,
                }),
                vec![],
            ));
        }
        let text = truncate_model_text_for_tokens(&filtered_text, &table, 1024);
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
        let seconds = d[0].try_extract_tensor::<f32>()?.1[0] as f64 * scale(r) / 1.16;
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
            // Delivery normalizes a whole phrase before it can be played.
            // On CPU, avoid decoding 20 frames of overlap every 16 frames
            // when no partial audio can be sent to the caller.
            .unwrap_or(if r["delivery"] == true && voc_dev == "cpu" { 64 } else { 16 })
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
        Ok((
            json!({
                "sample_rate": 44100,
                "duration_scale": scale(r),
                "device": active_device,
                "fallback_reason": fallback_reason,
            }),
            pcm,
        ))
    })
}
