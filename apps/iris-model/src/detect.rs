use super::*;
use rustfft::{FftPlanner, num_complex::Complex32};
pub fn vad(c: &Config) -> Result<()> {
    let mut model = c.open(
        c.asset("IRIS_SILERO", "silero-vad/6.2.1/silero_vad.onnx"),
        false,
    )?;
    let mut state = vec![0f32; 256];
    let mut window = vec![0f32; 64];
    serve(|r, data| {
        if r["reset"] == true || r["op"] == "reset" {
            state.fill(0.);
            window.clear();
            window.resize(64, 0.);
        }
        let mut scores = vec![];
        for v in pcm(data)? {
            window.push(v as f32 / 32768.);
            if window.len() == 576 {
                let y = model.run(ort::inputs![
                    "input" => Tensor::from_array(([1,576],window.clone()))?,
                    "state" => Tensor::from_array(([2,1,128],state.clone()))?,
                    "sr" => Tensor::from_array((Vec::<usize>::new(),vec![16000i64]))?
                ])?;
                scores.push(y["output"].try_extract_tensor::<f32>()?.1[0]);
                state.copy_from_slice(y["stateN"].try_extract_tensor::<f32>()?.1);
                window.copy_within(512.., 0);
                window.truncate(64);
            }
        }
        Ok((json!({"scores":scores}), vec![]))
    })
}
fn filters() -> Vec<Vec<(usize, f32)>> {
    let step = 6.4f64.ln() / 27.;
    let points: Vec<_> = (0..82)
        .map(|i| {
            let mel = (15. + 8f64.ln() / step) * i as f64 / 81.;
            if mel < 15. {
                mel * 200. / 3.
            } else {
                1000. * ((mel - 15.) * step).exp()
            }
        })
        .collect();
    points
        .windows(3)
        .map(|h| {
            (0..201)
                .filter_map(|i| {
                    let f = i as f64 * 40.;
                    let v = ((f - h[0]) / (h[1] - h[0])).min((h[2] - f) / (h[2] - h[1]));
                    (v > 0.).then_some((i, (v * 2. / (h[2] - h[0])) as f32))
                })
                .collect()
        })
        .collect()
}
pub fn turn(c: &Config) -> Result<()> {
    let mut model = c.open(
        c.root.join("smart-turn/3.2/smart-turn-v3.2-cpu.onnx"),
        false,
    )?;
    let fft = FftPlanner::new().plan_fft_forward(400);
    let mut frame = vec![Complex32::default(); 400];
    let mut scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
    let hann: Vec<_> = (0..400)
        .map(|i| (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / 400.).cos()) as f32)
        .collect();
    let filters = filters();
    let mut a = vec![0f32; 128000];
    let mut features = vec![0f32; 800 * 80];
    serve(|_, data| {
        a.fill(0.);
        for (x, v) in a.iter_mut().rev().zip(pcm(data)?.iter().rev()) {
            *x = *v as f32 / 32768.;
        }
        let mean = a.iter().map(|&v| v as f64).sum::<f64>() / 128000.;
        let var = a.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / 128000.;
        if var > 0. {
            for x in &mut a {
                *x = ((*x as f64 - mean) / (var + 1e-7).sqrt()) as f32;
            }
        }
        features.fill(0.);
        let mut peak = -10f32;
        for t in 0usize..800 {
            for i in 0..400 {
                let p = (t * 160 + i).abs_diff(200);
                frame[i] = Complex32::new(a[p.min(255998 - p)] * hann[i], 0.);
            }
            fft.process_with_scratch(&mut frame, &mut scratch);
            for (m, f) in filters.iter().enumerate() {
                let v = f
                    .iter()
                    .map(|&(i, w)| frame[i].norm_sqr() * w)
                    .sum::<f32>()
                    .max(1e-10)
                    .log10();
                features[m * 800 + t] = v;
                peak = peak.max(v);
            }
        }
        for x in &mut features {
            *x = ((*x).max(peak - 8.) + 4.) / 4.;
        }
        let out = model.run(ort::inputs![Tensor::from_array(([1, 80, 800], features.clone()))?])?;
        let p = out[0].try_extract_tensor::<f32>()?.1[0];
        Ok((json!({"probability":p,"complete":p>0.5}), vec![]))
    })
}
