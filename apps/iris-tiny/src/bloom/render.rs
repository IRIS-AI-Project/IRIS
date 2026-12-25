use super::{V, life::Life};
use std::f32::consts::{PI, TAU};

#[derive(Default, Copy, Clone)]
struct Vertex {
    p: V,
    color: V,
}
const U: usize = 48;
const L: usize = 32;
const COUNT: usize = U * (L + 1);

// Cubic midribs run from the free tip into the calyx. Each rib carries
// an asymmetric, cupped cross section. All dimensions are in body radii.
struct Petal {
    rib: [V; 4],
    width: f32,
    thickness: f32,
    taper: f32,
    cup: f32,
    twist: f32,
    unfurl: V,
}
const PETALS: [Petal; 6] = [
    Petal {
        rib: [
            V(-0.43, -0.72, -0.21),
            V(-0.534, -0.148, -0.54),
            V(-0.538, 0.19, -0.51),
            V(-0.14, 0.61, -0.14),
        ],
        width: 0.45,
        thickness: 0.346,
        taper: -0.18,
        cup: 0.17,
        twist: 0.095,
        unfurl: V(-0.29, 0.11, -0.14),
    },
    Petal {
        rib: [
            V(0.071, -0.889, -0.224),
            V(0.207, -0.337, -0.615),
            V(0.125, -0.008, -0.73),
            V(0.01, 0.48, -0.31),
        ],
        width: 0.484,
        thickness: 0.357,
        taper: -0.114,
        cup: 0.19,
        twist: -0.08,
        unfurl: V(0.08, 0.13, -0.30),
    },
    Petal {
        rib: [
            V(0.598, -0.451, -0.142),
            V(0.687, -0.025, -0.33),
            V(0.542, 0.285, -0.52),
            V(0.098, 0.652, -0.22),
        ],
        width: 0.443,
        thickness: 0.368,
        taper: -0.113,
        cup: 0.159,
        twist: -0.105,
        unfurl: V(0.29, 0.14, -0.145),
    },
    Petal {
        rib: [
            V(-0.838, -0.055, 0.13),
            V(-0.804, 0.193, 0.363),
            V(-0.501, 0.517, 0.441),
            V(-0.246, 0.765, 0.063),
        ],
        width: 0.368,
        thickness: 0.346,
        taper: 0.115,
        cup: -0.139,
        twist: 0.175,
        unfurl: V(-0.185, 0.306, -0.08),
    },
    Petal {
        rib: [
            V(0.651, -0.017, 0.107),
            V(0.697, 0.268, 0.354),
            V(0.418, 0.59, 0.389),
            V(0.252, 0.89, 0.115),
        ],
        width: 0.386,
        thickness: 0.351,
        taper: 0.15,
        cup: -0.115,
        twist: -0.171,
        unfurl: V(0.244, 0.27, -0.098),
    },
    Petal {
        rib: [
            V(-0.079, 0.382, 0.718),
            V(-0.089, 0.551, 0.823),
            V(-0.115, 0.758, 0.716),
            V(-0.124, 0.93, 0.407),
        ],
        width: 0.554,
        thickness: 0.299,
        taper: -0.018,
        cup: -0.148,
        twist: 0.018,
        unfurl: V(-0.058, 0.246, 0.074),
    },
];
const INV_REACH_SQ: [f32; 7] = [
    1.0 / ((0.49 + 0.23) * (0.49 + 0.23)),
    1.0 / ((0.51 + 0.23) * (0.51 + 0.23)),
    1.0 / ((0.47 + 0.23) * (0.47 + 0.23)),
    1.0 / ((0.357 + 0.23) * (0.357 + 0.23)),
    1.0 / ((0.36 + 0.23) * (0.36 + 0.23)),
    1.0 / ((0.33 + 0.23) * (0.33 + 0.23)),
    1.0 / ((0.586 + 0.23) * (0.586 + 0.23)),
];

#[derive(Default, Copy, Clone)]
struct PetalRow {
    spine: V,
    flex: f32,
    u: f32,
    width_scale: f32,
    twist_scale: f32,
}

