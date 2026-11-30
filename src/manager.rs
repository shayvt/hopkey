//! The slot list: a small popup with a listbox of slots 1..9.

use crate::app;
use crate::win;
use std::cell::Cell;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_DELETE, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: windows::core::PCWSTR = w!("hopkey_manager");
const LIST_ID: usize = 1;

// Listbox styles / messages (plain values to avoid typed-constant churn across crate versions).
const LBS_NOTIFY: u32 = 0x1;
const LBS_USETABSTOPS: u32 = 0x80;
const LBS_NOINTEGRALHEIGHT: u32 = 0x100;
const LBS_WANTKEYBOARDINPUT: u32 = 0x400;
const LB_ADDSTRING: u32 = 0x180;
const LB_RESETCONTENT: u32 = 0x184;
const LB_SETCURSEL: u32 = 0x186;
const LB_GETCURSEL: u32 = 0x188;
const LB_SETTABSTOPS: u32 = 0x192;
const LBN_DBLCLK: u32 = 2;

thread_local! {
    static WND: Cell<isize> = const { Cell::new(0) };
    static LIST: Cell<isize> = const { Cell::new(0) };
}

pub fn register() {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH((windows::Win32::Graphics::Gdi::COLOR_WINDOW.0 + 1) as usize as *mut _),
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

pub fn is_open() -> bool {
    WND.with(|c| c.get()) != 0
}

pub fn toggle() {
    if is_open() {
        close();
    } else {
        open();
    }
}

pub fn close() {
    let h = WND.with(|c| c.get());
    if h != 0 {
        // Posted, not destroyed inline: we may be inside this window's own message handler.
        unsafe {
            let _ = PostMessageW(win::h(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

fn open() {
    unsafe {
        let (w, hgt) = (640, 260);
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - hgt) / 3;
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CLASS,
            w!("hopkey \u{2014} Enter jump \u{b7} 1-9 jump \u{b7} Del clear \u{b7} Esc close"),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            w,
            hgt,
            None,
            None,
            instance,
            None,
        ) else {
            return;
        };
        WND.with(|c| c.set(win::raw(hwnd)));
        crate::testlog::log("slotlist_open", &[]);
        let list = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("LISTBOX"),
            None,
            WINDOW_STYLE(
                WS_CHILD.0
                    | WS_VISIBLE.0
                    | WS_VSCROLL.0
                    | LBS_NOTIFY
                    | LBS_USETABSTOPS
                    | LBS_NOINTEGRALHEIGHT
                    | LBS_WANTKEYBOARDINPUT,
            ),
            0,
            0,
            10,
            10,
            hwnd,
            HMENU(LIST_ID as *mut _),
            instance,
            None,
        )
        .unwrap_or_default();
        LIST.with(|c| c.set(win::raw(list)));
        let font = GetStockObject(DEFAULT_GUI_FONT);
        SendMessageW(list, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        // Tab stops in dialog units: exe column, state column, title column.
        let stops: [i32; 3] = [14, 100, 140];
        SendMessageW(list, LB_SETTABSTOPS, WPARAM(stops.len()), LPARAM(stops.as_ptr() as isize));
        layout(hwnd);
        refresh();
        SendMessageW(list, LB_SETCURSEL, WPARAM(0), LPARAM(0));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(list);
    }
}

fn layout(hwnd: HWND) {
    let list = LIST.with(|c| c.get());
    if list == 0 {
        return;
    }
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
        let _ = MoveWindow(win::h(list), 0, 0, rc.right, rc.bottom, true);
    }
}

pub fn refresh() {
    let list = LIST.with(|c| c.get());
    if list == 0 {
        return;
    }
    let Some(rows) = app::with(|a| a.rows()) else { return };
    let list = win::h(list);
    unsafe {
        let sel = SendMessageW(list, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
        SendMessageW(list, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
        let logged: Vec<String> = rows.iter().map(|r| r.log_form()).collect();
        crate::testlog::log("slotlist", &logged.iter().map(String::as_str).collect::<Vec<_>>());
        for r in rows {
            let exe = if r.exe.is_empty() { "\u{2014}".to_string() } else { r.exe.clone() };
            let state = if r.state == app::SlotState::Empty { "" } else { r.state.as_str() };
            let text = win::wide(&format!("{}\t{exe}\t{state}\t{}", r.n, win::truncate(&r.title, 70)));
            SendMessageW(list, LB_ADDSTRING, WPARAM(0), LPARAM(text.as_ptr() as isize));
        }
        SendMessageW(list, LB_SETCURSEL, WPARAM(sel.max(0) as usize), LPARAM(0));
    }
}

fn selected_slot() -> Option<u8> {
    let list = LIST.with(|c| c.get());
    let sel = unsafe { SendMessageW(win::h(list), LB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
    (0..9).contains(&sel).then(|| sel as u8 + 1)
}

fn jump(n: u8) {
    // `App::jump` closes this window before focusing the target.
    app::dispatch(|a| a.jump(n));
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            layout(hwnd);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xffff) as u32 == WA_INACTIVE {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_VKEYTOITEM => {
            let vk = (wparam.0 & 0xffff) as u16;
            match vk {
                v if v == VK_RETURN.0 => {
                    if let Some(n) = selected_slot() {
                        jump(n);
                    }
                    LRESULT(-2)
                }
                v if v == VK_DELETE.0 => {
                    if let Some(n) = selected_slot() {
                        app::dispatch(|a| a.clear(n));
                    }
                    LRESULT(-2)
                }
                v if v == VK_ESCAPE.0 => {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    LRESULT(-2)
                }
                v if (0x31..=0x39).contains(&v) => {
                    jump((v - 0x30) as u8);
                    LRESULT(-2)
                }
                _ => LRESULT(-1),
            }
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xffff;
            let code = ((wparam.0 >> 16) & 0xffff) as u32;
            if id == LIST_ID && code == LBN_DBLCLK {
                if let Some(n) = selected_slot() {
                    jump(n);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            WND.with(|c| c.set(0));
            crate::testlog::log("slotlist_closed", &[]);
            LIST.with(|c| c.set(0));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
