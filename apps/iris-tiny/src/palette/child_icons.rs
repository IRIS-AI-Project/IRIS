use crate::quick::*;
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};

fn line(path: &mut PathBuilder, points: &[(f32, f32)]) {
    let [(x, y), rest @ ..] = points else { return };
    path.move_to(*x, *y);
    for (x, y) in rest {
        path.line_to(*x, *y);
    }
}

fn circle(path: &mut PathBuilder, x: f32, y: f32, r: f32) {
    let k = r * 0.5523;
    path.move_to(x + r, y);
    path.cubic_to(x + r, y + k, x + k, y + r, x, y + r);
    path.cubic_to(x - k, y + r, x - r, y + k, x - r, y);
    path.cubic_to(x - r, y - k, x - k, y - r, x, y - r);
    path.cubic_to(x + k, y - r, x + r, y - k, x + r, y);
    path.close();
}

fn bubble(path: &mut PathBuilder) {
    path.move_to(-8., -8.);
    path.line_to(8., -8.);
    path.quad_to(10., -8., 10., -6.);
    path.line_to(10., 4.);
    path.quad_to(10., 6., 8., 6.);
    path.line_to(-3., 6.);
    path.line_to(-9., 10.);
    path.line_to(-9., 6.);
    path.quad_to(-10., 6., -10., 4.);
    path.line_to(-10., -6.);
    path.quad_to(-10., -8., -8., -8.);
    path.close();
}

