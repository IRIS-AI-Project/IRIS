use super::*;
struct Rnnt {
    pre: Session,
    enc: Session,
    dec: Session,
    joint: Session,
    vocab: Vec<String>,
    device: &'static str,
    fallback_reason: Option<String>,
    frame_buf: Vec<f32>,
}
impl Rnnt {
    fn load(c: &Config, mode: DeviceMode) -> Result<Self> {
        let dir = c
            .root
            .join("gigaam-v3-rnnt-onnx/322c3b29492673eb7d0b434bfa9dfb8653e34d02");
        let vocab = std::fs::read_to_string(dir.join("v3_vocab.txt"))?
            .lines()
            .enumerate()
            .map(|(i, l)| {
                let (token, id) = l.rsplit_once(' ').context("vocabulary")?;
                ensure!(i == id.parse::<usize>()?);
                Ok(token.replace('▁', " "))
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(vocab.len() == 34 && vocab[33] == "<blk>");
        let (enc, enc_dev, enc_fb) =
            c.open_with_device(dir.join("v3_rnnt_encoder.onnx"), mode)?;
        // Decoder & joint run tiny per-token LSTM steps; CPU avoids per-token GPU launch overhead.
        Ok(Self {
            pre: c.open(c.asset("IRIS_GIGA_FRONTEND", "gigaam_v3.onnx"), false)?,
            enc,
            dec: c.open(dir.join("v3_rnnt_decoder.onnx"), false)?,
            joint: c.open(dir.join("v3_rnnt_joint.onnx"), false)?,
            vocab,
            device: enc_dev,
            fallback_reason: enc_fb,
            frame_buf: Vec::new(),
        })
    }
    fn infer(&mut self, a: &[i16]) -> Result<String> {
        let wave: Vec<_> = a.iter().map(|&v| v as f32 / 32768.).collect();
        let pre = self.pre.run(ort::inputs![
            Tensor::from_array(([1, a.len()], wave))?,
            Tensor::from_array(([1], vec![a.len() as i64]))?
        ])?;
        let encoded = self
            .enc
            .run(ort::inputs!["audio_signal"=>&pre["features"],"length"=>&pre["features_lens"]])?;
        let (shape, x) = encoded["encoded"].try_extract_tensor::<f32>()?;
        let steps = encoded["encoded_len"].try_extract_tensor::<i32>()?.1[0] as usize;
        let (width, stride) = (shape[1] as usize, shape[2] as usize);
        ensure!(steps <= stride);
        let mut h = vec![0f32; 320];
        let mut cell = h.clone();
        let mut token = 33i64;
        let mut cached = None;
        let mut text = String::new();
        self.frame_buf.resize(width, 0.0);
        for t in 0..steps {
            for i in 0..width {
                self.frame_buf[i] = x[i * stride + t];
            }
            let frame = Tensor::from_array(([1, width, 1], self.frame_buf.clone()))?;
            for _ in 0..3 {
                if cached.is_none() {
                    let d = self.dec.run(ort::inputs![
                        "x" => Tensor::from_array(([1,1],vec![token]))?,
                        "h.1" => Tensor::from_array(([1,1,320],h.clone()))?,
                        "c.1" => Tensor::from_array(([1,1,320],cell.clone()))?
                    ])?;
                    h.copy_from_slice(d["h"].try_extract_tensor::<f32>()?.1);
                    cell.copy_from_slice(d["c"].try_extract_tensor::<f32>()?.1);
                    cached = Some(Tensor::from_array((
                        [1, 320, 1],
                        d["dec"].try_extract_tensor::<f32>()?.1.to_vec(),
                    ))?);
                }
                let out = self
                    .joint
                    .run(ort::inputs!["enc"=>&frame,"dec"=>cached.as_ref().unwrap()])?;
                let logits = out["joint"].try_extract_tensor::<f32>()?.1;
                let best = (0..logits.len())
                    .reduce(|i, j| if logits[j] > logits[i] { j } else { i })
                    .context("empty logits")?;
                if best == 33 {
                    break;
                }
                text.push_str(self.vocab.get(best).context("unknown token")?);
                token = best as i64;
                cached = None;
            }
        }
        Ok(text.trim().to_owned())
    }
}
fn chunks(a: &[i16]) -> Vec<&[i16]> {
    let mut start = 0usize;
    let mut parts = vec![];
    while a.len() - start > 384000 {
        let end = (start + 368000).min(a.len() - 80000);
        let cut = (start + 256000..=end - 1600)
            .step_by(1600)
            .min_by_key(|&i| {
                a[i..i + 1600]
                    .iter()
                    .map(|&v| i64::from(v).pow(2))
                    .sum::<i64>()
            })
            .unwrap()
            + 800;
        parts.push(&a[start.saturating_sub(12000)..cut]);
        start = cut;
    }
    parts.push(&a[start.saturating_sub(12000)..]);
    parts
}
fn merge(words: &mut Vec<String>, text: &str) {
    let next: Vec<_> = text.split_whitespace().collect();
    let n = (1..=8.min(words.len()).min(next.len()))
        .rev()
        .find(|&n| {
            words[words.len() - n..]
                .iter()
                .zip(&next)
                .all(|(a, b)| a.to_lowercase() == b.to_lowercase())
        })
        .unwrap_or(0);
    words.extend(next[n..].iter().map(|s| s.to_string()))
}
pub fn start(c: &Config) -> Result<()> {
    let mode = DeviceMode::from_env("IRIS_STT_DEVICE", "VOICE_STT_DEVICE", DeviceMode::Auto);
    let mut m = Rnnt::load(c, mode)?;
    let mut cache: Vec<(Vec<i16>, String)> = vec![];
    serve(|r, data| {
        if r["op"] == "reset" {
            cache.clear();
            return Ok((json!({}), vec![]));
        }
        let a = pcm(data)?;
        ensure!(!a.is_empty());
        let parts = chunks(&a);
        let mut words = vec![];
        let mut reused = 0;
        let mut next = vec![];
        for (i, &part) in parts.iter().enumerate() {
            if r["op"] == "prefix" && (i + 1 == parts.len() || a.len() < part.len() + 80000) {
                break;
            }
            let text = if let Some((_, s)) = cache.get(i).filter(|(p, _)| p == part) {
                reused += 1;
                s.clone()
            } else {
                match m.infer(part) {
                    Err(err) if m.device != "cpu" => {
                        let reason = format!("{} runtime fallback: {err}", m.device);
                        m = Rnnt::load(c, DeviceMode::Cpu)?;
                        m.fallback_reason = Some(reason);
                        m.infer(part)?
                    }
                    v => v?,
                }
            };
            merge(&mut words, &text);
            if r["op"] == "prefix" || r["op"] == "speculate" {
                next.push((part.to_vec(), text))
            }
        }
        cache = next;
        Ok((
            json!({
                "text": words.join(" "),
                "reused": reused,
                "cuda": m.device == "cuda",
                "device": m.device,
                "fallback_reason": m.fallback_reason,
            }),
            vec![],
        ))
    })
}
#[test]
fn overlap() {
    let a = vec![0; 480000];
    let p = chunks(&a);
    assert_eq!(p[0].len() + p[1].len(), 492000);
    let mut w = vec![];
    merge(&mut w, "Это тест");
    merge(&mut w, "ТЕСТ связи");
    assert_eq!(w.join(" "), "Это тест связи");
}
