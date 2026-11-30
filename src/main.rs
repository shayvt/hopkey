#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod manager;
mod matcher;
mod testlog;
mod tray;
mod win;

use app::{App, Fx};
use config::{MOD_SHIFT, MOD_ALT};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_WINEVENT: u32 = WM_APP + 2;

const EVENT_OBJECT_DESTROY: u32 = 0x8001;
const EVENT_OBJECT_SHOW: u32 = 0x8002;
const EVENT_OBJECT_NAMECHANGE: u32 = 0x800C;
const WINEVENT_OUTOFCONTEXT: u32 = 0x0;
const WINEVENT_SKIPOWNPROCESS: u32 = 0x2;

const HK_BIND_BASE: i32 = 10;
const HK_MANAGER: i32 = 100;
const TIMER_SAVE: usize = 1;

static MAIN: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn main_hwnd() -> HWND {
    win::h(MAIN.load(Ordering::Relaxed))
}

fn main() {
    if let Err(e) = run() {
        win::error_box(&format!("hopkey failed to start: {e}"));
    }
}

fn run() -> windows::core::Result<()> {
    unsafe {
        // Crisp text and correct sizes on high-DPI and mixed-DPI setups.
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        // One instance per config folder, so an isolated test instance can run beside yours.
        let dir = config::dir().to_string_lossy().to_lowercase().replace(['\\', '/', ':'], "_");
        let name = win::wide(&format!("Local\\hopkey-{dir}"));
        let _mutex = CreateMutexW(None, true, windows::core::PCWSTR(name.as_ptr()))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            win::error_box("hopkey is already running (see the tray).");
            return Ok(());
        }

        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: w!("hopkey_main"),
            ..Default::default()
        };
        RegisterClassW(&wc);
        manager::register();
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);

        // A hidden top-level window (not message-only, so it receives TaskbarCreated).
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("hopkey_main"),
            w!("hopkey"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            instance,
            None,
        )?;
        MAIN.store(win::raw(hwnd), Ordering::Relaxed);
        tray::add(hwnd);

        let (settings, warning) = config::load_settings();
        let (jump_mods, mod_warning) = match config::parse_modifier(&settings.modifier) {
            Ok(m) => (m, None),
            Err(e) => (MOD_ALT, Some(format!("Bad modifier \"{}\": {e}. Using Alt.", settings.modifier))),
        };
        app::install(App::new(settings, jump_mods));

        let failed = register_hotkeys(hwnd, jump_mods);

        let hooks = [
            SetWinEventHook(EVENT_OBJECT_DESTROY, EVENT_OBJECT_SHOW, None, Some(win_event), 0, 0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS),
            SetWinEventHook(EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE, None, Some(win_event), 0, 0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS),
        ];
        SetTimer(hwnd, TIMER_SAVE, 2000, None);

        app::dispatch(|a| {
            for w in [warning, mod_warning].into_iter().flatten() {
                a.toast("hopkey settings", w);
            }
            if !failed.is_empty() {
                a.toast("Some hotkeys are taken", format!("Couldn't register {}", failed.join(", ")));
            }
            a.scan();
        });
        testlog::log("ready", &[&win::raw(hwnd).to_string(), &failed.join(",")]);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        for hk in hooks {
            let _ = UnhookWinEvent(hk);
        }
        for id in (1..=9).chain((1..=9).map(|n| HK_BIND_BASE + n)).chain([HK_MANAGER]) {
            let _ = UnregisterHotKey(hwnd, id);
        }
        if let Some(mut a) = app::take() {
            a.save_if_dirty();
        }
        tray::remove(hwnd);
    }
    Ok(())
}

/// Register Mod+1..9, Mod+Shift+1..9 and Mod+Shift+0. Returns labels of combos that failed.
fn register_hotkeys(hwnd: HWND, jump: u32) -> Vec<String> {
    let bind = jump | MOD_SHIFT;
    let mut failed = Vec::new();
    let mut reg = |id: i32, mods: u32, key: u32| {
        let ok = unsafe { RegisterHotKey(hwnd, id, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, key) }.is_ok();
        if !ok {
            failed.push(format!("{}+{}", config::modifier_label(mods), key - 0x30));
        }
    };
    for n in 1..=9u32 {
        reg(n as i32, jump, 0x30 + n);
        reg(HK_BIND_BASE + n as i32, bind, 0x30 + n);
    }
    reg(HK_MANAGER, bind, 0x30);
    failed
}

/// Run effects queued by `App` handlers, outside the state borrow.
pub fn run_fx(fx: Vec<Fx>, mask_key: bool) {
    for f in fx {
        match f {
            Fx::Toast(t, b) => {
                testlog::log("toast", &[&t, &b]);
                tray::toast(main_hwnd(), &t, &b);
            }
            Fx::Focus(h) => {
                let ok = win::focus(win::h(h), mask_key);
                testlog::log("focus", &[&h.to_string(), if ok { "ok" } else { "failed" }]);
            }
            Fx::ToggleManager => manager::toggle(),
            Fx::CloseManager => manager::close(),
            Fx::RefreshManager => manager::refresh(),
        }
    }
}

unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // Only whole windows (OBJID_WINDOW, CHILDID_SELF). Defer the work to the message loop.
    if hwnd.0.is_null() || id_object != 0 || id_child != 0 {
        return;
    }
    let _ = PostMessageW(main_hwnd(), WM_APP_WINEVENT, WPARAM(event as usize), LPARAM(win::raw(hwnd)));
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let handled = match msg {
        WM_HOTKEY => {
            let id = wparam.0 as i32;
            app::dispatch(|a| match id {
                1..=9 => a.jump(id as u8),
                HK_MANAGER => a.fx.push(Fx::ToggleManager),
                _ if (HK_BIND_BASE + 1..=HK_BIND_BASE + 9).contains(&id) => {
                    a.bind((id - HK_BIND_BASE) as u8, GetForegroundWindow())
                }
                _ => {}
            })
        }
        WM_APP_WINEVENT => {
            let target = lparam.0;
            match wparam.0 as u32 {
                EVENT_OBJECT_DESTROY => app::dispatch(|a| a.on_destroy(target)),
                EVENT_OBJECT_SHOW => app::dispatch(|a| a.on_window_event(target, false)),
                EVENT_OBJECT_NAMECHANGE => app::dispatch(|a| a.on_window_event(target, true)),
                _ => true,
            }
        }
        WM_APP_TRAY => {
            match (lparam.0 & 0xffff) as u32 {
                WM_LBUTTONUP => manager::toggle(),
                WM_RBUTTONUP => tray::show_menu(hwnd),
                _ => {}
            }
            true
        }
        WM_COMMAND => {
            match wparam.0 & 0xffff {
                tray::MENU_SLOTS => manager::toggle(),
                tray::MENU_CONFIG => tray::open_config_folder(),
                tray::MENU_QUIT => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            true
        }
        WM_TIMER if wparam.0 == TIMER_SAVE => app::dispatch(|a| a.save_if_dirty()),
        WM_DESTROY => {
            PostQuitMessage(0);
            true
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            tray::add(hwnd);
            true
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    };
    if !handled {
        // State was busy (re-entrant delivery): try again from the queue.
        let _ = PostMessageW(hwnd, msg, wparam, lparam);
    }
    LRESULT(0)
}
