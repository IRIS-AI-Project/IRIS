//! Floating, click-through speech cloud rendered above Bloom (Iris Tiny).
//!
//! Matches Iris Tiny's native visual language: matte graphite `#252525`,
//! warm cream text `#e2e0db`, `Geologica` font, rounded cloud silhouette with
//! subtle hairline border and pointer tail. Syncs cue pacing and per-word
//! reveal with `IrisBloomState` speech metadata sent over Named Pipe IPC.

use crate::{panel::{self, Bitmap}, win};
use iris_ipc::{IrisBloomPhase, IrisBloomState};
use std::{io, ptr::null_mut, time::Instant};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::*,
};

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("IrisTiny.SpeechBubble");
const BG_COLOR: u32 = 0x252525; // matte graphite (matches glass.rs / palette/art.rs)
const FG_COLOR: u32 = 0xe2e0db; // warm cream (matches palette/art.rs CREAM)

const MAX_CONTENT_W_DP: i32 = 236;
const PAD_X_DP: i32 = 14;
const PAD_Y_DP: i32 = 9;
const CORNER_R_DP: f32 = 16.0;
const TAIL_W_DP: f32 = 12.0;
const TAIL_H_DP: f32 = 6.0;
const SHADOW_PAD_DP: i32 = 8;
const GAP_ABOVE_AVATAR_DP: i32 = 10;
const FONT_DP: i32 = 13;
const LINE_GAP_DP: i32 = 3;
const CUE_MAX_CHARS: usize = 46;
const VISUAL_LEAD_SECS: f32 = 0.0;
const LINGER_SECS: f32 = 1.8;

#[derive(Clone, Debug)]
struct WordLayout {
    mask: Vec<u8>,
    w: usize,
    h: usize,
    x: i32,
    y: i32,
    reveal_at: f32,
}

