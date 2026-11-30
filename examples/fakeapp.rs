//! Test helper for the end-to-end suite: opens one plain top-level window with the
//! title given as the first argument, prints its HWND on stdout, and runs until closed.
//! The tests copy this exe under other names (e.g. `Code.exe`) to fake different apps.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn main() -> windows::core::Result<()> {
    let title = std::env::args().nth(1).unwrap_or_else(|| "fakeapp".into());
    let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: w!("hopkey_fakeapp"),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("hopkey_fakeapp"),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            420,
            200,
            None,
            None,
            instance,
            None,
        )?;
        println!("{}", hwnd.0 as isize);
        use std::io::Write;
        let _ = std::io::stdout().flush();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
