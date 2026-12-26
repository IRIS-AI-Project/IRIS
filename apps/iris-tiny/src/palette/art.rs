use super::*;
use std::collections::HashMap;

pub(super) const BASE: u32 = 0x252525;
pub(super) const CREAM: u32 = 0xe2e0db;
pub(super) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let channel = |s: u32| {
        let x = ((a >> s) & 255) as f32;
        let y = ((b >> s) & 255) as f32;
        ((x + (y - x) * t).round() as u32) << s
    };
    channel(0) | channel(8) | channel(16)
}
pub(super) fn polar(r: f32, a: f32) -> (f32, f32) {
    let (sin, cos) = a.to_radians().sin_cos();
    (r * sin, -r * cos)
}
pub(super) fn transform(x: f32, y: f32, scale: f32) -> Transform {
    Transform::from_row(scale, 0., 0., scale, x, y)
}
fn arc(p: &mut PathBuilder, r: f32, start: f32, end: f32) {
    let k = 4. / 3. * ((end - start).to_radians() / 4.).tan();
    let (x, y) = polar(r, start);
    let (u, v) = polar(r, end);
    p.cubic_to(x - y * k, y + x * k, u + v * k, v - u * k, u, v);
}
pub(super) fn annulus_sector(inner: f32, outer: f32, angle: f32, half_width: f32) -> Path {
    let (a, b) = (angle - half_width, angle + half_width);
    let (x, y) = polar(inner, a);
    let mut path = PathBuilder::new();
    path.move_to(x, y);
    let (x, y) = polar(outer, a);
    path.line_to(x, y);
    arc(&mut path, outer, a, b);
    let (x, y) = polar(inner, b);
    path.line_to(x, y);
    arc(&mut path, inner, b, a);
    path.close();
    path.finish().unwrap()
}
pub(super) fn wedge(r: f32, outer: f32, a: f32, w: f32) -> Path {
    let (l, h) = (a - w, a + w);
    let mut p = PathBuilder::new();
    let inner_round = 7_f32.min(w * 0.6);
    let outer_round = 6_f32.min(w * 0.6);
    let (x, y) = polar(r, l + inner_round);
    p.move_to(x, y);
    let quad = |p: &mut PathBuilder, (x, y), (u, v)| p.quad_to(x, y, u, v);
    quad(&mut p, polar(r, l), polar(r + 10., l));
    let (x, y) = polar(outer - 15., l);
    p.line_to(x, y);
    quad(&mut p, polar(outer, l), polar(outer, l + outer_round));
    arc(&mut p, outer, l + outer_round, h - outer_round);
    quad(&mut p, polar(outer, h), polar(outer - 15., h));
    let (x, y) = polar(r + 10., h);
    p.line_to(x, y);
    quad(&mut p, polar(r, h), polar(r, h - inner_round));
    arc(&mut p, r, h - inner_round, l + inner_round);
    p.close();
    p.finish().unwrap()
}
// The target is a native BGRA DIB. Swap R/B at the rasterizer boundary.
fn ink(color: u32, opacity: f32) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(
        color as u8,
        (color >> 8) as u8,
        (color >> 16) as u8,
        (255. * opacity).round() as u8,
    );
    paint
}
pub(super) fn fill(c: &mut PixmapMut, path: &Path, tr: Transform, color: u32, opacity: f32) {
    c.fill_path(path, &ink(color, opacity), FillRule::Winding, tr, None);
}
pub(super) fn icon(c: &mut PixmapMut, i: usize, tr: Transform, color: u32, opacity: f32) {
    let mut p = PathBuilder::new();
    match i {
        // Languages
        0 => {
            p.move_to(-10., -6.);
            p.line_to(1., -6.);
            p.move_to(-5., -10.);
            p.line_to(-5., -6.);
            p.move_to(-8., -3.);
            p.quad_to(-6., 2., 0., 4.);
            p.move_to(-1., -6.);
            p.quad_to(-2., 1., -9., 5.);
            p.move_to(1., 10.);
            p.line_to(6., -2.);
            p.line_to(11., 10.);
            p.move_to(3., 6.);
            p.line_to(9., 6.);
        }
        // Sparkles
        1 => {
            p.move_to(-2., -9.);
            p.quad_to(-1., -2., 6., 0.);
            p.quad_to(-1., 2., -2., 9.);
            p.quad_to(-4., 2., -10., 0.);
            p.quad_to(-4., -2., -2., -9.);
            p.close();
            p.move_to(8., -10.);
            p.line_to(8., -4.);
            p.move_to(5., -7.);
            p.line_to(11., -7.);
        }
        // Text lines
        2 => {
            for (y, right) in [(-8., 10.), (-2., 6.), (4., 2.), (10., -2.)] {
                p.move_to(-10., y);
                p.line_to(right, y);
            }
        }
        // Circle help
        3 => {
            p.move_to(10., 0.);
            p.cubic_to(10., 5.52, 5.52, 10., 0., 10.);
            p.cubic_to(-5.52, 10., -10., 5.52, -10., 0.);
            p.cubic_to(-10., -5.52, -5.52, -10., 0., -10.);
            p.cubic_to(5.52, -10., 10., -5.52, 10., 0.);
            p.close();
            p.move_to(-3., -3.);
            p.cubic_to(-3., -7., 4., -7., 4., -3.);
            p.quad_to(4., -1., 1., 1.);
            p.quad_to(0., 2., 0., 3.);
            p.move_to(0., 6.);
            p.line_to(0., 6.1);
        }
        // Message square
        4 => {
            p.move_to(-8., -9.);
            p.line_to(8., -9.);
            p.quad_to(10., -9., 10., -7.);
            p.line_to(10., 4.);
            p.quad_to(10., 6., 8., 6.);
            p.line_to(-3., 6.);
            p.line_to(-9., 11.);
            p.line_to(-9., 6.);
            p.quad_to(-11., 6., -11., 4.);
            p.line_to(-11., -7.);
            p.quad_to(-11., -9., -8., -9.);
            p.close();
            p.move_to(-6., -3.);
            p.line_to(5., -3.);
        }
        // Circle check
        _ => {
            p.move_to(10., 0.);
            p.cubic_to(10., 5.52, 5.52, 10., 0., 10.);
            p.cubic_to(-5.52, 10., -10., 5.52, -10., 0.);
            p.cubic_to(-10., -5.52, -5.52, -10., 0., -10.);
            p.cubic_to(5.52, -10., 10., -5.52, 10., 0.);
            p.close();
            p.move_to(-4.5, 0.);
            p.line_to(-1., 3.5);
            p.line_to(5., -3.5);
        }
    }
    let stroke = Stroke {
        width: 1.8,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    if let Some(path) = p.finish() {
        c.stroke_path(&path, &ink(color, opacity), &stroke, tr, None);
    }
}

#[derive(Default)]
pub(super) struct Labels(HashMap<(String, u8, u8), Mask>);
pub(super) struct Mask {
    width: usize,
    height: usize,
    alpha: Vec<u8>,
}
impl Labels {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
    pub(super) fn draw(
        &mut self,
        c: &mut PixmapMut,
        label: &str,
        font: f32,
        width: u8,
        scale: f32,
        zoom: f32,
        x: f32,
        y: f32,
        color: Option<u32>,
        opacity: f32,
    ) {
        if opacity < 0.05 {
            return;
        }
        let mask = match self.0.entry((label.to_owned(), font as u8, width)) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                // Cache 4x coverage for consistent stroke weight at small sizes.
                let mask = (0..7)
                    .find_map(|i| Mask::new(label, font - i as f32 * 0.5, scale, width.into(), 4))
                    .or_else(|| {
                        let mut shortened = label.to_owned();
                        while shortened.pop().is_some() {
                            if let Some(mask) = Mask::new(
                                &format!("{shortened}…"),
                                font - 2.,
                                scale,
                                width.into(),
                                4,
                            ) {
                                return Some(mask);
                            }
                        }
                        None
                    });
                let Some(mask) = mask else {
                    return;
                };
                e.insert(mask)
            }
        };
        let w = (mask.width as f32 * zoom / scale).round() as usize;
        let h = (mask.height as f32 * zoom / scale).round() as usize;
        let left = (x - w as f32 / 2.).round() as i32;
        let top = (y - h as f32 / 2.).round() as i32;
        let side = c.width() as i32;
        let data = c.data_mut();
        for j in 0..h {
            let py = top + j as i32;
            if !(0..side).contains(&py) {
                continue;
            }
            for i in 0..w {
                let px = left + i as i32;
                if !(0..side).contains(&px) {
                    continue;
                }
                let a = mask.alpha[(j * mask.height / h) * mask.width + i * mask.width / w] as f32
                    * opacity
                    / 255.;
                if a == 0. {
                    continue;
                }
                let offset = ((py * side + px) * 4) as usize;
                let color = color.unwrap_or_else(|| {
                    // The cream fill travels under the label while the petal expands.
                    let surface = &data[offset..offset + 4];
                    if u16::from(surface[1]) * 2 > u16::from(surface[3]) {
                        BASE
                    } else {
                        0xf2f0ed
                    }
                });
                for (ch, d) in data[offset..offset + 4].iter_mut().enumerate() {
                    let src = ((color | 0xff000000) >> (8 * ch)) as u8;
                    *d = (*d as f32 * (1. - a) + src as f32 * a).round() as u8;
                }
            }
        }
    }
}