impl Petal {
    #[inline(always)]
    fn point_cached(&self, q: V, row: &PetalRow, opening: f32, bend: f32, wrap: &WrapRow) -> V {
        let sweep = q.0 * self.width * row.width_scale;
        let arc = self.cup * q.0 * q.0 + self.twist * q.0 * row.twist_scale;
        let flex = row.flex;
        let u = row.u;
        row.spine
            + wrap.spine
            + V(
                sweep,
                self.cup * q.0 * q.0 * (0.29 + 0.33 * q.1)
                    + wrap.rim * q.0 * (1. - 0.38 * q.0 * q.0),
                arc + self.thickness * q.2 * wrap.depth,
            )
            .yaw(wrap.turn)
            + self.unfurl * (flex * opening)
            + V(
                bend * flex,
                bend * q.0 * u * 0.52,
                opening * q.0 * q.0 * u * 0.11 + bend * 0.4 * flex,
            )
    }
}
const FACE: V = V(-0.071, 0.038, 0.155);
pub(super) const EYE_ORIGIN: V = V(FACE.0, FACE.1 + 0.043, 0.);
const RADII: V = V(0.65, 0.654, 0.638);
// Offsets for the tip and the two Bézier handles; the calyx stays fixed.
const FOLD_RIBS: [[V; 3]; 6] = [
    [V(0.03, 0.07, 0.03), V(0.01, 0., 0.04), V(0., 0., 0.)],
    [V(-0.015, 0.085, 0.12), V(0., 0., 0.07), V(0., 0., 0.)],
    [V(-0.06, -0.04, 0.08), V(-0.02, 0., 0.04), V(0., 0., 0.)],
    [
        V(0.31, -0.30, 0.24),
        V(0.18, -0.26, 0.24),
        V(0.015, -0.08, 0.07),
    ],
    [
        V(-0.26, -0.28, 0.23),
        V(-0.17, -0.245, 0.25),
        V(-0.018, -0.095, 0.09),
    ],
    [
        V(0.02, -0.115, -0.012),
        V(0.01, -0.065, 0.01),
        V(0., 0., 0.),
    ],
];

struct WrapRow {
    spine: V,
    turn: (f32, f32),
    depth: f32,
    rim: f32,
}

fn wrap_rows(part: usize, amount: f32, sphere: &[V]) -> [WrapRow; L + 1] {
    let [tip, middle, base] = FOLD_RIBS[part];
    let turn = [0., 0., 0., -0.48, 0.44, 0.][part];
    let thin = [0., 0., 0., 0.18, 0.18, 0.08][part];
    let rim = [0., 0., 0., 0.10, -0.12, 0.][part];
    std::array::from_fn(|row| {
        let t = (1. + sphere[row * U].1) * 0.5;
        let u = 1. - t;
        let wrap = amount * u * (1. + t);
        WrapRow {
            spine: (tip * (u * u * u) + middle * (3. * t * u * u) + base * (3. * t * t * u))
                * amount,
            turn: if turn == 0. || wrap == 0. {
                (0., 1.)
            } else {
                (turn * wrap).sin_cos()
            },
            depth: 1. - thin * wrap,
            rim: rim * wrap,
        }
    })
}

struct Core {
    center: V,
    width: f32,
    height: f32,
    heart: f32,
    roll: (f32, f32),
}

impl Core {
    fn new(life: &Life, sleep_depth: f32) -> Self {
        let height = 1. - life.core_squash;
        Self {
            center: FACE + life.core_offset + V(0., 0., -sleep_depth),
            width: height.sqrt().recip(),
            height,
            heart: life.heart,
            roll: life.core_roll.sin_cos(),
        }
    }

    fn skin(&self, mut p: V) -> V {
        if self.heart > 0.001 {
            // The vertical shear forms the cleft and softens the point.
            // The taper gives back in depth what it takes from the width.
            let cleft = (1. - (p.0 / 0.40).powi(2)).max(0.).powi(3);
            p.1 += self.heart * (0.188 * cleft - 0.027);
            let taper = 1. - self.heart * p.1 * 0.20;
            p.0 *= taper;
            p.2 /= taper;
        }
        self.center + V(p.0 * self.width, p.1 * self.height, p.2 * self.width).rotate(self.roll)
    }
}

