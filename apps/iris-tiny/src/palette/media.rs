//! Two independently clickable controls in one fan position.
use super::*;

const RADIUS: f32 = 234.;
const HALF: f32 = 26.;
const OFFSET: f32 = 30.;
const ROUND: f32 = 14.;

fn centers(angle: f32) -> [(u32, f32, f32); 2] {
    let (x, y) = polar(RADIUS, angle);
    let (sin, cos) = angle.to_radians().sin_cos();
    let sign = if cos < -0.001 || (cos.abs() <= 0.001 && sin < 0.) {
        -1.
    } else {
        1.
    };
    [(MUTE, -OFFSET), (SOUND, OFFSET)].map(|(cmd, d)| (cmd, x + d * cos * sign, y + d * sin * sign))
}

pub(super) fn hit(angle: f32, dx: f32, dy: f32) -> Option<u32> {
    let (sin, cos) = angle.to_radians().sin_cos();
    for (cmd, x, y) in centers(angle) {
        let (u, v) = (dx - x, dy - y);
        let horizontal = (u * cos + v * sin).abs();
        let vertical = (v * cos - u * sin).abs();
        let corner = HALF - ROUND;
        if (horizontal - corner)
            .max(0.)
            .hypot((vertical - corner).max(0.))
            <= ROUND
        {
            return Some(cmd);
        }
    }
    None
}

fn tile() -> Path {
    let mut p = PathBuilder::new();
    let h = HALF;
    let r = h - ROUND;
    p.move_to(-r, -h);
    p.line_to(r, -h);
    p.quad_to(h, -h, h, -r);
    p.line_to(h, r);
    p.quad_to(h, h, r, h);
    p.line_to(-r, h);
    p.quad_to(-h, h, -h, r);
    p.line_to(-h, -r);
    p.quad_to(-h, -h, -r, -h);
    p.close();
    p.finish().unwrap()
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
    let (sin, cos) = angle.to_radians().sin_cos();
    let shape = tile();
    for (cmd, x, y) in centers(angle) {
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
        let tr = Transform::from_row(cos * scale, sin * scale, -sin * scale, cos * scale, x, y);
        fill(canvas, &shape, tr, bg, opacity);
        child_icon(canvas, icon, transform(x, y, scale * 1.16), fg, opacity);
    }
}

#[test]
fn hit_targets_follow_the_fan_without_swallowing_the_gap() {
    for page in 0..6 {
        for count in 1..=4 {
            let angle = page as f32 * 60. + fan(0, count).0;
            let (x, y) = polar(RADIUS, angle);
            assert_eq!(hit(angle, x, y), None);
            for (cmd, x, y) in centers(angle) {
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
    assert_eq!(hit(180., 30., 278.), None);
}
