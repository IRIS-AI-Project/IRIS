use super::*;
use tokenizers::{Tokenizer, TruncationParams};
pub fn start(c: &Config) -> Result<()> {
    let dir = c.asset("IRIS_E5_DIR", "multilingual-e5-small");
    let mut tokenizer =
        Tokenizer::from_file(dir.join("tokenizer.json")).map_err(anyhow::Error::from_boxed)?;
    tokenizer
        .with_truncation(Some(TruncationParams {
            max_length: 512,
            ..Default::default()
        }))
        .map_err(anyhow::Error::from_boxed)?;
    tokenizer.with_padding(None);
    let mut model = c.open(dir.join("model.onnx"), false)?;
    serve(|r, _| {
        let prefix = if r["op"] == "query" {
            "query: "
        } else {
            "passage: "
        };
        let input = tokenizer
            .encode(
                format!("{}{}", prefix, r["text"].as_str().context("missing text")?),
                true,
            )
            .map_err(anyhow::Error::from_boxed)?;
        let n = input.len();
        let ids = Tensor::from_array((
            [1, n],
            input
                .get_ids()
                .iter()
                .map(|&x| x as i64)
                .collect::<Vec<_>>(),
        ))?;
        let mask = Tensor::from_array(([1, n], vec![1i64; n]))?;
        let mut inputs = ort::inputs!["input_ids"=>ids,"attention_mask"=>mask];
        if model.inputs.iter().any(|v| v.name == "token_type_ids") {
            inputs.push((
                "token_type_ids".into(),
                Tensor::from_array(([1, n], vec![0i64; n]))?.into(),
            ));
        }
        let y = model.run(inputs)?;
        let (shape, x) = y[0].try_extract_tensor::<f32>()?;
        ensure!(shape.len() == 3 && x.len() == n * 384);
        // Unpadded single sequence: every position contributes to the masked mean.
        let mut v = [0f32; 384];
        for row in x.chunks_exact(384) {
            for (s, t) in v.iter_mut().zip(row) {
                *s += t;
            }
        }
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        ensure!(norm > 0. && norm.is_finite());
        Ok((
            json!({}),
            v.iter().flat_map(|x| (x / norm).to_le_bytes()).collect(),
        ))
    })
}