pub struct Renderer {
    sphere: Vec<V>,
    petal_rows: [[PetalRow; L + 1]; 6],
    eye_caps: [f32; L + 1],
    mesh: Vec<Vertex>,
    depth: Vec<f32>,
    samples: Vec<u32>,
    prev_size: usize,
    prev_ss: usize,
    prev_bounds: [usize; 4],
}
impl Renderer {
    pub fn new() -> Self {
        let mut sphere = Vec::with_capacity(COUNT);
        for j in 0..=L {
            let (y, r) = ((j as f32 / L as f32 - 0.5) * PI).sin_cos();
            for k in 0..U {
                let (x, z) = (TAU * k as f32 / U as f32).sin_cos();
                sphere.push(V(x * r, y, z * r));
            }
        }
        let petal_rows = std::array::from_fn(|part| {
            let p = &PETALS[part];
            let [a, b, c, d] = p.rib;
            std::array::from_fn(|j| {
                let q1 = sphere[j * U].1;
                let t = (1. + q1) * 0.5;
                let u = 1. - t;
                PetalRow {
                    spine: a * (u * u * u)
                        + b * (3. * t * u * u)
                        + c * (3. * t * t * u)
                        + d * (t * t * t),
                    flex: u * u * (1. + 0.65 * t),
                    u,
                    width_scale: 1. + p.taper * q1,
                    twist_scale: 1. - 0.5 * q1,
                }
            })
        });
        let eye_caps = std::array::from_fn(|j| (sphere[j * U].1 * 5.).tanh());
        Self {
            sphere,
            petal_rows,
            eye_caps,
            mesh: vec![Vertex::default(); COUNT * 9],
            depth: vec![],
            samples: vec![],
            prev_size: 0,
            prev_ss: 0,
            prev_bounds: [0, 0, 0, 0],
        }
    }
    // Orthographic camera looking along -Z. Recompute normals after skinning,
    // including on folded petals and curved eyelids.
    pub fn draw(
        &mut self,
        life: &Life,
        size: usize,
        radius: f32,
        pixels: &mut [u32],
        ground: bool,
        clearance: f32,
    ) {
        let ss = if size <= 128 {
            4
        } else if size <= 280 {
            3
        } else {
            2
        };
        let w = size * ss;
        let resized = self.prev_size != size || self.prev_ss != ss || self.depth.len() != w * w;
        if resized {
            self.depth.resize(w * w, f32::NEG_INFINITY);
            self.depth.fill(f32::NEG_INFINITY);
            self.samples.resize(w * w, 0);
            self.samples.fill(0);
            pixels[..size * size].fill(0);
            self.prev_size = size;
            self.prev_ss = ss;
            self.prev_bounds = [0, 0, 0, 0];
        } else {
            // Clear only the previous dirty region in output + supersampled buffers.
            let [px0, py0, px1, py1] = self.prev_bounds;
            if px0 < px1 && py0 < py1 {
                let sy0 = py0 * ss;
                let sy1 = py1 * ss;
                let sx0 = px0 * ss;
                let sx1 = px1 * ss;
                for sy in sy0..sy1 {
                    let row = sy * w;
                    self.depth[row + sx0..row + sx1].fill(f32::NEG_INFINITY);
                    self.samples[row + sx0..row + sx1].fill(0);
                }
                for y in py0..py1 {
                    let row = y * size;
                    pixels[row + px0..row + px1].fill(0);
                }
            }
        }
        let turn = life.turn.sin_cos();
        let tilt = life.angle.sin_cos();
        let pitch = life.pitch.sin_cos();
        // C, D and E share the same mesh. Interpolate offsets once per draw.
        let cover = life.sleep_cover;
        let d = cover.min(1.);
        let e = (cover - 1.).max(0.);
        let blend = |c: f32, middle: f32, deep: f32| {
            life.cradle * (c + (middle - c) * d + (deep - middle) * e)
        };
        let core = Core::new(life, blend(0.097, 0.119, 0.142));
        let side_in = blend(0.078, 0.088, 0.101);
        let side_up = blend(0.194, 0.231, 0.267);
        let front_up = blend(0.133, 0.171, 0.206);
        let front_width = blend(0., 0.055, 0.078);
        let front_depth = blend(0., 0.065, 0.081);
        let front_shoulder = blend(0., 0.014, 0.020);
        let eye_clearance = blend(0., 0., 0.050);
        let seam = blend(0.038, 0.048, 0.058);
        let eye_angles = life.eyes.map(|eye| eye.angle.sin_cos());
        let project = |p: V| {
            let p = p.yaw(turn);
            let p = V(
                p.0,
                p.1 * pitch.1 + p.2 * pitch.0,
                p.2 * pitch.1 - p.1 * pitch.0,
            )
            .rotate(tilt);
            life.deform(p)
        };
        let mut bottom = f32::NEG_INFINITY;
        let mut contact_x = 0.;
        let wraps =
            std::array::from_fn::<_, 6, _>(|part| wrap_rows(part, life.fold[part], &self.sphere));
        for (part, mesh) in self.mesh.chunks_exact_mut(COUNT).enumerate() {
            for (index, (v, &q)) in mesh.iter_mut().zip(&self.sphere).enumerate() {
                let p = if part < 6 {
                    let row = &self.petal_rows[part][index / U];
                    let mut petal = PETALS[part].point_cached(
                        q,
                        row,
                        (life.opening[part] - 0.18).clamp(-0.59, 0.94),
                        life.bend[part],
                        &wraps[part][index / U],
                    );
                    // Draw the free ends around the face as the bud closes.
                    // The roots stay attached to the calyx.
                    let curl = life.bud_amount * ((1. - q.1) * 0.5).powi(2);
                    match part {
                        3 => {
                            petal.0 += 0.22 * curl;
                            petal.1 -= 0.07 * curl;
                            petal.2 += 0.06 * curl;
                        }
                        4 => {
                            petal.0 -= 0.22 * curl;
                            petal.1 -= 0.07 * curl;
                            petal.2 += 0.06 * curl;
                        }
                        5 => {
                            petal.1 -= 0.21 * curl;
                            petal.2 += 0.09 * curl;
                        }
                        _ => {
                            petal.0 += (core.center.0 - petal.0) * 0.12 * curl;
                            petal.1 += 0.10 * curl;
                        }
                    }
                    if part == 5 {
                        // Wrap in depth without pulling the lip into a point.
                        let shoulder = q.0 * q.0;
                        petal.1 += shoulder * (0.039 + 0.052 * q.1);
                        petal.0 += q.0 * 0.031 * q.1 * q.1;
                        petal.2 += 0.038 * shoulder;
                        // The lip yields locally where the head rests against it.
                        let across = (petal.0 - core.center.0) / 0.38;
                        let pressure = life.cradle
                            * (1. - across * across).max(0.).powi(2)
                            * ((1. - q.1) * 0.5).powi(2);
                        petal.1 += 0.075 * pressure
                            - front_up * (0.65 + 0.35 * (1. - q.1) * 0.5)
                            - front_shoulder * shoulder;
                        petal.2 -= 0.045 * pressure + front_depth * (0.7 + 0.3 * shoulder);
                        petal.0 += front_width * q.0;
                        // Keep more volume near the rounded ends as the petal curls.
                        petal.1 += front_width * 0.65 * shoulder * q.1;
                        petal.2 += front_width * 0.55 * shoulder * q.2;
                        // Extend only the lower lip directly under the head.
                        // The front crest and ends retain their original shapes.
                        let across = (petal.0 - core.center.0) / 0.53;
                        let lower = ((1. + q.1) * 0.5).powi(2);
                        let overlap = seam * lower * (1. - across * across).max(0.).powi(2);
                        petal.1 += overlap;
                        petal.2 += 0.20 * overlap;
                    } else if part == 3 || part == 4 {
                        petal.2 += 0.034 * q.2 * (1. - q.1 * q.1);
                        petal.1 -= 0.018 * q.0 * q.0;
                        let free_end = (1. - q.1) * 0.5;
                        let flex = free_end * (1. + 0.4 * (1. - free_end));
                        let load = life.cradle * flex;
                        if part == 3 {
                            // Shorten the tip more than the broad middle of the blade.
                            petal.0 += 0.16 * load * free_end;
                            petal.1 += 0.10 * load;
                        }
                        let cheek = if part == 3 { -1. } else { 1. };
                        petal.0 -= cheek * (0.065 * load + side_in * flex);
                        petal.1 += (-cheek * q.0).max(0.) * eye_clearance * flex
                            - 0.048 * load
                            - side_up * flex;
                        if part == 4 {
                            // Tuck the lower half behind the front petal during sleep.
                            let lower = (1. - free_end).powi(2) * life.cradle;
                            petal.0 -= 0.075 * lower;
                            petal.1 -= 0.17 * lower;
                        }
                        let weight = load * (cheek * life.sleep_side()).max(0.);
                        petal.1 += 0.085 * weight;
                        petal.2 -= 0.08 * weight;
                    } else {
                        let t = (1. + q.1) * 0.5;
                        let relax = life.cradle * (1. - t * t);
                        let fall = if part == 1 { 0.27 } else { 0.15 };
                        petal.0 += 0.15 * relax * (core.center.0 - petal.0);
                        petal.1 += fall * relax;
                        petal.2 -= fall * 0.55 * relax;
                    }
                    petal
                } else if part == 6 {
                    core.skin(V(
                        q.0 * RADII.0 * (1. - 0.033 * q.1),
                        q.1 * RADII.1,
                        q.2 * RADII.2,
                    ))
                } else {
                    let eye = life.eyes[part - 7];
                    let sign = if part == 7 { -1. } else { 1. };
                    let profile = V(
                        q.0 * eye.width,
                        q.1 * (0.02 + 0.035 * eye.aperture)
                            + self.eye_caps[index / U] * 0.052 * eye.aperture
                            + (0.5 - q.0 * q.0) * eye.curve,
                        0.,
                    )
                    .rotate(eye_angles[part - 7]);
                    let x = sign * 0.152 + eye.offset.0 + profile.0;
                    let y = 0.043 + eye.offset.1 + profile.1;
                    // Embed the eyelids in the same skin that carries the core.
                    let z = RADII.2
                        * (1.
                            - (x / (RADII.0 * (1. - 0.033 * y / RADII.1))).powi(2)
                            - (y / RADII.1).powi(2))
                        .max(0.)
                        .sqrt();
                    core.skin(V(x, y, z + 0.007 + 0.036 * q.2))
                };
                v.p = project(p);
                if v.p.1 > bottom {
                    bottom = v.p.1;
                    contact_x = v.p.0;
                }
            }
        }
        // Measure the actual rolled, deformed silhouette. Compress only its
        // contact patch, before generating normals, so the rim stays rounded.
        let plane = if ground { 1. } else { clearance };
        let load = if ground {
            0.043 + 0.16 * (1. - life.height).max(0.)
        } else {
            (bottom - plane).max(0.)
        };
        let mut anchor = (1. - bottom) * life.launch_bias;
        if load > 0. {
            let press = load.min(0.128);
            let band = 0.155 + 1.62 * press;
            anchor = plane - bottom + press;
            for v in &mut self.mesh {
                let t = 1. - (bottom - v.p.1) / band;
                if t > 0. {
                    let squeeze = press * t * t;
                    v.p.1 -= squeeze;
                    v.p.0 += (v.p.0 - contact_x) * 0.56 * squeeze;
                    v.p.2 *= 1. + 0.32 * squeeze;
                }
            }
        }
        let scale = radius * ss as f32;
        // The middle and shoulders of adjacent lobes provide soft, moving
        // occluders. Use world coordinates before the projection to pixels.
        let mut lobes = [[V::default(); 3]; 7];
        for (i, lobe) in lobes.iter_mut().enumerate() {
            for (j, p) in lobe.iter_mut().enumerate() {
                let k = i * COUNT + L * (j + 1) / 4 * U;
                *p = (self.mesh[k].p + self.mesh[k + U / 2].p) * 0.5;
            }
        }
        let mut min_x = w as f32;
        let mut min_y = w as f32;
        let mut max_x = 0.0f32;
        let mut max_y = 0.0f32;
        for part in [7, 8, 5, 4, 3, 6, 0, 1, 2] {
            let mesh = &mut self.mesh[part * COUNT..(part + 1) * COUNT];

            let tint = if part < 6 { life.tint } else { V::default() };
            let matte_dark = if part < 7 {
                MATTE[part].0 + tint
            } else {
                V::default()
            };
            for j in 0..=L {
                for k in 0..U {
                    let idx = j * U + k;
                    let m = j.clamp(1, L - 1) * U;
                    let dx = mesh[m + (k + 1) % U].p - mesh[m + (k + U - 1) % U].p;
                    let dy = mesh[m + k + U].p - mesh[m + k - U].p;
                    let normal = dx.cross(dy).unit();
                    if normal.2 > -0.24 || part >= 7 {
                        mesh[idx].color = shade(normal, mesh[idx].p, part, &lobes) + tint;
                    } else {
                        mesh[idx].color = matte_dark;
                    }
                }
            }
            let half_w = w as f32 * 0.5;
            for v in mesh.iter_mut() {
                let sx = half_w + scale * v.p.0;
                let sy = half_w + scale * (v.p.1 + anchor);
                v.p.0 = sx;
                v.p.1 = sy;
                if sx < min_x {
                    min_x = sx;
                }
                if sx > max_x {
                    max_x = sx;
                }
                if sy < min_y {
                    min_y = sy;
                }
                if sy > max_y {
                    max_y = sy;
                }
            }
            for j in 0..L {
                for k in 0..U {
                    let a = j * U + k;
                    let b = j * U + (k + 1) % U;
                    for [i, l, m] in [[a, b, a + U], [b, b + U, a + U]] {
                        triangle(
                            [mesh[i], mesh[l], mesh[m]],
                            w,
                            &mut self.depth,
                            &mut self.samples,
                        );
                    }
                }
            }
        }
        let inv_ss = 1.0 / ss as f32;
        let x0 = ((min_x * inv_ss).floor() as isize - 1).clamp(0, size as isize) as usize;
        let y0 = ((min_y * inv_ss).floor() as isize - 1).clamp(0, size as isize) as usize;
        let x1 = ((max_x * inv_ss).ceil() as isize + 2).clamp(0, size as isize) as usize;
        let y1 = ((max_y * inv_ss).ceil() as isize + 2).clamp(0, size as isize) as usize;
        let bounds = if x0 < x1 && y0 < y1 {
            [x0, y0, x1, y1]
        } else {
            [0, 0, 0, 0]
        };
        // Resolve coverage in premultiplied BGRA, keeping interiors fully opaque.
        if bounds[0] < bounds[2] && bounds[1] < bounds[3] {
            match ss {
                4 => resolve_rect::<4>(&self.samples, pixels, size, bounds),
                3 => resolve_rect::<3>(&self.samples, pixels, size, bounds),
                _ => resolve_rect::<2>(&self.samples, pixels, size, bounds),
            }
        }
        self.prev_bounds = bounds;
    }
}