struct CueLayout {
    words: Vec<WordLayout>,
    box_w: f32,
    box_h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BubblePlacement {
    pub x: i32,
    pub y: i32,
    pub flipped_below: bool,
    pub tail_offset_x: i32,
}

/// Splits text into readable short cues (~max_chars) respecting sentence, clause, and word boundaries.
pub(crate) fn split_cues(text: &str, max_chars: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let limit = max_chars.max(12);
    let mut cues = Vec::new();
    for para in trimmed.split('\n') {
        let p = para.trim();
        if p.is_empty() {
            continue;
        }
        if p.chars().count() <= limit {
            cues.push(p.to_owned());
            continue;
        }
        let sentences = split_by_delimiters(p, &['.', '!', '?', '…']);
        let mut current = String::new();
        for sent in sentences {
            if sent.chars().count() <= limit {
                if current.is_empty() {
                    current = sent;
                } else if current.chars().count() + 1 + sent.chars().count() <= limit {
                    current.push(' ');
                    current.push_str(&sent);
                } else {
                    cues.push(std::mem::take(&mut current));
                    current = sent;
                }
                continue;
            }
            if !current.is_empty() {
                cues.push(std::mem::take(&mut current));
            }
            let clauses = split_by_delimiters(&sent, &[',', ';', ':', '—', '–']);
            for clause in clauses {
                if clause.chars().count() <= limit {
                    if current.is_empty() {
                        current = clause;
                    } else if current.chars().count() + 1 + clause.chars().count() <= limit {
                        current.push(' ');
                        current.push_str(&clause);
                    } else {
                        cues.push(std::mem::take(&mut current));
                        current = clause;
                    }
                } else {
                    if !current.is_empty() {
                        cues.push(std::mem::take(&mut current));
                    }
                    for word in clause.split_whitespace() {
                        if current.is_empty() {
                            current = word.to_owned();
                        } else if current.chars().count() + 1 + word.chars().count() <= limit {
                            current.push(' ');
                            current.push_str(word);
                        } else {
                            cues.push(std::mem::take(&mut current));
                            current = word.to_owned();
                        }
                    }
                }
            }
        }
        if !current.is_empty() {
            cues.push(current);
        }
    }
    cues
}

fn split_by_delimiters(text: &str, delims: &[char]) -> Vec<String> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if delims.contains(&ch) {
            let mut end = idx + ch.len_utf8();
            while let Some(&(_, next_ch)) = chars.peek() {
                if delims.contains(&next_ch) {
                    end += next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let seg = text[start..end].trim();
            if !seg.is_empty() {
                parts.push(seg.to_owned());
            }
            start = end;
        }
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        parts.push(tail.to_owned());
    }
    if parts.is_empty() && !text.trim().is_empty() {
        parts.push(text.trim().to_owned());
    }
    parts
}

/// Computes cumulative end times (seconds) for each cue weighted by character count and punctuation pause.
pub(crate) fn cue_schedule(cues: &[String], total_duration_ms: u32) -> Vec<(f32, f32)> {
    if cues.is_empty() {
        return Vec::new();
    }
    let total_secs = if total_duration_ms > 0 {
        (total_duration_ms as f32 / 1000.0).max(0.45)
    } else {
        let chars: usize = cues.iter().map(|c| c.chars().count()).sum();
        (chars as f32 * 0.052).max(0.9)
    };
    let weights: Vec<f32> = cues
        .iter()
        .map(|c| {
            let t = c.trim();
            let base = t.chars().count().max(1) as f32;
            let pause = if t.ends_with(['.', '!', '?', '…']) {
                6.0
            } else if t.ends_with([',', ';', ':', '—', '–']) {
                3.0
            } else {
                0.0
            };
            base + pause
        })
        .collect();
    let total_w: f32 = weights.iter().sum::<f32>().max(1.0);
    let mut out = Vec::with_capacity(cues.len());
    let mut cursor = 0.0f32;
    for w in weights {
        let dur = total_secs * (w / total_w);
        out.push((cursor, dur.max(0.18)));
        cursor += dur;
    }
    out
}

/// Computes bubble window placement centered over Bloom, clamped to the work area
/// and flipping below Bloom when there is not enough room above.
pub(crate) fn compute_placement(
    avatar_center: POINT,
    avatar_radius: f32,
    win_w: i32,
    win_h: i32,
    gap: i32,
    work: RECT,
) -> BubblePlacement {
    let ideal_x = avatar_center.x - win_w / 2;
    let max_x = (work.right - win_w - 4).max(work.left + 4);
    let x = ideal_x.clamp(work.left + 4, max_x);

    let above_y = (avatar_center.y as f32 - avatar_radius) as i32 - gap - win_h;
    let (y, flipped_below) = if above_y < work.top + 8 {
        let below_y = (avatar_center.y as f32 + avatar_radius) as i32 + gap;
        let max_y = (work.bottom - win_h - 4).max(work.top + 4);
        (below_y.clamp(work.top + 4, max_y), true)
    } else {
        (above_y, false)
    };
    let tail_offset_x = (avatar_center.x - (x + win_w / 2)).clamp(-(win_w / 3), win_w / 3);
    BubblePlacement {
        x,
        y,
        flipped_below,
        tail_offset_x,
    }
}

/// Swap R and B channels because Windows `UpdateLayeredWindow` expects premultiplied BGRA
/// while `tiny_skia` rasterizes RGBA bytes.
fn paint_bgra(color_rgb: u32, opacity: f32) -> Paint<'static> {
    let r = ((color_rgb >> 16) & 255) as u8;
    let g = ((color_rgb >> 8) & 255) as u8;
    let b = (color_rgb & 255) as u8;
    let a = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut paint = Paint::default();
    paint.set_color_rgba8(b, g, r, a);
    paint.anti_alias = true;
    paint
}

