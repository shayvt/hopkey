//! Thin wrappers over Win32 window/process calls.

use std::ffi::c_void;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, OpenProcess,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn h(raw: isize) -> HWND {
    HWND(raw as *mut c_void)
}

pub fn raw(hwnd: HWND) -> isize {
    hwnd.0 as isize
}

/// Window title without sending WM_GETTEXT (never blocks on a hung window).
pub fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { InternalGetWindowText(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

pub fn exe_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(handle);
        ok.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_string)
    }
}

pub struct WinInfo {
    pub exe: String,
    pub title: String,
    pub pid: u32,
}

pub fn info(hwnd: HWND) -> Option<WinInfo> {
    let pid = pid(hwnd);
    if pid == 0 {
        return None;
    }
    Some(WinInfo { exe: exe_name(pid)?, title: title(hwnd), pid })
}

pub fn is_alive(hwnd: HWND, expected_pid: u32) -> bool {
    let exists = unsafe { IsWindow(hwnd).as_bool() };
    exists && pid(hwnd) == expected_pid
}

pub fn root(hwnd: HWND) -> HWND {
    let r = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if r.0.is_null() {
        hwnd
    } else {
        r
    }
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn is_own(hwnd: HWND) -> bool {
    pid(hwnd) == unsafe { GetCurrentProcessId() }
}

/// Something the user could reasonably bind: a real top-level window that isn't the desktop or taskbar.
pub fn is_bindable(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || is_own(hwnd) {
        return false;
    }
    !matches!(
        class_name(hwnd).as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

/// An "app window" as Alt+Tab would show it. Used for automatic re-attachment.
pub fn is_candidate(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || root(hwnd) != hwnd || !is_bindable(hwnd) {
            return false;
        }
        let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
        if !owner.0.is_null() {
            return false;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOOLWINDOW.0 != 0 {
            return false;
        }
    }
    !title(hwnd).is_empty()
}

pub fn top_level_windows() -> Vec<HWND> {
    unsafe extern "system" fn cb(hwnd: HWND, lparam: windows::Win32::Foundation::LPARAM) -> windows::Win32::Foundation::BOOL {
        let v = &mut *(lparam.0 as *mut Vec<HWND>);
        v.push(hwnd);
        true.into()
    }
    let mut v: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), windows::Win32::Foundation::LPARAM(&mut v as *mut _ as isize));
    }
    v
}

fn send_mask_key() {
    // vk 0xE8 is unassigned: tapping it stops a lone Alt/Win release from opening a menu / Start.
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0xE8), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    };
    let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
}

/// Restore and focus a window, working around the foreground lock.
pub fn focus(hwnd: HWND, mask_key: bool) -> bool {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let mut ok = SetForegroundWindow(hwnd).as_bool();
        if !ok {
            let fg = GetForegroundWindow();
            let fg_thread = GetWindowThreadProcessId(fg, None);
            let me = GetCurrentThreadId();
            let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
            let _ = BringWindowToTop(hwnd);
            ok = SetForegroundWindow(hwnd).as_bool();
            if attached {
                let _ = AttachThreadInput(me, fg_thread, false);
            }
        }
        if mask_key {
            send_mask_key();
        }
        ok
    }
}

pub fn error_box(msg: &str) {
    let text = wide(msg);
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), windows::core::w!("hopkey"), MB_OK | MB_ICONERROR);
    }
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('\u{2026}');
        t
    }
}
