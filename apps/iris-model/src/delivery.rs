//! Same per-utterance gain and boundary treatment as apply_wav_delivery.
// The RMS depends on the entire segment, so this path buffers one segment.
use super::*;
fn gain(i: usize, n: usize) -> f32 {
    (std::f32::consts::FRAC_PI_2 * i as f32 / (n - 1).max(1) as f32)
        .sin()
        .powi(2)
}
fn stats(x: &[f32]) -> (f32, f32) {
    (
        x.iter().map(|x| x.abs()).fold(0., f32::max),
        (x.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / x.len() as f64).sqrt() as f32,
    )
}
fn suppress(x: &mut [f32]) {
    if x.len() < 2 * (529 + 3528) {
        return;
    }
    let (peak, rms) = stats(&x[..529]);
    let (qp, qr) = stats(&x[529..4057]);
    if peak >= 0.01
        && rms >= 0.002
        && qp <= (peak / 32.).clamp(3. / 32768., 0.0032)
        && qr <= (rms / 32.).max(2. / 32768.)
    {
        x[..529].fill(0.);
        for (i, v) in x[529..882].iter_mut().enumerate() {
            *v *= gain(i, 353);
        }
    }
}
pub fn apply(bytes: &[u8], r: &Value) -> Result<Vec<u8>> {
    let mut samples = pcm(bytes)?;
    ensure!(!samples.is_empty());
    let setting = |key: &str, fallback: f64| {
        std::env::var(key)
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(fallback)
    };
    if !matches!(
        std::env::var("VOICE_TTS_POSTPROCESSING_ENABLED").as_deref(),
        Ok("0" | "false")
    ) {
        let mut x = samples
            .iter()
            .map(|&v| v as f32 / 32768.)
            .collect::<Vec<_>>();
        let mean = (x.iter().map(|&v| v as f64).sum::<f64>() / x.len() as f64) as f32;
        for v in &mut x {
            *v -= mean
        }
        let cutoff = setting("VOICE_TTS_HIGHPASS_CUTOFF_HZ", 60.);
        if cutoff > 0. {
            let a = 1. / (1. + std::f64::consts::TAU * cutoff / 44100.);
            let mut prev = x[0] as f64;
            let mut y = prev;
            for v in &mut x[1..] {
                let current = *v as f64;
                y = a * (y + current - prev);
                prev = current;
                *v = y as f32;
            }
        }
        suppress(&mut x);
        x.reverse();
        suppress(&mut x);
        x.reverse();
        let mut sum = 0.;
        let mut count = 0;
        let mut peak = 0f64;
        for &v in &x {
            let abs = v.abs() as f64;
            if abs >= 0.00562341325 {
                peak = peak.max(abs);
                sum += abs * abs;
                count += 1;
            }
        }
        let scale = if count == 0 {
            1.
        } else {
            let target = 10f64.powf(setting("VOICE_TTS_LOUDNESS_TARGET_DBFS", -18.) / 20.);
            let ceiling = 10f64.powf(setting("VOICE_TTS_PEAK_CEILING_DBFS", -1.) / 20.);
            (target / (sum / count as f64).sqrt()).min(ceiling / peak) as f32
        };
        for (p, v) in samples.iter_mut().zip(x) {
            *p = ((v * scale).clamp(-1., 1.) * 32767.) as i16;
        }
    }
    let n = 706.min(samples.len() / 2);
    for i in 0..n {
        let j = samples.len() - 1 - i;
        let g = gain(i, n);
        samples[i] = (samples[i] as f32 * g) as i16;
        samples[j] = (samples[j] as f32 * g) as i16;
    }
    let pause = |name: &str| {
        (44.1 * r[name].as_u64().unwrap_or(0).min(10000) as f64).round_ties_even() as usize * 2
    };
    let mut out = vec![0; pause("pause_before_ms")];
    out.extend(samples.into_iter().flat_map(i16::to_le_bytes));
    out.resize(out.len() + pause("pause_after_ms"), 0);
    Ok(out)
}
#[test]
fn joins() -> Result<()> {
    let mut samples = vec![0u8; 88200];
    samples[..200].fill(120);
    let out = apply(&samples, &json!({"pause_before_ms":100}))?;
    assert_eq!(out.len(), 97020);
    assert!(out[..8822].iter().all(|&x| x == 0));
    assert_eq!(&out[out.len() - 2..], &[0, 0]);
    Ok(())
}