fn cloud_path(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    tail_cx: f32,
    tail_w: f32,
    tail_h: f32,
    flipped_below: bool,
) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.45).min(h * 0.45);
    let k = 0.5522848 * r;
    let half_tw = tail_w * 0.5;
    let tcx = tail_cx.clamp(x + r + half_tw + 2.0, (x + w - r - half_tw - 2.0).max(x + r + half_tw + 2.0));
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    if flipped_below {
        p.line_to(tcx - half_tw, y);
        p.quad_to(tcx, y - tail_h * 1.15, tcx + half_tw, y);
    }
    p.line_to(x + w - r, y);
    p.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    if !flipped_below {
        p.line_to(tcx + half_tw, y + h);
        p.quad_to(tcx, y + h + tail_h * 1.15, tcx - half_tw, y + h);
    }
    p.line_to(x + r, y + h);
    p.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    p.close();
    p.finish()
}

pub struct SpeechBubble {
    hwnd: HWND,
    bitmap: Option<Bitmap>,
    visible: bool,
    segment_id: u64,
    cues: Vec<String>,
    schedule: Vec<(f32, f32)>,
    active_cue_idx: usize,
    layout: Option<CueLayout>,
    layout_dpi: u32,
    segment_started: Instant,
    was_speaking: bool,
    linger_until: Option<Instant>,
    interrupted: bool,
    opacity: f32,
    drift: f32,
    last_frame: Instant,
    cur_box_w: f32,
    cur_box_h: f32,
}

