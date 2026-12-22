pub const GRAPHITE: u32 = 0x252525;
pub const TEXT: u32 = 0xdbe0e2;
pub const MUTED: u32 = 0xadafaf;
pub const RADIUS: i32 = 27;
pub const CONTROL_RADIUS: i32 = 18;
pub const PROMPT_RADIUS: i32 = 23;
pub fn button_color(primary: bool, hover: f32, pressed: bool) -> u32 {
    if primary {
        return if pressed {
            0xbfc6ca
        } else if hover > 0.5 {
            0xe9edf0
        } else {
            TEXT
        };
    }
    let base = (GRAPHITE & 255) as f32;
    let shade = if pressed {
        60
    } else {
        (base + (53. - base) * hover.clamp(0., 1.)).round() as u32
    };
    shade * 0x010101
}
pub fn button_text(primary: bool) -> u32 {
    if primary { GRAPHITE } else { TEXT }
}

pub fn primary_footer(buttons: [&str; 3]) -> Option<usize> {
    buttons
        .iter()
        .position(|label| !label.is_empty() && *label != "Закрыть")
}
// Native result panel and tool surfaces in premultiplied BGRA.
pub const SIZE: [i32; 2] = [320, 184];

pub fn footer_bounds(buttons: [&str; 3], index: usize) -> Option<[i32; 4]> {
    if buttons[index].is_empty() {
        return None;
    }
    let count = buttons.iter().filter(|s| !s.is_empty()).count() as i32;
    let width = ((284 - (count - 1) * 6) / count).min(124);
    let mut x = 302 - count * width - (count - 1) * 6;
    for (i, label) in buttons.iter().enumerate() {
        if label.is_empty() {
            continue;
        }
        if i == index {
            return Some([x, 136, width, 34]);
        }
        x += width + 6;
    }
    None
}

#[derive(Clone, Copy)]
struct Radii([f32; 4], bool);

pub fn pulse(_: f32) -> f32 {
    1.
}

/// Matte surfaces shared by the result panel and native tools.
pub fn surface(pixels: &mut [u32], width: usize, height: usize, dpi: u32, _: f32, native: bool) {
    pixels.fill(if native { 0xff000000 | GRAPHITE } else { 0 });
    let scale = dpi as f32 / 96.;
    let bounds = [0., 0., width as f32 / scale, height as f32 / scale];
    rounded_fill(
        pixels,
        width,
        height,
        scale,
        bounds,
        Radii([RADIUS as f32; 4], false),
        [37, 37, 37],
        255,
        1.,
    );
}

pub fn prompt_clouds(
    pixels: &mut [u32],
    [width, height]: [i32; 2],
    scale: f32,
    footer: f32,
    inset: f32,
    expanded: bool,
) {
    pixels.fill(0);
    let w = width as f32 / scale;
    let h = height as f32 / scale;
    for (bounds, radius) in [
        ([0., 0., w, footer - 17.], PROMPT_RADIUS as f32),
        (
            [inset, footer - 4., w - 2. * inset, h - footer + 4.],
            if expanded { 20. } else { 26. },
        ),
    ] {
        let shade = GRAPHITE as u8;
        rounded_fill(
            pixels,
            width as usize,
            height as usize,
            scale,
            bounds,
            Radii([radius; 4], true),
            [shade; 3],
            255,
            1.,
        );
    }
}
pub fn control_with_radius(
    pixels: &mut [u32],
    w: usize,
    h: usize,
    tint: u32,
    focus: bool,
    radius: f32,
) {
    pixels.fill(0xff000000 | GRAPHITE);
    let bounds = [0., 0., w as f32, h as f32];
    let radius = Radii([radius; 4], false);
    let [r, g, b, _] = tint.to_le_bytes();
    rounded_fill(pixels, w, h, 1., bounds, radius, [r, g, b], 255, 1.);
    if focus {
        rounded_stroke(
            pixels,
            w,
            h,
            1.,
            bounds,
            radius,
            if g > 128 {
                [92, 83, 75]
            } else {
                [226, 224, 219]
            },
            1.,
            1.,
            1.5,
        );
    }
}
pub fn footer(
    buf: &mut [u32],
    w: usize,
    h: usize,
    dpi: u32,
    buttons: [&str; 3],
    hover: Option<usize>,
    pressed: Option<usize>,
) {
    let primary = primary_footer(buttons);
    for i in 0..3 {
        let Some(bounds) = footer_bounds(buttons, i) else {
            continue;
        };
        let tint = button_color(
            primary == Some(i),
            f32::from(hover == Some(i)),
            pressed == Some(i),
        );
        let [r, g, b, _] = tint.to_le_bytes();
        rounded_fill(
            buf,
            w,
            h,
            dpi as f32 / 96.,
            bounds.map(|v| v as f32),
            Radii([CONTROL_RADIUS as f32; 4], false),
            [r, g, b],
            255,
            1.,
        );
    }
}

fn scaled_radii(round: Radii, scale: f32) -> Radii {
    Radii(round.0.map(|radius| radius * scale), round.1)
}

