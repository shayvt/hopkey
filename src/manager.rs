//! The slot list: a borderless, custom-drawn popup (command-palette style) that
//! follows the Windows light/dark app theme and scales with monitor DPI.
//!
//! Keys: 1-9 jump, Up/Down/Home/End select, Enter jump, Del unbind, Esc close.
//! Mouse: hover highlights, click jumps. Closes when it loses focus.

use crate::app::{self, Row, SlotState};
use crate::config::{self, MOD_SHIFT};
use crate::testlog;
use crate::win;
use std::cell::RefCell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetColorizationColor, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::{
    DashStyleDash, FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
    GdipDrawEllipse, GdipDrawPath, GdipFillEllipse, GdipFillPath, GdipSetPenDashStyle, GdipSetPixelOffsetMode,
    GdipSetSmoothingMode, GdiplusStartup, GdiplusStartupInput, GpBrush, GpGraphics, PixelOffsetModeHalf,
    SmoothingModeAntiAlias, UnitPixel,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME,
    VK_NUMPAD1, VK_NUMPAD9, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("hopkey_manager");

// Layout, in device-independent pixels (scaled by DPI at draw time).
const WIDTH: i32 = 560;
const PAD: i32 = 8;
const HEADER_H: i32 = 48;
const ROW_H: i32 = 56;
const EMPTY_ROW_H: i32 = 36;
const FOOTER_H: i32 = 40;

const DWMWA_USE_IMMERSIVE_DARK_MODE: i32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: i32 = 33;
const DWMWA_BORDER_COLOR: i32 = 34;
const DWMWCP_ROUND: u32 = 2;
const CS_DROPSHADOW: u32 = 0x0002_0000;
const WM_MOUSELEAVE: u32 = 0x02A3;

struct Theme {
    dark: bool,
    bg: u32,
    text: u32,
    secondary: u32,
    muted: u32,
    hover: u32,
    selected: u32,
    border: u32,
    green: u32,
    accent: u32,
}

/// 0xRRGGBB → opaque GDI+ ARGB.
fn argb(c: u32) -> u32 {
    0xff00_0000 | (c & 0xff_ffff)
}

/// 0xRRGGBB → GDI COLORREF (0x00BBGGRR).
fn rgb(c: u32) -> COLORREF {
    COLORREF(((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff))
}

fn system_uses_dark_mode() -> bool {
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    err.is_ok() && value == 0
}

fn accent_color(dark: bool) -> u32 {
    let mut argb = 0u32;
    let mut opaque = BOOL(0);
    if unsafe { DwmGetColorizationColor(&mut argb, &mut opaque) }.is_ok() && argb != 0 {
        argb & 0xff_ffff
    } else if dark {
        0x60cdff
    } else {
        0x005fb8
    }
}

impl Theme {
    fn current() -> Self {
        let dark = system_uses_dark_mode();
        let accent = accent_color(dark);
        if dark {
            Theme {
                dark,
                bg: 0x2c2c2c,
                text: 0xffffff,
                secondary: 0xc8c8c8,
                muted: 0x9d9d9d,
                hover: 0x343434,
                selected: 0x404040,
                border: 0x454545,
                green: 0x6ccb5f,
                accent,
            }
        } else {
            Theme {
                dark,
                bg: 0xf9f9f9,
                text: 0x1a1a1a,
                secondary: 0x5c5c5c,
                muted: 0x8a8a8a,
                hover: 0xf0f0f0,
                selected: 0xe3e3e3,
                border: 0xdcdcdc,
                green: 0x0f7b0f,
                accent,
            }
        }
    }
    fn name(&self) -> &'static str {
        if self.dark {
            "dark"
        } else {
            "light"
        }
    }
}

struct RowView {
    row: Row,
    icon: isize,
    top: i32, // DIP, relative to window
    height: i32,
}

struct State {
    hwnd: isize,
    rows: Vec<RowView>,
    sel: usize,
    hover: Option<usize>,
    tracking: bool,
    theme: Theme,
    bind_label: String,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|c| c.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

pub fn register() {
    unsafe {
        // GDI+ for anti-aliased shapes; stays initialized for the process lifetime.
        let mut token = 0usize;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        GdiplusStartup(&mut token, &input, std::ptr::null_mut());
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: WNDCLASS_STYLES(CS_DROPSHADOW),
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

fn hwnd() -> Option<HWND> {
    with_state(|s| win::h(s.hwnd))
}

pub fn is_open() -> bool {
    hwnd().is_some()
}

pub fn toggle() {
    if is_open() {
        close();
    } else {
        open();
    }
}

pub fn close() {
    if let Some(h) = hwnd() {
        // Posted, not destroyed inline: we may be inside this window's own message handler.
        unsafe {
            let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

fn scale(v: i32, dpi: u32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

fn content_height(rows: &[RowView]) -> i32 {
    HEADER_H + rows.iter().map(|r| r.height).sum::<i32>() + PAD + FOOTER_H
}

fn open() {
    unsafe {
        // Center on the monitor under the cursor, upper third.
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let wa = mi.rcWork;
        let w = scale(WIDTH, dx);
        let x = wa.left + (wa.right - wa.left - w) / 2;
        let y = wa.top + (wa.bottom - wa.top) / 5;

        let instance = GetModuleHandleW(None).unwrap_or_default();
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CLASS,
            w!("hopkey slots"),
            WS_POPUP,
            x,
            y,
            w,
            scale(400, dx),
            None,
            None,
            instance,
            None,
        ) else {
            return;
        };
        let jump_mods = app::with(|a| a.jump_mods).unwrap_or(config::MOD_ALT);
        let theme = Theme::current();
        STATE.with(|c| {
            *c.borrow_mut() = Some(State {
                hwnd: win::raw(hwnd),
                rows: Vec::new(),
                sel: 0,
                hover: None,
                tracking: false,
                theme,
                bind_label: config::modifier_label(jump_mods | MOD_SHIFT),
            })
        });
        testlog::log("slotlist_open", &[&win::raw(hwnd).to_string()]);
        apply_theme(hwnd);
        refresh();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
    }
}

/// Push the current theme to DWM (dark frame, rounded corners, border color).
fn apply_theme(hwnd: HWND) {
    let Some((dark, border)) = with_state(|s| (s.theme.dark, s.theme.border)) else { return };
    unsafe {
        let dark_flag: BOOL = dark.into();
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(DWMWA_USE_IMMERSIVE_DARK_MODE),
            &dark_flag as *const _ as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(DWMWA_WINDOW_CORNER_PREFERENCE),
            &corner as *const _ as *const _,
            4,
        );
        let c = rgb(border);
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(DWMWA_BORDER_COLOR), &c as *const _ as *const _, 4);
    }
    let name = with_state(|s| s.theme.name()).unwrap_or("light");
    testlog::log("slotlist_theme", &[name]);
}

/// The window's small or big icon, without blocking on a hung app.
fn window_icon(hwnd: isize) -> isize {
    let h = win::h(hwnd);
    unsafe {
        for kind in [ICON_SMALL2, ICON_SMALL, ICON_BIG] {
            let mut result = 0usize;
            let ok = SendMessageTimeoutW(
                h,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                50,
                Some(&mut result),
            );
            if ok.0 != 0 && result != 0 {
                return result as isize;
            }
        }
        let class_icon = GetClassLongPtrW(h, GCLP_HICONSM);
        if class_icon != 0 {
            return class_icon as isize;
        }
        GetClassLongPtrW(h, GCLP_HICON) as isize
    }
}

pub fn refresh() {
    let Some(hwnd) = hwnd() else { return };
    let Some((rows, live)) = app::with(|a| {
        let rows = a.rows();
        let live: Vec<isize> = (1..=9u8).map(|n| a.live.get(&n).map(|l| l.hwnd).unwrap_or(0)).collect();
        (rows, live)
    }) else {
        return;
    };
    let logged: Vec<String> = rows.iter().map(|r| r.log_form()).collect();
    testlog::log("slotlist", &logged.iter().map(String::as_str).collect::<Vec<_>>());

    // Icons are fetched before taking the state borrow: WM_GETICON pumps messages.
    let icons: Vec<isize> = live.iter().map(|&h| if h != 0 { window_icon(h) } else { 0 }).collect();
    let mut top = HEADER_H;
    let views: Vec<RowView> = rows
        .into_iter()
        .zip(icons)
        .map(|(row, icon)| {
            let height = if row.state == SlotState::Empty { EMPTY_ROW_H } else { ROW_H };
            let v = RowView { row, icon, top, height };
            top += height;
            v
        })
        .collect();
    let total = content_height(&views);
    with_state(|s| s.rows = views);

    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let mut rc = RECT::default();
        let _ = GetWindowRect(hwnd, &mut rc);
        let _ = SetWindowPos(
            hwnd,
            None,
            rc.left,
            rc.top,
            scale(WIDTH, dpi),
            scale(total, dpi),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let _ = InvalidateRect(hwnd, None, false);
    }
    log_row_rects(hwnd);
}

/// For tests: each row's screen rectangle, so a test can click it.
fn log_row_rects(hwnd: HWND) {
    let Some(rects) = with_state(|s| s.rows.iter().map(|r| (r.row.n, r.top, r.height)).collect::<Vec<_>>()) else {
        return;
    };
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let mut origin = POINT::default();
        let _ = ClientToScreen(hwnd, &mut origin);
        for (n, top, h) in rects {
            let l = origin.x + scale(PAD, dpi);
            let t = origin.y + scale(top, dpi);
            let r = origin.x + scale(WIDTH - PAD, dpi);
            let b = origin.y + scale(top + h, dpi);
            testlog::log("slotlist_row", &[&n.to_string(), &l.to_string(), &t.to_string(), &r.to_string(), &b.to_string()]);
        }
    }
}

fn select(i: usize) {
    let changed = with_state(|s| {
        let i = i.min(8);
        let changed = s.sel != i;
        s.sel = i;
        changed
    })
    .unwrap_or(false);
    if changed {
        testlog::log("slotlist_select", &[&(i.min(8) + 1).to_string()]);
        if let Some(h) = hwnd() {
            unsafe {
                let _ = InvalidateRect(h, None, false);
            }
        }
    }
}

fn selected_slot() -> u8 {
    with_state(|s| s.sel as u8 + 1).unwrap_or(1)
}

fn jump(n: u8) {
    // `App::jump` closes this window before focusing the target.
    app::dispatch(|a| a.jump(n));
}

fn row_at(y_px: i32) -> Option<usize> {
    let h = hwnd()?;
    let dpi = unsafe { GetDpiForWindow(h) };
    with_state(|s| {
        s.rows.iter().position(|r| y_px >= scale(r.top, dpi) && y_px < scale(r.top + r.height, dpi))
    })
    .flatten()
}

// ---------- Drawing ----------

struct Fonts {
    title: HFONT,
    primary: HFONT,
    secondary: HFONT,
    badge: HFONT,
    /// Grayscale-smoothed: ClearType fringes badly on colored tiles.
    tile: HFONT,
    footer_key: HFONT,
}

fn font(px: i32, weight: i32, dpi: u32) -> HFONT {
    font_q(px, weight, dpi, CLEARTYPE_QUALITY)
}

fn font_q(px: i32, weight: i32, dpi: u32, quality: FONT_QUALITY) -> HFONT {
    let mut lf = LOGFONTW {
        lfHeight: -scale(px, dpi),
        lfWeight: weight,
        lfQuality: quality,
        ..Default::default()
    };
    let face: Vec<u16> = "Segoe UI".encode_utf16().collect();
    lf.lfFaceName[..face.len()].copy_from_slice(&face);
    unsafe { CreateFontIndirectW(&lf) }
}

impl Fonts {
    fn new(dpi: u32) -> Self {
        Fonts {
            title: font(15, 600, dpi),
            primary: font(14, 400, dpi),
            secondary: font(12, 400, dpi),
            badge: font(13, 600, dpi),
            tile: font_q(12, 600, dpi, ANTIALIASED_QUALITY),
            footer_key: font(12, 600, dpi),
        }
    }
    fn delete(self) {
        unsafe {
            for f in [self.title, self.primary, self.secondary, self.badge, self.tile, self.footer_key] {
                let _ = DeleteObject(f);
            }
        }
    }
}

struct Painter {
    hdc: HDC,
    dpi: u32,
    g: *mut GpGraphics,
}

impl Painter {
    fn s(&self, v: i32) -> i32 {
        scale(v, self.dpi)
    }
    fn rect(&self, l: i32, t: i32, r: i32, b: i32) -> RECT {
        RECT { left: self.s(l), top: self.s(t), right: self.s(r), bottom: self.s(b) }
    }
    /// Anti-aliased rounded rectangle (GDI+). `outline` = (color, dashed) draws a 1px border instead of a fill.
    fn round(&self, rc: RECT, radius: i32, fill: Option<u32>, outline: Option<(u32, bool)>) {
        unsafe {
            let inset = if outline.is_some() { 0.5 } else { 0.0 };
            let (x, y) = (rc.left as f32 + inset, rc.top as f32 + inset);
            let (w, h) = ((rc.right - rc.left) as f32 - 2.0 * inset, (rc.bottom - rc.top) as f32 - 2.0 * inset);
            let d = (self.s(radius) as f32 * 2.0).min(w).min(h);
            let mut path = std::ptr::null_mut();
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
            if let Some(c) = fill {
                let mut brush = std::ptr::null_mut();
                GdipCreateSolidFill(argb(c), &mut brush);
                GdipFillPath(self.g, brush as *mut GpBrush, path);
                GdipDeleteBrush(brush as *mut GpBrush);
            }
            if let Some((c, dashed)) = outline {
                let mut pen = std::ptr::null_mut();
                GdipCreatePen1(argb(c), self.s(1).max(1) as f32, UnitPixel, &mut pen);
                if dashed {
                    GdipSetPenDashStyle(pen, DashStyleDash);
                }
                GdipDrawPath(self.g, pen, path);
                GdipDeletePen(pen);
            }
            GdipDeletePath(path);
        }
    }
    /// Anti-aliased circle: filled, or a ring with the given color.
    fn ellipse(&self, rc: RECT, fill: Option<u32>, outline: Option<u32>) {
        unsafe {
            let (x, y) = (rc.left as f32, rc.top as f32);
            let (w, h) = ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
            if let Some(c) = fill {
                let mut brush = std::ptr::null_mut();
                GdipCreateSolidFill(argb(c), &mut brush);
                GdipFillEllipse(self.g, brush as *mut GpBrush, x, y, w, h);
                GdipDeleteBrush(brush as *mut GpBrush);
            }
            if let Some(c) = outline {
                let width = (self.s(3) as f32 / 2.0).max(1.5);
                let mut pen = std::ptr::null_mut();
                GdipCreatePen1(argb(c), width, UnitPixel, &mut pen);
                let i = width / 2.0;
                GdipDrawEllipse(self.g, pen, x + i, y + i, w - 2.0 * i, h - 2.0 * i);
                GdipDeletePen(pen);
            }
        }
    }    fn text(&self, s: &str, mut rc: RECT, color: u32, font: HFONT, flags: DRAW_TEXT_FORMAT) {
        let mut buf: Vec<u16> = s.encode_utf16().collect();
        if buf.is_empty() {
            return;
        }
        unsafe {
            let of = SelectObject(self.hdc, font);
            SetTextColor(self.hdc, rgb(color));
            DrawTextW(self.hdc, &mut buf, &mut rc, flags | DT_NOPREFIX | DT_SINGLELINE);
            SelectObject(self.hdc, of);
        }
    }
    /// Center short text (digits, capitals) on its visible ink, not its line box:
    /// vertically on the cap height, horizontally on the glyphs' black-box extents.
    fn glyphs_centered(&self, s: &str, rc: RECT, color: u32, font: HFONT) {
        let mut buf: Vec<u16> = s.encode_utf16().collect();
        if buf.is_empty() {
            return;
        }
        unsafe {
            let of = SelectObject(self.hdc, font);
            let mut tm = TEXTMETRICW::default();
            let _ = GetTextMetricsW(self.hdc, &mut tm);
            // Ink spans from the first glyph's A-space to the last glyph's B-box end.
            let mut ink_left = 0;
            let mut ink_right = 0;
            let mut pen = 0;
            for (i, ch) in buf.iter().enumerate() {
                let mut abc = [ABC::default()];
                if GetCharABCWidthsW(self.hdc, *ch as u32, *ch as u32, abc.as_mut_ptr()).as_bool() {
                    let a = abc[0];
                    if i == 0 {
                        ink_left = pen + a.abcA;
                    }
                    ink_right = pen + a.abcA + a.abcB as i32;
                    pen += a.abcA + a.abcB as i32 + a.abcC;
                }
            }
            // Exact vertical ink from glyph metrics: top/bottom relative to the cell top.
            let identity = MAT2 {
                eM11: FIXED { fract: 0, value: 1 },
                eM12: FIXED::default(),
                eM21: FIXED::default(),
                eM22: FIXED { fract: 0, value: 1 },
            };
            let (mut ink_top, mut ink_bottom) = (i32::MAX, i32::MIN);
            for ch in &buf {
                let mut gm = GLYPHMETRICS::default();
                let r = GetGlyphOutlineW(self.hdc, *ch as u32, GGO_METRICS, &mut gm, 0, None, &identity);
                if r != u32::MAX {
                    let top = tm.tmAscent - gm.gmptGlyphOrigin.y;
                    ink_top = ink_top.min(top);
                    ink_bottom = ink_bottom.max(top + gm.gmBlackBoxY as i32);
                }
            }
            if ink_top == i32::MAX {
                // Fallback: approximate cap height.
                ink_top = tm.tmInternalLeading;
                ink_bottom = tm.tmAscent;
            }
            let ink_w = ink_right - ink_left;
            let ink_h = ink_bottom - ink_top;
            let x = rc.left + (rc.right - rc.left - ink_w + 1) / 2 - ink_left;
            let y = rc.top + (rc.bottom - rc.top - ink_h + 1) / 2 - ink_top;
            SetTextColor(self.hdc, rgb(color));
            let _ = TextOutW(self.hdc, x, y, &buf);
            buf.clear();
            SelectObject(self.hdc, of);
        }
    }
    fn text_width(&self, s: &str, font: HFONT) -> i32 {
        let mut buf: Vec<u16> = s.encode_utf16().collect();
        let mut rc = RECT::default();
        unsafe {
            let of = SelectObject(self.hdc, font);
            DrawTextW(self.hdc, &mut buf, &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(self.hdc, of);
        }
        rc.right - rc.left
    }
}

/// A stable, pleasant tile color per app name (for apps without an icon).
fn tile_color(exe: &str) -> u32 {
    const PALETTE: [u32; 6] = [0x4f6bed, 0x2d8a6e, 0xc4314b, 0xb35c00, 0x8764b8, 0x0078a8];
    let h = exe.to_lowercase().bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    PALETTE[(h % PALETTE.len() as u32) as usize]
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let screen = BeginPaint(hwnd, &mut ps);
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let (w, h) = (client.right, client.bottom);
        // Double-buffer to avoid flicker.
        let hdc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w.max(1), h.max(1));
        let old_bmp = SelectObject(hdc, bmp);
        SetBkMode(hdc, TRANSPARENT);
        let dpi = GetDpiForWindow(hwnd);
        let mut g = std::ptr::null_mut();
        GdipCreateFromHDC(hdc, &mut g);
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
        let p = Painter { hdc, dpi, g };
        let fonts = Fonts::new(dpi);

        with_state(|s| draw(&p, &fonts, s, w, h));

        GdipDeleteGraphics(g);
        let _ = BitBlt(screen, 0, 0, w, h, hdc, 0, 0, SRCCOPY);
        SelectObject(hdc, old_bmp);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(hdc);
        fonts.delete();
        let _ = EndPaint(hwnd, &ps);
    }
}

fn draw(p: &Painter, f: &Fonts, s: &State, w_px: i32, h_px: i32) {
    let t = &s.theme;
    unsafe {
        let bg = CreateSolidBrush(rgb(t.bg));
        FillRect(p.hdc, &RECT { left: 0, top: 0, right: w_px, bottom: h_px }, bg);
        let _ = DeleteObject(bg);
    }
    let w = WIDTH;

    // Header.
    p.text("hopkey", p.rect(20, 0, w - 20, HEADER_H), t.text, f.title, DT_LEFT | DT_VCENTER);
    let bound = s.rows.iter().filter(|r| r.row.state != SlotState::Empty).count();
    p.text(&format!("{bound} of 9 bound"), p.rect(20, 0, w - 20, HEADER_H), t.muted, f.secondary, DT_RIGHT | DT_VCENTER);

    for (i, rv) in s.rows.iter().enumerate() {
        let r = &rv.row;
        let (top, bottom) = (rv.top, rv.top + rv.height);
        let (l, rr) = (PAD, w - PAD);
        let mid = top + rv.height / 2;
        if i == s.sel {
            p.round(p.rect(l, top + 2, rr, bottom - 2), 6, Some(t.selected), None);
            p.round(p.rect(l, mid - 8, l + 3, mid + 8), 3, Some(t.accent), None);
        } else if s.hover == Some(i) {
            p.round(p.rect(l, top + 2, rr, bottom - 2), 6, Some(t.hover), None);
        }

        // Slot number badge.
        let badge = p.rect(l + 12, mid - 13, l + 38, mid + 13);
        let n = r.n.to_string();
        if r.state == SlotState::Empty {
            p.round(badge, 6, None, Some((t.muted, true)));
            p.glyphs_centered(&n, badge, t.muted, f.badge);
            let hint = format!("Empty \u{b7} {}+{} to bind", s.bind_label, r.n);
            p.text(&hint, p.rect(l + 52, top, rr - 12, bottom), t.muted, f.secondary, DT_LEFT | DT_VCENTER);
            continue;
        }
        p.round(badge, 6, None, Some((t.muted, false)));
        p.glyphs_centered(&n, badge, t.text, f.badge);

        // App icon, or a colored letter tile when the window has none / is closed.
        let icon_rc = p.rect(l + 50, mid - 10, l + 70, mid + 10);
        let closed = r.state == SlotState::Closed;
        if rv.icon != 0 && !closed {
            unsafe {
                let _ = DrawIconEx(
                    p.hdc,
                    icon_rc.left,
                    icon_rc.top,
                    HICON(rv.icon as *mut _),
                    icon_rc.right - icon_rc.left,
                    icon_rc.bottom - icon_rc.top,
                    0,
                    None,
                    DI_NORMAL,
                );
            }
        } else {
            let color = if closed { t.muted } else { tile_color(&r.exe) };
            p.round(icon_rc, 5, Some(color), None);
            let letter: String = r.label.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            p.glyphs_centered(&letter, icon_rc, 0xffffff, f.tile);
        }

        // Two lines of text.
        let text_l = l + 82;
        let text_r = rr - 32;
        let (primary_color, secondary) = if closed {
            (t.secondary, format!("{} \u{b7} not open, waiting", r.exe))
        } else {
            (t.text, format!("{} \u{b7} {}", r.exe, r.title))
        };
        p.text(&r.label, p.rect(text_l, top + 8, text_r, mid + 1), primary_color, f.primary, DT_LEFT | DT_BOTTOM | DT_END_ELLIPSIS);
        p.text(&secondary, p.rect(text_l, mid + 2, text_r, bottom - 6), t.muted, f.secondary, DT_LEFT | DT_TOP | DT_END_ELLIPSIS);

        // State dot.
        let dot = p.rect(rr - 24, mid - 5, rr - 14, mid + 5);
        if closed {
            p.ellipse(dot, None, Some(t.muted));
        } else {
            p.ellipse(dot, Some(t.green), None);
        }
    }

    // Footer with key hints.
    let footer_top = content_height(&s.rows) - FOOTER_H;
    unsafe {
        let line = CreateSolidBrush(rgb(t.border));
        FillRect(p.hdc, &p.rect(0, footer_top, w, footer_top + 1), line);
        let _ = DeleteObject(line);
    }
    let mut x = p.s(20);
    for (key, label) in [("1\u{2013}9", "jump"), ("Enter", "jump"), ("Del", "unbind"), ("Esc", "close")] {
        let rc = |x: i32| RECT { left: x, top: p.s(footer_top), right: p.s(w), bottom: p.s(footer_top + FOOTER_H) };
        p.text(key, rc(x), t.secondary, f.footer_key, DT_LEFT | DT_VCENTER);
        x += p.text_width(key, f.footer_key) + p.s(5);
        p.text(label, rc(x), t.muted, f.secondary, DT_LEFT | DT_VCENTER);
        x += p.text_width(label, f.secondary) + p.s(18);
    }
}

// ---------- Window procedure ----------

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            if (wparam.0 & 0xffff) as u32 == WA_INACTIVE {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = (wparam.0 & 0xffff) as u16;
            let sel = with_state(|s| s.sel).unwrap_or(0);
            match vk {
                v if v == VK_DOWN.0 => select((sel + 1).min(8)),
                v if v == VK_UP.0 => select(sel.saturating_sub(1)),
                v if v == VK_HOME.0 => select(0),
                v if v == VK_END.0 => select(8),
                v if v == VK_RETURN.0 => jump(selected_slot()),
                v if v == VK_DELETE.0 => {
                    let n = selected_slot();
                    app::dispatch(|a| a.clear(n));
                }
                v if v == VK_ESCAPE.0 => {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                v if (0x31..=0x39).contains(&v) => jump((v - 0x30) as u8),
                v if (VK_NUMPAD1.0..=VK_NUMPAD9.0).contains(&v) => jump((v - VK_NUMPAD1.0 + 1) as u8),
                _ => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
            let hit = row_at(y);
            let need_track = with_state(|s| {
                let changed = s.hover != hit;
                s.hover = hit;
                let t = !s.tracking;
                s.tracking = true;
                (changed, t)
            });
            if let Some((changed, track)) = need_track {
                if track {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
                if changed {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_state(|s| {
                s.hover = None;
                s.tracking = false;
            });
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
            if let Some(i) = row_at(y) {
                select(i);
                testlog::log("slotlist_click", &[&(i + 1).to_string()]);
                jump(i as u8 + 1);
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            // Windows broadcasts "ImmersiveColorSet" when the light/dark app theme changes.
            let changed = !PCWSTR(lparam.0 as *const u16).is_null()
                && PCWSTR(lparam.0 as *const u16).to_string().map(|s| s == "ImmersiveColorSet").unwrap_or(false);
            if changed {
                with_state(|s| s.theme = Theme::current());
                apply_theme(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let suggested = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            refresh();
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            STATE.with(|c| {
                if let Ok(mut g) = c.try_borrow_mut() {
                    *g = None;
                }
            });
            testlog::log("slotlist_closed", &[]);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