impl Drop for SpeechBubble {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

impl SpeechBubble {
    pub fn new(avatar: HWND) -> io::Result<Self> {
        win::register(CLASS, Some(bubble_proc))?;
        let hwnd = win::popup(
            CLASS,
            "Iris speech bubble",
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        )?;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, avatar as isize);
        }
        Ok(Self {
            hwnd,
            bitmap: None,
            visible: false,
            segment_id: 0,
            cues: Vec::new(),
            schedule: Vec::new(),
            active_cue_idx: 0,
            layout: None,
            layout_dpi: 0,
            segment_started: Instant::now(),
            was_speaking: false,
            linger_until: None,
            interrupted: false,
            opacity: 0.0,
            drift: 0.0,
            last_frame: Instant::now(),
            cur_box_w: 0.0,
            cur_box_h: 0.0,
        })
    }

    pub fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.opacity = 0.0;
        self.drift = 0.0;
        self.linger_until = None;
    }

    pub fn tick(
        &mut self,
        anchor: Option<(POINT, f32, u32)>,
        state: Option<&IrisBloomState>,
        motion: bool,
    ) -> u32 {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().clamp(0.001, 0.1);
        self.last_frame = now;

        let Some((center, radius, dpi)) = anchor else {
            self.hide();
            return 0;
        };

        let Some(state) = state else {
            if !self.visible {
                return 0;
            }
            self.hide();
            return 0;
        };

        if state.phase == IrisBloomPhase::Interrupted {
            self.interrupted = true;
            self.linger_until = None;
        }

        let speaking = state.iris_speaking;
        if speaking {
            self.interrupted = false;
            self.linger_until = None;
            if let Some(ref text) = state.speech_text {
                let seg_id = state.speech_segment_id;
                if seg_id != 0 && seg_id != self.segment_id && !text.trim().is_empty() {
                    let cues = split_cues(text, CUE_MAX_CHARS);
                    if !cues.is_empty() {
                        self.segment_id = seg_id;
                        self.schedule = cue_schedule(&cues, state.speech_duration_ms);
                        self.cues = cues;
                        self.active_cue_idx = 0;
                        self.layout = None;
                        self.segment_started = now;
                        if !self.visible {
                            self.drift = if motion { 7.0 } else { 0.0 };
                        }
                    }
                }
            }
        } else if self.was_speaking && !self.cues.is_empty() && !self.interrupted {
            // Natural end of utterance: snap reveal to full and linger briefly
            self.active_cue_idx = self.cues.len() - 1;
            self.linger_until = Some(now + std::time::Duration::from_secs_f32(LINGER_SECS));
        }
        self.was_speaking = speaking;

        if self.cues.is_empty() {
            self.hide();
            return 0;
        }

        let wants_visible = speaking || self.linger_until.is_some_and(|t| now < t);
        let fade_speed = if self.interrupted { 9.0 } else if wants_visible { 11.0 } else { 5.2 };
        let target_opacity = if wants_visible && !self.interrupted { 1.0 } else { 0.0 };
        if motion {
            self.opacity += (target_opacity - self.opacity) * (1.0 - (-fade_speed * dt).exp());
            if (self.opacity - target_opacity).abs() < 0.01 {
                self.opacity = target_opacity;
            }
            let target_drift = if wants_visible { 0.0 } else { 4.0 };
            self.drift += (target_drift - self.drift) * (1.0 - (-9.0 * dt).exp());
        } else {
            self.opacity = target_opacity;
            self.drift = 0.0;
        }

        if self.opacity <= 0.01 && target_opacity == 0.0 {
            self.cues.clear();
            self.schedule.clear();
            self.layout = None;
            self.hide();
            return 0;
        }

        // Advance active cue based on playback elapsed clock + visual lead
        let elapsed = now.duration_since(self.segment_started).as_secs_f32() + VISUAL_LEAD_SECS;
        if speaking && !self.schedule.is_empty() {
            let mut next_idx = self.active_cue_idx;
            for (i, &(start, _)) in self.schedule.iter().enumerate() {
                if elapsed >= start {
                    next_idx = next_idx.max(i);
                }
            }
            next_idx = next_idx.min(self.cues.len() - 1);
            if next_idx != self.active_cue_idx {
                self.active_cue_idx = next_idx;
                self.layout = None;
            }
        }

        if self.layout.is_none() || self.layout_dpi != dpi {
            let cue_dur = self
                .schedule
                .get(self.active_cue_idx)
                .map(|&(_, d)| d)
                .unwrap_or(1.2);
            self.layout = layout_cue(&self.cues[self.active_cue_idx], dpi, cue_dur);
            self.layout_dpi = dpi;
        }
        let Some(ref layout) = self.layout else {
            self.hide();
            return 0;
        };

        if self.cur_box_w <= 1.0 || self.cur_box_h <= 1.0 || !motion {
            self.cur_box_w = layout.box_w;
            self.cur_box_h = layout.box_h;
        } else {
            let k = 1.0 - (-12.0 * dt).exp();
            self.cur_box_w += (layout.box_w - self.cur_box_w) * k;
            self.cur_box_h += (layout.box_h - self.cur_box_h) * k;
        }

        let scale = dpi as f32 / 96.0;
        let shadow_pad = (SHADOW_PAD_DP as f32 * scale).round() as i32;
        let tail_h = (TAIL_H_DP * scale).round() as i32;
        let tail_w = TAIL_W_DP * scale;
        let box_w = self.cur_box_w.ceil() as i32;
        let box_h = self.cur_box_h.ceil() as i32;
        let win_w = (box_w + shadow_pad * 2).max(32);
        let win_h = (box_h + shadow_pad * 2 + tail_h).max(24);

        let gap = (GAP_ABOVE_AVATAR_DP as f32 * scale).round() as i32;
        let work = win::work_area(center);
        let placement = compute_placement(center, radius, win_w, win_h, gap, work);

        if self
            .bitmap
            .as_ref()
            .is_none_or(|b| b.size != [win_w, win_h])
        {
            let Ok(bm) = Bitmap::new([win_w, win_h]) else {
                self.hide();
                return 0;
            };
            self.bitmap = Some(bm);
        }
        let Some(bm) = self.bitmap.as_mut() else {
            return 0;
        };

        let cue_start = self
            .schedule
            .get(self.active_cue_idx)
            .map(|&(s, _)| s)
            .unwrap_or(0.0);
        let cue_elapsed = if speaking && motion {
            (elapsed - cue_start).max(0.0)
        } else {
            f32::INFINITY
        };

        render_bubble(
            bm,
            win_w as usize,
            win_h as usize,
            scale,
            shadow_pad as f32,
            box_w as f32,
            box_h as f32,
            tail_w,
            tail_h as f32,
            placement.tail_offset_x as f32,
            placement.flipped_below,
            layout,
            cue_elapsed,
            self.opacity,
            motion,
        );

        let draw_y = placement.y
            + (self.drift * scale).round() as i32 * if placement.flipped_below { -1 } else { 1 };
        bm.present(self.hwnd, POINT { x: placement.x, y: draw_y }, 255);
        if !self.visible {
            self.visible = true;
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        16
    }
}