fn pixel_bounds(
    rect: [f32; 4],
    width: usize,
    height: usize,
    scale: f32,
    pad: f32,
) -> (usize, usize, usize, usize) {
    let [x, y, w, h] = rect.map(|value| value * scale);
    (
        (x - pad).floor().max(0.0) as usize,
        (y - pad).floor().max(0.0) as usize,
        (x + w + pad).ceil().min(width as f32) as usize,
        (y + h + pad).ceil().min(height as f32) as usize,
    )
}

fn scaled_rect(rect: [f32; 4], scale: f32) -> [f32; 4] {
    rect.map(|value| value * scale)
}

#[allow(clippy::too_many_arguments)]
fn rounded_fill(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    scale: f32,
    bounds: [f32; 4],
    round: Radii,
    color: [u8; 3],
    alpha: u8,
    opacity: f32,
) {
    let rect = scaled_rect(bounds, scale);
    let radii = scaled_radii(round, scale);
    let (x0, y0, x1, y1) = pixel_bounds(bounds, width, height, scale, 1.0);
    for py in y0..y1 {
        for px in x0..x1 {
            let coverage = squircle_coverage(px as f32 + 0.5, py as f32 + 0.5, rect, radii);
            if coverage > 0.0 {
                over(
                    pixels,
                    width,
                    px,
                    py,
                    color,
                    alpha as f32 / 255.0 * opacity * coverage,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rounded_stroke(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    scale: f32,
    bounds: [f32; 4],
    round: Radii,
    color: [u8; 3],
    alpha: f32,
    opacity: f32,
    thickness: f32,
) {
    let rect = scaled_rect(bounds, scale);
    let radii = scaled_radii(round, scale);
    let half = thickness * scale * 0.5;
    let outside = [
        rect[0] - half,
        rect[1] - half,
        rect[2] + half * 2.0,
        rect[3] + half * 2.0,
    ];
    let inside = [
        rect[0] + half,
        rect[1] + half,
        rect[2] - half * 2.0,
        rect[3] - half * 2.0,
    ];
    let outer_r = Radii(radii.0.map(|r| r + half), radii.1);
    let inner_r = Radii(radii.0.map(|r| (r - half).max(0.0)), radii.1);
    let (x0, y0, x1, y1) = pixel_bounds(bounds, width, height, scale, half + 1.0);
    for py in y0..y1 {
        for px in x0..x1 {
            let sx = px as f32 + 0.5;
            let sy = py as f32 + 0.5;
            let coverage = squircle_coverage(sx, sy, outside, outer_r)
                * (1.0 - squircle_coverage(sx, sy, inside, inner_r));
            if coverage > 0.0 {
                over(pixels, width, px, py, color, alpha * opacity * coverage);
            }
        }
    }
}

fn squircle_coverage(x: f32, y: f32, rect: [f32; 4], radii: Radii) -> f32 {
    let [left, top, width, height] = rect;
    let right = left + width;
    let bottom = top + height;
    let edge = (x - left).min(right - x).min(y - top).min(bottom - y);
    if edge < -0.5 {
        return 0.0;
    }
    let corners = [
        (
            left + radii.0[0],
            top + radii.0[0],
            radii.0[0],
            x < left + radii.0[0] && y < top + radii.0[0],
        ),
        (
            right - radii.0[1],
            top + radii.0[1],
            radii.0[1],
            x > right - radii.0[1] && y < top + radii.0[1],
        ),
        (
            right - radii.0[2],
            bottom - radii.0[2],
            radii.0[2],
            x > right - radii.0[2] && y > bottom - radii.0[2],
        ),
        (
            left + radii.0[3],
            bottom - radii.0[3],
            radii.0[3],
            x < left + radii.0[3] && y > bottom - radii.0[3],
        ),
    ];
    for (cx, cy, radius, corner) in corners {
        if corner && radius > 0.0 {
            let dx = (x - cx).abs() / radius;
            let dy = (y - cy).abs() / radius;
            let implicit = if radii.1 || radius * 2.0 >= (bottom - top).min(right - left) - 1.0 {
                1.0 - dx.hypot(dy)
            } else {
                1.0 - (dx.powi(4) + dy.powi(4)).sqrt().sqrt()
            };
            return (implicit.min(edge / radius) * radius + 0.5).clamp(0.0, 1.0);
        }
    }
    (edge + 0.5).clamp(0.0, 1.0)
}

fn over(pixels: &mut [u32], width: usize, x: usize, y: usize, color: [u8; 3], alpha: f32) {
    if width == 0 || alpha <= 0.0 || y >= pixels.len() / width || x >= width {
        return;
    }
    let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u32;
    if a == 0 {
        return;
    }
    let src_b = (u32::from(color[2]) * a + 127) / 255;
    let src_g = (u32::from(color[1]) * a + 127) / 255;
    let src_r = (u32::from(color[0]) * a + 127) / 255;
    let index = y * width + x;
    let dst = pixels[index];
    let inv = 255 - a;
    let b = src_b + ((dst & 255) * inv + 127) / 255;
    let g = src_g + (((dst >> 8) & 255) * inv + 127) / 255;
    let r = src_r + (((dst >> 16) & 255) * inv + 127) / 255;
    let out_a = a + (((dst >> 24) & 255) * inv + 127) / 255;
    pixels[index] = b.min(255) | (g.min(255) << 8) | (r.min(255) << 16) | (out_a.min(255) << 24);
}
