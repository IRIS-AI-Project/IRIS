//! Two independently clickable controls in one fan position.
use super::*;

// Continue the parent petal's ±27° rays with a 2° central gap.
const OUTER: f32 = FAN_INNER + 104.;
const RADIUS: f32 = (FAN_INNER + OUTER) * 0.5;
const HALF_ANGLE: f32 = 13.;
const OFFSET: f32 = 14.;

fn slices(angle: f32) -> [(u32, f32); 2] {
    let (sin, cos) = angle.to_radians().sin_cos();
    let offset = if cos < -0.001 || (cos.abs() <= 0.001 && sin < 0.) {
        -OFFSET
    } else {
        OFFSET
    };
    [(MUTE, angle - offset), (SOUND, angle + offset)]
}

pub(super) fn hit(angle: f32, dx: f32, dy: f32) -> Option<u32> {
    if !(FAN_INNER..=OUTER).contains(&dx.hypot(dy)) {
        return None;
    }
    let pointer = dx.atan2(-dy).to_degrees();
    slices(angle).into_iter().find_map(|(cmd, a)| {
        let delta = (pointer - a + 180.).rem_euclid(360.) - 180.;
        (delta.abs() <= HALF_ANGLE).then_some(cmd)
    })
}

pub(super) fn draw(
    canvas: &mut PixmapMut,
    center: f32,
    scale: f32,
    angle: f32,
    voice: VoiceState,
    hot: Option<Hit>,
    opacity: f32,
) {
    let tr = transform(center, center, scale);
    for (cmd, a) in slices(angle) {
        let (x, y) = polar(RADIUS, a);
        let (off, icon) = if cmd == MUTE {
            (voice.mic_off, if voice.mic_off { MUTE } else { MIC_ON })
        } else {
            (
                voice.sound_off,
                if voice.sound_off { SOUND_OFF } else { SOUND },
            )
        };
        let hover = hot == Some(Hit::Media(cmd));
        // Native colours are in DIB channel order. Muted also has a slash.
        let (bg, fg) = match (off, hover) {
            (false, false) => (BASE, 0xf2f0ed),
            (false, true) => (CREAM, BASE),
            (true, false) => (0x4e3034, 0xffaaa0),
            (true, true) => (0xffadb4, 0x2d1820),
        };
        let x = center + x * scale;
        let y = center + y * scale;
        fill(
            canvas,
            &wedge(FAN_INNER, OUTER, a, HALF_ANGLE),
            tr,
            bg,
            opacity,
        );
        child_icon(canvas, icon, transform(x, y, scale * 1.38), fg, opacity);
    }
}

#[test]
fn hit_targets_follow_the_fan_without_swallowing_the_gap() {
    for page in 0..6 {
        for count in 1..=4 {
            let angle = page as f32 * 60. + (count - 1) as f32 * 15.;
            let (x, y) = polar(RADIUS, angle);
            assert_eq!(hit(angle, x, y), None);
            for (cmd, a) in slices(angle) {
                let (x, y) = polar(RADIUS, a);
                for r in [FAN_INNER - 1., OUTER + 1.] {
                    let (u, v) = polar(r, a);
                    assert_eq!(hit(angle, u, v), None);
                }
                for scale in [1., 1.25, 1.5, 2.] {
                    assert_eq!(
                        hit(
                            angle,
                            (x * scale).round() / scale,
                            (y * scale).round() / scale
                        ),
                        Some(cmd)
                    );
                }
            }
        }
    }
    assert_eq!(hit(180., -30., 234.), Some(MUTE));
    assert_eq!(hit(180., 30., 234.), Some(SOUND));
    for (sign, cmd) in [(1., MUTE), (-1., SOUND)] {
        for r in [205., 245., 285.] {
            for (degrees, expected) in [(0.5, None), (2., Some(cmd)), (26., Some(cmd)), (28., None)]
            {
                let (x, y) = polar(r, 180. + sign * degrees);
                assert_eq!(hit(180., x, y), expected);
            }
        }
    }
}
