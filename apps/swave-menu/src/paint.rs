//! Draws the menu into a 32-bit picture and shows it as the layered window's
//! content (per-pixel alpha), in the look of a classic trainer: a header with
//! the name, a green section bar with the place, the items with the selected
//! one lit white, a footer and a line that says what the item does.

use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};

use crate::menu::View;

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

const GREEN: u32 = rgb(46, 214, 110);
const WHITE: u32 = rgb(240, 240, 240);
const GREY: u32 = rgb(140, 140, 146);
const DIM: u32 = rgb(105, 105, 110);
const PANEL: u32 = rgb(22, 22, 25);
const HEADER: u32 = rgb(12, 12, 14);
const BAR: u32 = rgb(8, 8, 10);
const LIT: u32 = rgb(244, 244, 244);
const DARK_TEXT: u32 = rgb(12, 12, 12);
const DESCRIPTION: u32 = rgb(15, 15, 18);

/// With `--preview <file.bmp>`: the next picture is also written there.
pub static PREVIEW: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Premultiplied BGRA rows as a 32-bit BMP (top-down).
fn write_bmp(path: &str, w: i32, h: i32, pixels: &[u32]) {
    let mut out = Vec::with_capacity(54 + pixels.len() * 4);
    let size = 54 + pixels.len() as u32 * 4;
    out.extend(b"BM");
    out.extend(size.to_le_bytes());
    out.extend([0u8; 4]);
    out.extend(54u32.to_le_bytes());
    out.extend(40u32.to_le_bytes());
    out.extend(w.to_le_bytes());
    out.extend((-h).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend([0u8; 24]);
    for p in pixels {
        out.extend(p.to_le_bytes());
    }
    let _ = std::fs::write(path, out);
}

/// Rows shown at once (more scroll).
const VISIBLE: usize = 12;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct Canvas {
    dc: HDC,
    scale: f64,
}

impl Canvas {
    fn px(&self, v: f64) -> i32 {
        (v * self.scale).round() as i32
    }

    fn fill(&self, r: RECT, colour: u32) {
        // SAFETY: our own DC; the brush is deleted after use.
        unsafe {
            let brush = CreateSolidBrush(colour);
            FillRect(self.dc, &r, brush);
            DeleteObject(brush);
        }
    }

    fn font(&self, size: f64, weight: i32) -> HFONT {
        let face: Vec<u16> = "Segoe UI".encode_utf16().chain([0]).collect();
        // SAFETY: plain object creation.
        unsafe { CreateFontW(-self.px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 4, 0, face.as_ptr()) }
    }

    fn text(&self, s: &str, mut r: RECT, colour: u32, font: HFONT, flags: u32) {
        if s.is_empty() {
            return;
        }
        let w = wide(s);
        // SAFETY: our own DC and font; the text lives through the call.
        unsafe {
            let old = SelectObject(self.dc, font);
            SetTextColor(self.dc, colour);
            let flags = if flags & DT_WORDBREAK != 0 { flags | DT_NOPREFIX } else { flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX };
            DrawTextW(self.dc, w.as_ptr(), w.len() as i32, &mut r, flags);
            SelectObject(self.dc, old);
        }
    }
}

fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
    RECT { left: l, top: t, right: r, bottom: b }
}

/// Draws `view` at screen point `at`, `scale` times the size made for 1080p.
pub fn show(hwnd: HWND, at: (i32, i32), scale: f64, view: &View) {
    let s = |v: f64| (v * scale).round() as i32;
    let (w, header, bar, row, foot, desc) = (s(310.0), s(92.0), s(28.0), s(30.0), s(22.0), s(48.0));
    let shown = view.count.min(VISIBLE);
    let h = header + bar + row * shown as i32 + foot + desc;
    // SAFETY: plain GDI work on objects made and freed here.
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            DeleteDC(dc);
            ReleaseDC(std::ptr::null_mut(), screen);
            return;
        }
        let old = SelectObject(dc, bitmap);
        SetBkMode(dc, TRANSPARENT as _);
        let c = Canvas { dc, scale };
        let (title, sub, label, small) = (c.font(44.0, 800), c.font(12.5, 700), c.font(16.5, 500), c.font(12.0, 500));

        // The header: the name, "MOD MENU" in green, a green line under it.
        c.fill(rect(0, 0, w, h), PANEL);
        c.fill(rect(0, 0, w, header), HEADER);
        c.fill(rect(0, 0, w, s(2.0)), GREEN);
        c.text("SWAVE", rect(0, s(8.0), w, s(62.0)), WHITE, title, DT_CENTER);
        c.text("MOD MENU", rect(0, s(60.0), w, s(80.0)), GREEN, sub, DT_CENTER);
        c.fill(rect(0, header - s(2.0), w, header), GREEN);

        // The section bar: where, and which item of how many.
        let top = header;
        c.fill(rect(0, top, w, top + bar), BAR);
        c.fill(rect(0, top, s(3.0), top + bar), GREEN);
        let pad = s(12.0);
        c.text(&view.section, rect(pad, top, w - pad, top + bar), GREEN, sub, DT_LEFT);
        let place = format!("{}/{}", view.selected + 1, view.count);
        c.text(&place, rect(pad, top, w - pad, top + bar), WHITE, sub, DT_RIGHT);

        // The items (scrolled so that the selected one shows).
        let first = view.selected.saturating_sub(VISIBLE - 1).min(view.count.saturating_sub(shown));
        for (k, r) in view.rows.iter().enumerate().skip(first).take(shown) {
            let y = top + bar + row * (k - first) as i32;
            let lit = k == view.selected;
            if lit {
                c.fill(rect(0, y, w, y + row), LIT);
            }
            let colour = match (lit, r.enabled) {
                (true, _) => DARK_TEXT,
                (false, true) => WHITE,
                (false, false) => DIM,
            };
            c.text(&r.label, rect(pad, y, w - pad, y + row), colour, label, DT_LEFT);
            let right_colour = if lit { DARK_TEXT } else { GREY };
            c.text(&r.right, rect(pad, y, w - pad, y + row), right_colour, small, DT_RIGHT);
        }

        // The footer and the line that says what the item does.
        let y = top + bar + row * shown as i32;
        c.text(&format!("SWAVE  \u{00b7}  {place}"), rect(0, y, w, y + foot), GREY, small, DT_CENTER);
        let y = y + foot;
        c.fill(rect(0, y, w, h), DESCRIPTION);
        c.fill(rect(0, y, w, y + s(1.0)), rgb(40, 40, 44));
        c.text(&view.description, rect(pad, y + s(7.0), w - pad, h - s(4.0)), WHITE, small, DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS);

        for f in [title, sub, label, small] {
            DeleteObject(f);
        }

        // GDI leaves alpha at 0: the whole panel at 94 %, premultiplied.
        const ALPHA: u32 = 240;
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (w * h) as usize);
        for p in pixels.iter_mut() {
            let (b, g, r) = (*p & 0xff, (*p >> 8) & 0xff, (*p >> 16) & 0xff);
            let m = |v: u32| v * ALPHA / 255;
            *p = m(b) | m(g) << 8 | m(r) << 16 | ALPHA << 24;
        }

        if let Some(path) = PREVIEW.lock().unwrap_or_else(|e| e.into_inner()).take() {
            write_bmp(&path, w, h, pixels);
        }
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        let (pos, size, origin) = (POINT { x: at.0, y: at.1 }, SIZE { cx: w, cy: h }, POINT { x: 0, y: 0 });
        UpdateLayeredWindow(hwnd, screen, &pos, &size, dc, &origin, 0, &blend, ULW_ALPHA);

        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
}