// Specialize the small box filter so LLVM can unroll it and eliminate divides.
fn resolve_rect<const S: usize>(
    samples: &[u32],
    pixels: &mut [u32],
    size: usize,
    [x0, y0, x1, y1]: [usize; 4],
) {
    let count = (S * S) as u32;
    let half = count / 2;
    let w = size * S;
    for y in y0..y1 {
        let out_row = &mut pixels[y * size + x0..y * size + x1];
        let base_y = y * S * w;
        for (i, out) in out_row.iter_mut().enumerate() {
            let x = x0 + i;
            let (mut rb, mut ag) = (0u32, 0u32);
            for j in 0..S {
                let base = base_y + j * w + x * S;
                for &s in &samples[base..base + S] {
                    rb += s & 0x00ff00ff;
                    ag += (s >> 8) & 0x00ff00ff;
                }
            }
            let avg = |v: u32| ((v & 65535) + half) / count | ((((v >> 16) + half) / count) << 16);
            *out = avg(rb) | (avg(ag) << 8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Writes visual inspection images to artifacts/bloom-poses"]
    fn export_pose_previews() {
        use super::super::life::Input;
        use std::{fs, path::Path};

        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/bloom-poses");
        fs::create_dir_all(&dir).unwrap();
        let size = 280usize;
        for name in ["idle", "sleep", "bud", "curious"] {
            let mut life = Life::new();
            let input = match name {
                "sleep" => Input {
                    rest: 1.,
                    ..Default::default()
                },
                "curious" => Input {
                    near: 0.9,
                    motion: 0.34,
                    gaze: V(0.82, -0.28, 0.),
                    gesture: super::super::life::Gesture {
                        thought: 0.45,
                        stretch: 0.24,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                _ => Input::default(),
            };
            if name == "bud" {
                life.curl_bud(12.);
            }
            for _ in 0..if name == "sleep" { 600 } else { 90 } {
                life.update(1. / 60., input);
            }
            let mut pixels = vec![0u32; size * size];
            Renderer::new().draw(&life, size, 90., &mut pixels, false, f32::INFINITY);
            // A top-down 32-bit BMP with an opaque background for inspection.
            let mut bmp = Vec::new();
            let bytes = (size * size * 4) as u32;
            bmp.extend_from_slice(b"BM");
            bmp.extend_from_slice(&(54 + bytes).to_le_bytes());
            bmp.extend_from_slice(&[0; 4]);
            bmp.extend_from_slice(&54u32.to_le_bytes());
            bmp.extend_from_slice(&40u32.to_le_bytes());
            bmp.extend_from_slice(&(size as i32).to_le_bytes());
            bmp.extend_from_slice(&(-(size as i32)).to_le_bytes());
            bmp.extend_from_slice(&1u16.to_le_bytes());
            bmp.extend_from_slice(&32u16.to_le_bytes());
            bmp.extend_from_slice(&0u32.to_le_bytes());
            bmp.extend_from_slice(&bytes.to_le_bytes());
            bmp.extend_from_slice(&[0; 16]);
            for pixel in pixels {
                let alpha = pixel >> 24;
                let color = if alpha == 0 { 0xff302838 } else { pixel };
                bmp.extend_from_slice(&color.to_le_bytes());
            }
            fs::write(dir.join(format!("{name}.bmp")), bmp).unwrap();
        }
    }

    #[test]
    fn dirty_rect_clear_matches_full_clear_across_frames() {
        let mut opt = Renderer::new();
        let mut life = Life::new();
        let size = 128usize;
        let mut pixels_opt = vec![0u32; size * size];
        for i in 0..4 {
            life.update(
                0.05,
                super::super::life::Input {
                    roll: i as f32 * 0.25,
                    ..Default::default()
                },
            );
            opt.draw(&life, size, 32.0, &mut pixels_opt, true, f32::INFINITY);
            let mut fresh = Renderer::new();
            let mut pixels_ref = vec![0u32; size * size];
            fresh.draw(&life, size, 32.0, &mut pixels_ref, true, f32::INFINITY);
            assert_eq!(pixels_opt, pixels_ref, "frame {i} diverged from full clear");
        }
    }
}

// Diffuse colour ramps in display space. A broad upper-left key fades
// into cool fill, without a specular or emissive component.
const MATTE: [(V, V); 7] = [
    (V(182., 139., 193.), V(255., 247., 243.)),
    (V(147., 98., 186.), V(246., 227., 255.)),
    (V(136., 88., 176.), V(217., 182., 255.)),
    (V(160., 110., 182.), V(255., 241., 254.)),
    (V(141., 93., 178.), V(227., 189., 255.)),
    (V(150., 103., 181.), V(255., 239., 249.)),
    (V(167., 128., 163.), V(255., 248., 243.)),
];
fn shade(n: V, p: V, part: usize, lobes: &[[V; 3]; 7]) -> V {
    let key = n.dot(V(-0.568, -0.766, 0.303)).clamp(-1., 1.);
    if part >= 7 {
        let soft = n.dot(V(-0.29, -0.36, 0.886)).max(0.).powi(8);
        return V(40., 35., 47.)
            + V(36., 34., 30.) * ((key + 1.) * 0.5).powi(3)
            + V(24., 23., 25.) * soft;
    }
    let mut contact = 0.;
    for (i, centres) in lobes.iter().enumerate() {
        if i == part {
            continue;
        }
        let inv_r2 = INV_REACH_SQ[i];
        let mut shade = 0f32;
        for &c in centres {
            let d = c - p;
            let near = (1. - d.dot(d) * inv_r2).max(0.);
            shade = shade.max(near * near * (0.51 + n.dot(d)).max(0.));
        }
        contact += shade;
    }
    let (dark, light) = MATTE[part];
    let diffuse = (0.50 + key * 0.445 + 0.065 * n.2 - 0.052 * p.1).clamp(0., 1.);
    let weight = if part == 6 {
        0.62 * diffuse + 0.38 * diffuse.sqrt()
    } else {
        diffuse
    };
    dark + (light - dark) * weight - V(64., 70., 58.) * (contact / (1. + 0.65 * contact))
}
fn triangle([a, b, c]: [Vertex; 3], w: usize, z: &mut [f32], dst: &mut [u32]) {
    let e = b.p - a.p;
    let f = c.p - a.p;
    let area = e.0 * f.1 - e.1 * f.0;
    if area <= 0.00001 {
        return;
    }
    // Half-open spans use identical top-to-bottom edges on neighbouring
    // triangles. Shading uses plane gradients, not per-sample barycentrics.
    let inv = area.recip();
    let dz = (e.2 * f.1 - f.2 * e.1) * inv;
    let dy = (f.2 * e.0 - e.2 * f.0) * inv;
    let ab = b.color - a.color;
    let ac = c.color - a.color;
    let cx = (ab * f.1 - ac * e.1) * inv;
    let cy = (ac * e.0 - ab * f.0) * inv;
    let (mut top, mut mid, mut end) = (a.p, b.p, c.p);
    if top.1 > mid.1 {
        std::mem::swap(&mut top, &mut mid)
    }
    if mid.1 > end.1 {
        std::mem::swap(&mut mid, &mut end)
    }
    if top.1 > mid.1 {
        std::mem::swap(&mut top, &mut mid)
    }
    let start = |y: f32| ((y + 0.5) as usize).min(w);
    let long = (end.0 - top.0) / (end.1 - top.1);
    for (p, q) in [(top, mid), (mid, end)] {
        let first = start(p.1);
        let last = start(q.1);
        if first >= last {
            continue;
        }
        let short = (q.0 - p.0) / (q.1 - p.1);
        for y in first..last {
            let fy = y as f32 + 0.5;
            let x0 = start(top.0 + (fy - top.1) * long);
            let x1 = start(p.0 + (fy - p.1) * short);
            let left = x0.min(x1);
            let right = x0.max(x1);
            if left == right {
                continue;
            }
            let range = y * w + left..y * w + right;
            let dx = left as f32 + 0.5 - a.p.0;
            let mut depth = a.p.2 + dz * dx + dy * (fy - a.p.1);
            let mut color = a.color + cx * dx + cy * (fy - a.p.1);
            for (prev, out) in z[range.clone()].iter_mut().zip(&mut dst[range]) {
                if depth > *prev {
                    *prev = depth;
                    *out = 0xff000000
                        | ((color.0 as u8 as u32) << 16)
                        | ((color.1 as u8 as u32) << 8)
                        | color.2 as u8 as u32;
                }
                depth += dz;
                color = color + cx;
            }
        }
    }
}
