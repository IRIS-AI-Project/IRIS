//! Native input and list controls keep Windows keyboard, IME and accessibility support.
use super::*;

pub(super) unsafe fn reveal(hwnd: HWND, owner: HWND) {
    let s = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
    let r = win::rect(owner);
    let work = win::work_area(POINT {
        x: r.left,
        y: r.top,
    });
    let dpi = GetDpiForWindow(owner).max(96);
    let (w, h) = (*s).mode.size();
    let size = [w, h].map(|n| panel::pixels(n, dpi));
    let gap = panel::pixels(8, dpi);
    let left = r.left - gap - size[0];
    let side = if left >= work.left { 1 } else { -1 };
    let pos = win::constrain(
        POINT {
            x: if side == 1 { left } else { r.right + gap },
            y: r.top + (r.bottom - r.top - size[1]) / 2,
        },
        size,
        work,
    );
    win::place(hwnd, pos, size);
    resize_controls(hwnd, s);
    (*s).started = Instant::now();
    (*s).side = side;
    (*s).transition = Some((Instant::now(), true, pos, side));
    SetTimer(hwnd, 1, 16, None);
    frame(hwnd, s);
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    SetFocus(if (*s).mode == Mode::Editor {
        (*s).edit
    } else {
        (*s).list
    });
}

pub(super) unsafe fn dismiss(hwnd: HWND, s: *mut WindowState) {
    let r = win::rect(hwnd);
    (*s).transition = Some((
        Instant::now(),
        false,
        POINT {
            x: r.left,
            y: r.top,
        },
        (*s).side,
    ));
    frame(hwnd, s);
}

pub(super) unsafe fn frame(hwnd: HWND, s: *mut WindowState) {
    let motion = (*s).motion;
    if let Some((start, opening, pos, side)) = (*s).transition {
        let duration = if opening { 0.165 } else { 0.110 };
        let t = if motion {
            (start.elapsed().as_secs_f32() / duration).min(1.)
        } else {
            1.
        };
        let f = if opening {
            1. - (1. - t).powi(3)
        } else {
            (1. - t).powi(3)
        };
        let alpha = 255.;
        SetLayeredWindowAttributes(
            hwnd,
            0,
            (alpha * if opening { 0.42 + 0.58 * f } else { f }) as u8,
            LWA_ALPHA,
        );
        win::move_to(
            hwnd,
            POINT {
                x: pos.x
                    + side
                        * (panel::pixels(14, GetDpiForWindow(hwnd)) as f32 * (1. - f)).round()
                            as i32,
                y: pos.y,
            },
        );
        if t >= 1. {
            if !opening {
                KillTimer(hwnd, 1);
                ShowWindow(hwnd, SW_HIDE);
                (*s).transition = None;
                return;
            }
            (*s).transition = None;
            SetTimer(hwnd, 1, 33, None);
        }
    }
    let hover = WindowFromPoint(win::cursor());
    let dt = (*s).last.elapsed().as_secs_f32();
    (*s).last = Instant::now();
    for (i, b) in (*s).actions.into_iter().enumerate() {
        if b.is_null() {
            continue;
        }
        let goal = f32::from(b == hover);
        let old = (*s).glow[i];
        if old != goal {
            let delta = dt / if goal > old { 0.22 } else { 0.17 };
            (*s).glow[i] = if motion {
                old + (goal - old).clamp(-delta, delta)
            } else {
                goal
            };
            InvalidateRect(b, null(), 0);
        }
    }
    if motion && GetForegroundWindow() == hwnd {
        InvalidateRect(hwnd, null(), 0);
    }
}