pub(super) fn child_icon(
    canvas: &mut PixmapMut,
    cmd: u32,
    transform: Transform,
    color: u32,
    opacity: f32,
) {
    let mut path = PathBuilder::new();
    match cmd {
        super::super::panel::OPEN_IRIS => {
            line(
                &mut path,
                &[(-9., -7.), (9., -7.), (9., 7.), (-9., 7.), (-9., -7.)],
            );
            line(&mut path, &[(-9., -3.), (9., -3.)]);
        }
        super::PROGRAMS => {
            line(
                &mut path,
                &[
                    (-9., -5.),
                    (-2., -5.),
                    (0., -8.),
                    (9., -8.),
                    (9., 7.),
                    (-9., 7.),
                    (-9., -5.),
                ],
            );
        }
        REPLY => bubble(&mut path),
        super::VOICE => {
            for (x, height) in [(-9., 2.), (-4.5, 6.), (0., 10.), (4.5, 5.), (9., 2.)] {
                line(&mut path, &[(x, -height), (x, height)]);
            }
        }
        super::SOUND | super::SOUND_OFF => {
            path.move_to(-9., 4.);
            path.line_to(-9., 0.);
            path.cubic_to(-9., -12., 9., -12., 9., 0.);
            path.line_to(9., 4.);
            for sign in [-1., 1.] {
                path.move_to(sign * 9., 2.);
                path.quad_to(sign * 9., 0., sign * 7., 0.);
                path.line_to(sign * 6., 0.);
                path.quad_to(sign * 4.5, 0., sign * 4.5, 1.5);
                path.line_to(sign * 4.5, 7.);
                path.quad_to(sign * 4.5, 8.5, sign * 6., 8.5);
                path.quad_to(sign * 9., 8.5, sign * 9., 6.);
                path.close();
            }
            if cmd == super::SOUND_OFF {
                line(&mut path, &[(-10., -10.), (10., 10.)]);
            }
        }
        super::MUTE | super::MIC_ON => {
            path.move_to(-3.5, -6.);
            path.cubic_to(-3.5, -11., 3.5, -11., 3.5, -6.);
            path.line_to(3.5, 0.);
            path.cubic_to(3.5, 5., -3.5, 5., -3.5, 0.);
            path.close();
            path.move_to(-7., -1.);
            path.cubic_to(-7., 9., 7., 9., 7., -1.);
            line(&mut path, &[(0., 6.5), (0., 10.)]);
            if cmd == super::MUTE {
                line(&mut path, &[(-9., -9.), (9., 9.)]);
            }
        }
        super::GREET | super::BUD => {
            circle(&mut path, 0., 1., 5.);
            line(&mut path, &[(-5., -4.), (0., -9.), (5., -4.)]);
            line(&mut path, &[(-5., 5.), (-8., 0.)]);
            line(&mut path, &[(5., 5.), (8., 0.)]);
        }
        super::super::panel::EDITOR
        | super::super::panel::FILES
        | super::super::CLOCK
        | super::super::CALENDAR
        | super::super::MEMORY
        | super::super::LIE
        | super::super::STAND => {
            line(
                &mut path,
                &[(-8., -8.), (8., -8.), (8., 8.), (-8., 8.), (-8., -8.)],
            );
            line(&mut path, &[(-4., -3.), (4., -3.)]);
            line(&mut path, &[(-4., 2.), (4., 2.)]);
        }
        TO_RU => {
            // Cyrillic Я.
            line(&mut path, &[(7., 9.), (7., -9.), (0., -9.)]);
            path.quad_to(-7., -9., -7., -3.);
            path.quad_to(-7., 2., 0., 2.);
            path.line_to(7., 2.);
            line(&mut path, &[(0., 2.), (-8., 9.)]);
        }
        TO_EN => {
            line(&mut path, &[(-8., 9.), (0., -9.), (8., 9.)]);
            line(&mut path, &[(-5., 3.), (5., 3.)]);
        }
        CASUAL => {
            bubble(&mut path);
            for x in [-5., 0., 5.] {
                circle(&mut path, x, -1., 0.7);
            }
        }
        LANGUAGE => {
            circle(&mut path, 0., 0., 9.);
            line(&mut path, &[(-9., 0.), (9., 0.)]);
            path.move_to(0., -9.);
            path.cubic_to(-6., -5., -6., 5., 0., 9.);
            path.cubic_to(6., 5., 6., -5., 0., -9.);
        }
        SHORTEN => {
            line(&mut path, &[(-10., -5.), (-3., -5.), (0., -2.)]);
            line(&mut path, &[(10., -5.), (3., -5.), (0., -2.)]);
            line(&mut path, &[(-6., 5.), (6., 5.)]);
        }
        SIMPLIFY => {
            for (y, right) in [(-7., 9.), (0., 5.), (7., 1.)] {
                line(&mut path, &[(-9., y), (right, y)]);
            }
        }
        FORMAL => {
            line(
                &mut path,
                &[(-9., -4.), (9., -4.), (9., 8.), (-9., 8.), (-9., -4.)],
            );
            line(&mut path, &[(-4., -4.), (-4., -8.), (4., -8.), (4., -4.)]);
            line(&mut path, &[(-9., 0.), (0., 3.), (9., 0.)]);
        }
        FRIENDLY | REPLY_FRIENDLY => {
            circle(&mut path, 0., 0., 9.);
            circle(&mut path, -3.5, -2., 0.7);
            circle(&mut path, 3.5, -2., 0.7);
            path.move_to(-4., 2.);
            path.quad_to(0., 8., 4., 2.);
        }
        ONE_LINE => {
            line(&mut path, &[(-10., 0.), (10., 0.)]);
        }
        BULLETS => {
            for y in [-7., 0., 7.] {
                circle(&mut path, -8., y, 0.9);
                line(&mut path, &[(-3., y), (9., y)]);
            }
        }
        TASKS => {
            line(&mut path, &[(-9., -1.), (-3., 5.), (9., -8.)]);
            line(&mut path, &[(-8., 9.), (8., 9.)]);
        }
        IMPORTANT => {
            line(
                &mut path,
                &[
                    (0., -9.),
                    (2.8, -3.),
                    (9., -2.),
                    (4., 3.),
                    (5.5, 9.),
                    (0., 6.),
                    (-5.5, 9.),
                    (-4., 3.),
                    (-9., -2.),
                    (-2.8, -3.),
                    (0., -9.),
                ],
            );
        }
        EXAMPLE => {
            line(&mut path, &[(-8., -9.), (-8., 9.), (9., 9.)]);
            line(&mut path, &[(-4., 4.), (1., -1.), (4., 1.), (9., -6.)]);
        }
        DETAIL => {
            line(&mut path, &[(-9., -8.), (9., -8.)]);
            line(&mut path, &[(-9., -2.), (9., -2.)]);
            line(&mut path, &[(-9., 4.), (9., 4.)]);
            line(&mut path, &[(-9., 9.), (3., 9.)]);
        }
        STEPS => {
            line(
                &mut path,
                &[
                    (-10., 8.),
                    (-4., 8.),
                    (-4., 2.),
                    (2., 2.),
                    (2., -4.),
                    (9., -4.),
                    (9., -9.),
                ],
            );
        }
        REVIEW => {
            circle(&mut path, -2., -2., 6.5);
            line(&mut path, &[(3., 3.), (9., 9.)]);
        }
        BRIEF => {
            bubble(&mut path);
            line(&mut path, &[(-5., -1.), (5., -1.)]);
        }
        POLITE => {
            bubble(&mut path);
            line(&mut path, &[(-5., -3.), (5., -3.)]);
            line(&mut path, &[(-5., 1.), (2., 1.)]);
        }
        DECLINE => {
            circle(&mut path, 0., 0., 9.);
            line(&mut path, &[(-6., 6.), (6., -6.)]);
        }
        SPELLING => {
            line(&mut path, &[(-9., 1.), (-5., -8.), (-1., 1.)]);
            line(&mut path, &[(-8., -2.), (-2., -2.)]);
            line(&mut path, &[(0., 5.), (3., 8.), (9., 1.)]);
        }
        GRAMMAR => {
            line(&mut path, &[(-9., -7.), (9., -7.)]);
            line(&mut path, &[(-9., -1.), (5., -1.)]);
            line(&mut path, &[(-9., 5.), (0., 5.)]);
            circle(&mut path, 6., 6., 2.);
        }
        LAYOUT => {
            line(&mut path, &[(-9., -5.), (7., -5.), (3., -9.)]);
            line(&mut path, &[(9., 5.), (-7., 5.), (-3., 9.)]);
        }
        CLEAN => {
            line(&mut path, &[(-9., -4.), (9., -4.)]);
            line(&mut path, &[(-4., -4.), (-4., -8.), (4., -8.), (4., -4.)]);
            line(&mut path, &[(-7., -4.), (-6., 9.), (6., 9.), (7., -4.)]);
            line(&mut path, &[(-2., 0.), (-2., 5.)]);
            line(&mut path, &[(2., 0.), (2., 5.)]);
        }
        _ => return,
    }
    let Some(path) = path.finish() else { return };
    let mut paint = Paint::default();
    paint.set_color_rgba8(
        color as u8,
        (color >> 8) as u8,
        (color >> 16) as u8,
        (opacity.clamp(0., 1.) * 255.).round() as u8,
    );
    let stroke = Stroke {
        width: 1.7,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    canvas.stroke_path(&path, &paint, &stroke, transform, None);
}
