//! Full Tera RUAccent path: usage, contextual ё, homograph ranking and unseen words.
use super::*;
use flate2::read::GzDecoder;
use regex::Regex;
use std::collections::HashMap;
use tokenizers::{PaddingParams, Tokenizer, TruncationParams};

struct Net {
    model: Session,
    labels: Value,
    tok: Option<Tokenizer>,
}
fn best(a: &[f32]) -> usize {
    (0..a.len())
        .reduce(|i, j| if a[j] > a[i] { j } else { i })
        .unwrap()
}
impl Net {
    fn load(c: &Config, root: &Path, name: &str) -> Result<Self> {
        let dir = root.join("nn").join(name);
        let cfg: Value = serde_json::from_slice(&std::fs::read(dir.join("config.json"))?)?;
        let tok = if name == "nn_accent" {
            None
        } else {
            let mut t = Tokenizer::from_file(dir.join("tokenizer.json"))
                .map_err(anyhow::Error::from_boxed)?;
            if name.contains("omograph/") {
                t.with_truncation(Some(TruncationParams {
                    max_length: 512,
                    ..Default::default()
                }))
                .map_err(anyhow::Error::from_boxed)?;
                let pad = t.token_to_id("<pad>").context("pad")?;
                t.with_padding(Some(PaddingParams {
                    pad_id: pad,
                    pad_token: "<pad>".into(),
                    ..Default::default()
                }));
            } else {
                t.with_truncation(None).map_err(anyhow::Error::from_boxed)?;
            }
            Some(t)
        };
        Ok(Self {
            model: c.open(dir.join("model.onnx"), false)?,
            labels: cfg["id2label"].clone(),
            tok,
        })
    }
    fn predict(
        &mut self,
        b: usize,
        ids: Vec<i64>,
        mask: Vec<i64>,
        types: Vec<i64>,
    ) -> Result<Vec<Vec<f32>>> {
        let shape = [b, ids.len() / b];
        let mut inputs = ort::inputs!["input_ids"=>Tensor::from_array((shape,ids))?];
        for (key, x) in [("attention_mask", mask), ("token_type_ids", types)] {
            if self.model.inputs.iter().any(|i| i.name == key) {
                inputs.push((key.into(), Tensor::from_array((shape, x))?.into()));
            }
        }
        let out = self.model.run(inputs)?;
        let (shape, x) = out[0].try_extract_tensor::<f32>()?;
        Ok(x.chunks_exact(*shape.last().unwrap() as usize)
            .map(|p| {
                let max = p[best(p)];
                let mut row = p.iter().map(|x| (x - max).exp()).collect::<Vec<_>>();
                let sum = row.iter().sum::<f32>();
                for x in &mut row {
                    *x /= sum
                }
                row
            })
            .collect())
    }
    fn labels(&mut self, s: &str) -> Result<Vec<String>> {
        let e = self
            .tok
            .as_ref()
            .unwrap()
            .encode(s, true)
            .map_err(anyhow::Error::from_boxed)?;
        let rows = self.predict(
            1,
            e.get_ids().iter().map(|&x| x as i64).collect(),
            vec![1; e.len()],
            vec![0; e.len()],
        )?;
        let mut groups: Vec<Vec<f32>> = vec![];
        for (i, row) in rows.into_iter().enumerate() {
            if e.get_special_tokens_mask()[i] != 0 {
                continue;
            }
            let token = &e.get_tokens()[i];
            let (a, b) = e.get_offsets()[i];
            if token != "[UNK]"
                && token.chars().count() != s[a..b].chars().count()
                && let Some(last) = groups.last_mut()
            {
                for (x, y) in last.iter_mut().zip(row) {
                    *x += y;
                }
            } else {
                groups.push(row)
            }
        }
        Ok(groups
            .iter()
            .map(|g| {
                self.labels[best(g).to_string()]
                    .as_str()
                    .unwrap_or("")
                    .to_string()
            })
            .collect())
    }
    fn choose(&mut self, context: String, variants: &[String]) -> Result<String> {
        let context = Regex::new(r"\s+([,.?!:;…])")?.replace_all(&context, "$1");
        let e = self
            .tok
            .as_ref()
            .unwrap()
            .encode_batch(
                variants
                    .iter()
                    .map(|v| (context.as_ref(), v.as_str()))
                    .collect(),
                true,
            )
            .map_err(anyhow::Error::from_boxed)?;
        let rows = self.predict(
            e.len(),
            e.iter()
                .flat_map(|x| x.get_ids())
                .map(|&x| x as i64)
                .collect(),
            e.iter()
                .flat_map(|x| x.get_attention_mask())
                .map(|&x| x as i64)
                .collect(),
            e.iter()
                .flat_map(|x| x.get_type_ids())
                .map(|&x| x as i64)
                .collect(),
        )?;
        Ok(variants[best(&rows.iter().map(|r| r[1]).collect::<Vec<_>>())].clone())
    }
    fn unseen(&mut self, word: &str, vocab: &HashMap<String, i64>) -> Result<String> {
        let mut ids = vec![vocab["[bos]"]];
        ids.extend(
            word.to_lowercase()
                .chars()
                .map(|x| *vocab.get(&x.to_string()).unwrap_or(&vocab["[unk]"])),
        );
        ids.push(vocab["[eos]"]);
        let n = ids.len();
        let rows = self.predict(1, ids, vec![1; n], vec![0; n])?;
        let mut s = String::new();
        for (ch, row) in word.chars().zip(rows.iter().skip(1)) {
            let i = best(row);
            if row[i] >= 0.55
                && !matches!(
                    self.labels[i.to_string()].as_str(),
                    Some("NO" | "STRESS_SECONDARY")
                )
            {
                s.push('+');
            }
            s.push(ch);
        }
        Ok(s)
    }
}
type Dict = HashMap<String, String>;
struct Accent<'a> {
    usage: Net,
    yo: Net,
    hom: Net,
    chars: Net,
    vocab: HashMap<String, i64>,
    accents: HashMap<&'a str, &'a str>,
    yo_words: Dict,
    yo_hom: Dict,
    variants: HashMap<String, Vec<String>>,
    sentence: Regex,
    token: Regex,
    cleanup: Regex,
    manual: Regex,
}
impl<'a> Accent<'a> {
    fn load(c: &Config, storage: &'a mut Vec<u8>) -> Result<Self> {
        let root = c
            .root
            .join("teratts-v2/f05ea799094571a3553904a555df3834fb0b963b/ruaccent");
        let dict = |name: &str| -> Result<_> {
            Ok(GzDecoder::new(std::io::BufReader::new(
                std::fs::File::open(root.join("dictionary").join(format!("{name}.json.gz")))?,
            )))
        };
        // This revision has no JSON escapes. Borrow strings from one decompressed buffer
        // instead of allocating more than six million small strings.
        dict("accents")?.read_to_end(storage)?;
        let mut variants: HashMap<String, Vec<String>> =
            serde_json::from_reader(dict("omographs")?)?;
        variants.insert("коса".into(), vec!["к+оса".into(), "кос+а".into()]);
        Ok(Self {
            usage: Net::load(c, &root, "nn_stress_usage_predictor")?,
            yo: Net::load(c, &root, "nn_yo_homograph_resolver")?,
            hom: Net::load(c, &root, "nn_omograph/turbo3.1")?,
            chars: Net::load(c, &root, "nn_accent")?,
            vocab: std::fs::read_to_string(root.join("nn/nn_accent/vocab.txt"))?
                .lines()
                .enumerate()
                .map(|(i, s)| (s.to_string(), i as i64))
                .collect(),
            accents: serde_json::from_slice(storage)?,
            yo_words: serde_json::from_reader(dict("yo_words")?)?,
            yo_hom: serde_json::from_reader(dict("yo_homographs")?)?,
            variants,
            sentence: Regex::new(r#"[^.!?…]+[.!?…]*["»“]*"#)?,
            token: Regex::new(r"\w+|[^\w\s]+")?,
            cleanup: Regex::new(r"[^a-zA-Z0-9\sа-яА-ЯёЁ.,!?:;'()«»\-]")?,
            manual: Regex::new(r"(?i)[а-яё+\-]*\+[а-яё+\-]+")?,
        })
    }
    fn auto(&mut self, text: &str) -> Result<String> {
        let spaced = text.replace(['—', '–'], "; ");
        let clean = self.cleanup.replace_all(&spaced, "");
        let mut out = String::new();
        let mut end = 0;
        for m in self.sentence.find_iter(&clean) {
            out.push_str(&clean[end..m.start()]);
            end = m.end();
            let s = m.as_str();
            let normalized = s.replace(" - ", " ~ ");
            let spans: Vec<_> = self.token.find_iter(&normalized).collect();
            let mut words: Vec<_> = spans.iter().map(|m| m.as_str().to_string()).collect();
            if words.is_empty() {
                out.push_str(s);
                continue;
            }
            let usages = self.usage.labels(s)?;
            let lower = s.to_lowercase();
            let yo = if lower.contains('е') {
                self.yo.labels(&lower)?
            } else {
                vec![]
            };
            for (i, w) in words.iter_mut().enumerate() {
                let dict = if yo.get(i).is_some_and(|x| x == "YO") {
                    &self.yo_hom
                } else {
                    &self.yo_words
                };
                if let Some(v) = dict.get(&w.to_lowercase()) {
                    *w = w
                        .chars()
                        .zip(v.chars())
                        .map(|(a, b)| {
                            if a.is_uppercase() {
                                b.to_uppercase().next().unwrap()
                            } else {
                                b
                            }
                        })
                        .collect();
                }
            }
            for i in 0..words.len() {
                if let Some(v) = self.variants.get(&words[i].to_lowercase()) {
                    let mut ctx = words.clone();
                    ctx[i] = format!(" <w>{}</w> ", words[i]);
                    words[i] = self.hom.choose(ctx.join(" "), v)?;
                }
            }
            let mut pos = 0;
            let mut result = String::new();
            for (i, (w, span)) in words.iter_mut().zip(spans).enumerate() {
                if !w.contains('+') && usages.get(i).is_some_and(|x| x == "STRESS") {
                    let key = w.to_lowercase();
                    if let Some(target) = self.accents.get(key.as_str()).filter(|v| **v != key) {
                        let mut chars: Vec<_> = w.chars().collect();
                        for (extra, (index, _)) in target
                            .chars()
                            .enumerate()
                            .filter(|(_, c)| *c == '+')
                            .enumerate()
                        {
                            chars.insert((index + extra).min(chars.len()), '+');
                        }
                        *w = chars.into_iter().collect();
                    } else if !key.chars().any(|c| c.is_ascii_punctuation())
                        && key.chars().filter(|&c| "аеёиоуыэюя".contains(c)).count() > 1
                    {
                        *w = self.chars.unseen(w, &self.vocab)?;
                    }
                }
                result.push_str(&normalized[pos..span.start()]);
                result.push_str(w);
                pos = span.end();
            }
            result.push_str(&normalized[pos..]);
            for ch in r##"!"#$%&'()*,./:;<=>?@[\]^_`{|}~-"##.chars() {
                result = result.replace(&format!(" {ch}"), &ch.to_string());
            }
            out.push_str(&result.replace("- ", "-").replace('~', "-"));
        }
        out.push_str(&clean[end..]);
        Ok(out)
    }
    fn apply(&mut self, text: &str) -> Result<String> {
        let mut out = String::new();
        let mut pos = 0;
        for m in self.manual.clone().find_iter(text) {
            out.push_str(&self.auto(&text[pos..m.start()])?);
            out.push_str(m.as_str());
            pos = m.end();
        }
        out.push_str(&self.auto(&text[pos..])?);
        Ok(out)
    }
}
pub fn start(c: &Config) -> Result<()> {
    let mut storage = Vec::with_capacity(175_538_625);
    let mut a = Accent::load(c, &mut storage)?;
    serve(|r, _| {
        let mut result = String::new();
        for (lang, text) in crate::normalize::spans(r)? {
            let value = if lang == "ru" { a.apply(&text)? } else { text };
            result.push_str(&format!("<{lang}>{value}</{lang}>"));
        }
        Ok((json!({"model_text":result}), vec![]))
    })
}