#[allow(clippy::too_many_arguments)]
fn render_bubble(
    bm: &mut Bitmap,
    win_w: usize,
    win_h: usize,
    scale: f32,
    pad: f32,
    box_w: f32,
    box_h: f32,
    tail_w: f32,
    tail_h: f32,
    tail_offset_x: f32,
    flipped_below: bool,
    layout: &CueLayout,
    cue_elapsed: f32,
    opacity: f32,
    motion: bool,
) {
    let pixels = bm.pixels();
    pixels.fill(0);
    let Some(mut pixmap) = PixmapMut::from_bytes(
        bytemuck::cast_slice_mut(pixels),
        win_w as u32,
        win_h as u32,
    ) else {
        return;
    };

    let bx = pad;
    let by = if flipped_below { pad + tail_h } else { pad };
    let tail_cx = bx + box_w * 0.5 + tail_offset_x;
    let r = CORNER_R_DP * scale;

    if let Some(shadow_path) = cloud_path(
        bx,
        by + 2.5 * scale,
        box_w,
        box_h,
        r,
        tail_cx,
        tail_w,
        tail_h,
        flipped_below,
    ) {
        pixmap.fill_path(
            &shadow_path,
            &paint_bgra(0x000000, 0.24 * opacity),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    if let Some(body_path) = cloud_path(
        bx,
        by,
        box_w,
        box_h,
        r,
        tail_cx,
        tail_w,
        tail_h,
        flipped_below,
    ) {
        pixmap.fill_path(
            &body_path,
            &paint_bgra(BG_COLOR, 0.94 * opacity),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        let stroke = Stroke {
            width: 1.0 * scale,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        pixmap.stroke_path(
            &body_path,
            &paint_bgra(FG_COLOR, 0.16 * opacity),
            &stroke,
            Transform::identity(),
            None,
        );
    }

    // Composite cached per-word GDI alpha masks (zero GDI calls per frame)
    let ox = bx.round() as i32;
    let oy = by.round() as i32;
    let fg_r = ((FG_COLOR >> 16) & 255) as f32;
    let fg_g = ((FG_COLOR >> 8) & 255) as f32;
    let fg_b = (FG_COLOR & 255) as f32;

    for word in &layout.words {
        let word_t = if !motion || cue_elapsed.is_infinite() {
            1.0
        } else {
            ((cue_elapsed - word.reveal_at) / 0.11).clamp(0.0, 1.0)
        };
        if word_t <= 0.005 {
            continue;
        }
        let eased = 1.0 - (1.0 - word_t).powi(3);
        let alpha_mul = opacity * eased;
        let y_shift = if motion {
            ((1.0 - eased) * 2.0 * scale).round() as i32
        } else {
            0
        };
        let left = ox + word.x;
        let top = oy + word.y + y_shift;
        for row in 0..word.h {
            let py = top + row as i32;
            if py < 0 || py >= win_h as i32 {
                continue;
            }
            for col in 0..word.w {
                let px = left + col as i32;
                if px < 0 || px >= win_w as i32 {
                    continue;
                }
                let mask_a = word.mask[row * word.w + col] as f32 / 255.0;
                let a = mask_a * alpha_mul;
                if a <= 0.003 {
                    continue;
                }
                let idx = (py as usize * win_w + px as usize) * 4;
                let data = pixmap.data_mut();
                let dst_b = data[idx] as f32;
                let dst_g = data[idx + 1] as f32;
                let dst_r = data[idx + 2] as f32;
                let dst_a = data[idx + 3] as f32 / 255.0;
                let out_a = (a + dst_a * (1.0 - a)).clamp(0.0, 1.0);
                // Premultiplied BGRA over
                data[idx] = (fg_b * a + dst_b * (1.0 - a)).clamp(0.0, 255.0).round() as u8;
                data[idx + 1] = (fg_g * a + dst_g * (1.0 - a)).clamp(0.0, 255.0).round() as u8;
                data[idx + 2] = (fg_r * a + dst_r * (1.0 - a)).clamp(0.0, 255.0).round() as u8;
                data[idx + 3] = (out_a * 255.0).clamp(0.0, 255.0).round() as u8;
            }
        }
    }
}

fn layout_cue(text: &str, dpi: u32, duration_secs: f32) -> Option<CueLayout> {
    let words_raw: Vec<&str> = text.split_whitespace().collect();
    if words_raw.is_empty() {
        return None;
    }
    let p = |v: i32| panel::pixels(v, dpi);
    let max_content_w = p(MAX_CONTENT_W_DP).max(80);
    let pad_x = p(PAD_X_DP);
    let pad_y = p(PAD_Y_DP);
    let line_gap = p(LINE_GAP_DP);
    let font_h = p(FONT_DP);

    let font = panel::native_font(dpi, FONT_DP, 450);
    if font.is_null() {
        return None;
    }

    let mut measured: Vec<(String, i32, i32, Vec<u8>)> = Vec::with_capacity(words_raw.len());
    let space_w: i32;
    let line_h: i32;

    unsafe {
        let hdc = CreateCompatibleDC(null_mut());
        if hdc.is_null() {
            DeleteObject(font);
            return None;
        }
        let prev_font = SelectObject(hdc, font);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, 0xffffff);

        let sp = win::wide(" ");
        let mut sp_sz = SIZE { cx: 0, cy: 0 };
        GetTextExtentPoint32W(hdc, sp.as_ptr(), 1, &mut sp_sz);
        space_w = sp_sz.cx.max(p(3));
        line_h = sp_sz.cy.max(font_h + p(2));

        for raw in &words_raw {
            let wide = win::wide(raw);
            let mut sz = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(hdc, wide.as_ptr(), (wide.len() - 1) as i32, &mut sz);
            let w = (sz.cx + 2).max(1);
            let h = (sz.cy.max(line_h) + 2).max(1);
            let Ok(mut bm) = Bitmap::new([w, h]) else {
                continue;
            };
            bm.pixels().fill(0);
            let prev_bm_font = SelectObject(bm.dc, font);
            SetBkMode(bm.dc, TRANSPARENT as i32);
            SetTextColor(bm.dc, 0xffffff);
            let mut r = RECT {
                left: 1,
                top: 0,
                right: w,
                bottom: h,
            };
            DrawTextW(
                bm.dc,
                wide.as_ptr(),
                -1,
                &mut r,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            GdiFlush();
            SelectObject(bm.dc, prev_bm_font);
            let mask: Vec<u8> = bm.pixels().iter().map(|px| (*px & 255) as u8).collect();
            measured.push(((*raw).to_owned(), w, h, mask));
        }
        SelectObject(hdc, prev_font);
        DeleteDC(hdc);
        DeleteObject(font);
    }

    if measured.is_empty() {
        return None;
    }

    // Wrap into lines (centered horizontally inside the bubble)
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut cur_line = Vec::new();
    let mut cur_w = 0i32;
    for (i, (_, w, _, _)) in measured.iter().enumerate() {
        let needed = if cur_line.is_empty() { *w } else { cur_w + space_w + *w };
        if !cur_line.is_empty() && needed > max_content_w {
            lines.push(std::mem::take(&mut cur_line));
            cur_w = *w;
            cur_line.push(i);
        } else {
            cur_w = needed;
            cur_line.push(i);
        }
    }
    if !cur_line.is_empty() {
        lines.push(cur_line);
    }

    let max_line_w = lines
        .iter()
        .map(|line| {
            let ws: i32 = line.iter().map(|&i| measured[i].1).sum();
            ws + space_w * (line.len().saturating_sub(1) as i32)
        })
        .max()
        .unwrap_or(0);

    let box_w = (max_line_w + pad_x * 2).max(p(52)) as f32;
    let total_text_h = line_h * lines.len() as i32 + line_gap * lines.len().saturating_sub(1) as i32;
    let box_h = (total_text_h + pad_y * 2).max(p(32)) as f32;

    let total_chars: f32 = measured
        .iter()
        .map(|(w, _, _, _)| w.chars().count().max(1) as f32)
        .sum::<f32>()
        .max(1.0);
    let sweep = (duration_secs * 0.88).max(0.15);

    let mut word_layouts = Vec::with_capacity(measured.len());
    let mut char_cursor = 0.0f32;
    let mut y = pad_y;
    for line in &lines {
        let lw: i32 = line.iter().map(|&i| measured[i].1).sum::<i32>()
            + space_w * (line.len().saturating_sub(1) as i32);
        let mut x = ((box_w as i32 - lw) / 2).max(pad_x);
        for &idx in line {
            let (ref raw, w, h, ref mask) = measured[idx];
            let reveal_at = (char_cursor / total_chars) * sweep;
            char_cursor += raw.chars().count().max(1) as f32;
            word_layouts.push(WordLayout {
                mask: mask.clone(),
                w: w as usize,
                h: h as usize,
                x,
                y,
                reveal_at,
            });
            x += w + space_w;
        }
        y += line_h + line_gap;
    }

    Some(CueLayout {
        words: word_layouts,
        box_w,
        box_h,
    })
}

unsafe extern "system" fn bubble_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_CLOSE => 0,
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_font_renders_cyrillic_across_monitor_changes() {
        // Cargo runs this binary without a sibling .ttf file.
        let family = windows::core::PCWSTR(panel::ui_face());
        assert_eq!(unsafe { family.to_string() }.unwrap(), "Geologica");
        let layout = |dpi| layout_cue("Привет, Ёжик! Iris", dpi, 2.0).unwrap();
        let first = layout(96);
        assert_eq!(first.words.len(), 3);
        assert!(first.words.iter().all(|word| word.mask.iter().any(|a| *a > 0)));
        assert!(layout(144).words[0].h > first.words[0].h);
        assert_eq!(layout(96).words[0].mask, first.words[0].mask);
    }

    #[test]
    fn split_cues_respects_boundaries_and_max_len() {
        let text = "Привет! Как у тебя дела сегодня? Я проверила файлы, всё готово к запуску.";
        let cues = split_cues(text, 40);
        assert!(cues.len() >= 2);
        for cue in &cues {
            assert!(!cue.trim().is_empty());
        }
        assert!(cues[0].contains("Привет"));
    }

    #[test]
    fn cue_schedule_weights_punctuation_and_respects_duration() {
        let cues = vec![
            "Коротко.".into(),
            "Более длинная фраза для проверки темпа.".into(),
        ];
        let sched = cue_schedule(&cues, 3000);
        assert_eq!(sched.len(), 2);
        assert_eq!(sched[0].0, 0.0);
        assert!(sched[1].1 > sched[0].1);
        let total: f32 = sched.iter().map(|&(_, d)| d).sum();
        assert!((total - 3.0).abs() < 0.05);
    }

    #[test]
    fn placement_flips_below_when_avatar_near_top_edge() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let high = compute_placement(POINT { x: 960, y: 80 }, 72.0, 220, 60, 10, work);
        assert!(high.flipped_below);
        assert!(high.y >= 150);

        let mid = compute_placement(POINT { x: 960, y: 600 }, 72.0, 220, 60, 10, work);
        assert!(!mid.flipped_below);
        assert!(mid.y < 520);

        let left_edge = compute_placement(POINT { x: 40, y: 600 }, 72.0, 220, 60, 10, work);
        assert!(left_edge.x >= work.left + 4);
        assert!(left_edge.tail_offset_x < 0);
    }
}