impl Mask {
    pub(super) fn new(
        label: &str,
        font: f32,
        scale: f32,
        limit: f32,
        samples: usize,
    ) -> Option<Self> {
        if label.is_empty() || label.contains(['\n', '\r', '\t']) || label.chars().count() > 80 {
            return None;
        }
        let height = ((font + 8.) * scale).ceil() as usize;
        let width = ((limit + 12.) * scale).ceil() as usize;
        if label.chars().count() as f32 * font > limit * 4. {
            return None;
        }

        let mut b = Bitmap::new([(width * samples) as i32, (height * samples) as i32]).ok()?;
        b.pixels().fill(0);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: b.size[0],
            bottom: b.size[1],
        };
        panel::text_with_face(
            b.dc,
            &mut rect,
            label,
            (font * scale * samples as f32).round() as i32,
            600,
            0xffffff,
            windows_sys::w!("Segoe UI Semibold"),
        );
        unsafe {
            GdiFlush();
        }
        let pixels = b.pixels();
        let mut alpha = vec![0u8; width * height];
        let mut half = 0;
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0;
                for j in 0..samples {
                    let k = (y * samples + j) * width * samples + x * samples;
                    sum += pixels[k..k + samples].iter().map(|p| p & 255).sum::<u32>();
                }
                alpha[y * width + x] = (sum / (samples * samples) as u32) as u8;
                if sum > 0 {
                    half = half.max(x.abs_diff(width / 2) + 1);
                }
            }
        }
        if half == 0 || half * 2 > (limit * scale) as usize {
            return None;
        }
        let left = width / 2 - half;
        let alpha = alpha
            .chunks_exact(width)
            .flat_map(|row| row[left..left + 2 * half].iter().copied())
            .collect();
        Some(Self {
            width: half * 2,
            height,
            alpha,
        })
    }

    pub(super) fn curved(&self, c: &mut PixmapMut, scale: f32, alpha: f32) {
        let n = c.width() as usize;
        let mid = n as f32 / 2.;
        let radius = 231. * scale;
        let data = c.data_mut();
        let start = (mid - self.width as f32 / 2. - self.height as f32).max(0.) as usize;
        for y in 0..n / 2 {
            let dy = mid - y as f32 - 0.5;
            for x in start..n - start {
                let dx = x as f32 + 0.5 - mid;
                let v = radius - dx.hypot(dy) + self.height as f32 / 2.;
                if !(0. ..self.height as f32).contains(&v) {
                    continue;
                }
                let u = dx.atan2(dy) * radius + self.width as f32 / 2.;
                if !(0. ..self.width as f32).contains(&u) {
                    continue;
                }
                let (u, v) = ((u - 0.5).max(0.), (v - 0.5).max(0.));
                let (i, j) = (u as usize, v as usize);
                let sample = |row: usize| {
                    let row = &self.alpha[row * self.width..];
                    row[i] as f32 * (1. - u.fract())
                        + row[(i + 1).min(self.width - 1)] as f32 * u.fract()
                };
                let a = (sample(j) * (1. - v.fract())
                    + sample((j + 1).min(self.height - 1)) * v.fract())
                    / 255.
                    * alpha;
                let offset = (y * n + x) * 4;
                for (d, src) in data[offset..offset + 4]
                    .iter_mut()
                    .zip([219., 224., 226., 255.])
                {
                    *d = (*d as f32 * (1. - a) + src * a).round() as u8;
                }
            }
        }
    }
}