pub(super) unsafe fn resize_controls(hwnd: HWND, s: *mut WindowState) {
    if (*s).status.is_null() {
        return;
    }
    let mut r = RECT::default();
    GetClientRect(hwnd, &mut r);
    let dpi = GetDpiForWindow(hwnd).max(96);
    let p = |v| panel::pixels(v, dpi);
    let (w, h) = (r.right, r.bottom);
    if w <= 0 || h <= 0 {
        return;
    }
    (*s).image = panel::Bitmap::new([w, h]).ok();
    panel::shape_window(hwnd, w, h, dpi);
    let old = (*s).fonts;
    (*s).fonts = [
        panel::native_font(dpi, 13, 550),
        panel::native_font(dpi, 15, 450),
    ];
    let place = |b: HWND, x, y, width, height, large: bool| {
        SendMessageW(b, WM_SETFONT, (*s).fonts[large as usize] as usize, 0);
        MoveWindow(b, x, y, width, height, 1);
    };
    let actions = (*s).actions;
    let editor = (*s).mode == Mode::Editor;
    if editor {
        let expanded = (*s).expanded;
        for i in 0..4 {
            ShowWindow(actions[i], if expanded { SW_SHOWNA } else { SW_HIDE });
        }
        place(
            (*s).edit,
            p(20),
            p(20),
            w - p(80),
            h - p(if expanded { 118 } else { 100 }),
            true,
        );
        place(actions[5], w - p(50), p(12), p(36), p(36), false);
        place(actions[6], p(18), h - p(48), p(76), p(34), false);
        place(actions[4], w - p(146), h - p(48), p(128), p(34), false);
        if expanded {
            let width = (w - p(54)) / 4;
            for (i, b) in actions[..4].iter().enumerate() {
                place(
                    *b,
                    p(18) + i as i32 * (width + p(6)),
                    h - p(88),
                    width,
                    p(34),
                    false,
                );
            }
            ShowWindow((*s).status, SW_HIDE);
        } else {
            place((*s).status, p(22), h - p(71), w - p(44), p(20), false);
            ShowWindow((*s).status, SW_SHOWNA);
        }
    } else {
        place((*s).header, p(22), p(17), w - p(90), p(28), true);
        place((*s).list, p(22), p(54), w - p(44), h - p(148), false);
        place(actions[3], w - p(50), p(12), p(36), p(36), false);
        place((*s).status, p(22), h - p(74), w - p(76), p(21), false);
        let mut x = p(18);
        for (i, percent) in [28, 25, 47].into_iter().enumerate() {
            let width = (w - p(30)) * percent / 100;
            place(actions[i], x, h - p(48), width - p(6), p(34), false);
            x += width;
        }
    }
    for font in old {
        if !font.is_null() {
            DeleteObject(font);
        }
    }
    InvalidateRect(hwnd, null(), 0);
}

pub(super) unsafe fn paint_surface(hwnd: HWND, s: *mut WindowState) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(hwnd, &mut ps);
    let mut r = RECT::default();
    GetClientRect(hwnd, &mut r);
    let (w, h) = (r.right, r.bottom);
    if win::high_contrast() {
        FillRect(dc, &r, GetSysColorBrush(COLOR_WINDOW));
    } else if let Some(image) = (*s).image.as_mut() {
        GdiFlush();
        let light = if (*s).motion {
            glass::pulse((*s).started.elapsed().as_secs_f32())
        } else {
            0.86
        };
        glass::surface(
            image.pixels(),
            w as usize,
            h as usize,
            GetDpiForWindow(hwnd),
            light,
            true,
        );
        BitBlt(dc, 0, 0, w, h, image.dc, 0, 0, SRCCOPY);
    }
    EndPaint(hwnd, &ps);
}

pub(super) unsafe fn draw_action(s: *mut WindowState, item: &DRAWITEMSTRUCT) {
    let id = item.CtlID as usize;
    let Some(i) = (*s).actions.iter().position(|&b| b == item.hwndItem) else {
        return;
    };
    let label = match id {
        CLOSE => "×".into(),
        COPY => "Копировать".into(),
        MORE if (*s).expanded => "Скрыть".into(),
        _ => editor_text(item.hwndItem).unwrap_or_default(),
    };
    let font = (*s).fonts[usize::from(id == CLOSE)];
    panel::draw_button(
        item,
        font,
        &label,
        matches!(id, COPY | FILES_COPY_PATH),
        (*s).glow[i],
    );
}

fn transform(text: &str, id: usize) -> String {
    if id == CLEAN {
        text.split("\r\n")
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
            .join("\r\n")
    } else if text.chars().any(char::is_lowercase) {
        text.to_uppercase()
    } else {
        text.to_lowercase()
    }
}

pub(super) unsafe fn edit_action(hwnd: HWND, s: *mut WindowState, id: usize) {
    let edit = (*s).edit;
    let Some(text) = editor_text(edit) else {
        return;
    };
    if text.is_empty() {
        set_status((*s).status, "Сначала введите текст");
        SetFocus(edit);
        return;
    }
    if id == COPY {
        match copy_text_to_clipboard(hwnd, &text.encode_utf16().collect::<Vec<_>>()) {
            Ok(()) => set_status((*s).status, "Текст скопирован"),
            Err(e) => show_error(hwnd, &e),
        }
    } else {
        let next = transform(&text, id);
        if next.encode_utf16().count() > MAX_EDITOR_UTF16_UNITS {
            set_status((*s).status, "Результат слишком длинный");
            return;
        }
        if next != text {
            SendMessageW(edit, EM_SETSEL, 0, -1);
            SendMessageW(edit, EM_REPLACESEL, 1, wide(&next).as_ptr() as isize);
            set_status((*s).status, "Текст изменён  ·  Ctrl + Z — отменить");
        } else {
            set_status((*s).status, "Изменений нет");
        }
    }
    SetFocus(edit);
}

#[test]
fn edits_keep_paragraphs_and_unicode() {
    assert_eq!(
        transform("  Мир   тут\r\n\r\n ещё\tтекст ", CLEAN),
        "Мир тут\r\n\r\nещё текст"
    );
    assert_eq!(transform("ёж 🎵", CASE), "ЁЖ 🎵");
    assert_eq!(transform("ЁЖ", CASE), "ёж");
}
