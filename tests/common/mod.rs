//! Harness for end-to-end tests: runs the real hopkey.exe against fake app windows
//! on the live desktop. These tests steal focus and grab Alt+1..9, so they only run
//! when `HOPKEY_E2E=1` (set in CI). Locally: quit your own hopkey, then
//! `cargo build --example fakeapp; $env:HOPKEY_E2E=1; cargo test --test e2e -- --test-threads=1`.

#![allow(dead_code)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, InternalGetWindowText, IsWindow, PostMessageW, SetForegroundWindow,
    SetWindowTextW, ShowWindow, SW_MINIMIZE, WM_CLOSE, WM_HOTKEY,
};

pub const TIMEOUT: Duration = Duration::from_secs(10);

/// Desktop tests must not overlap: one focus, one keyboard.
static DESKTOP: Mutex<()> = Mutex::new(());

/// Returns None (test should return early) unless HOPKEY_E2E=1.
pub fn desktop() -> Option<MutexGuard<'static, ()>> {
    if std::env::var("HOPKEY_E2E").as_deref() != Ok("1") {
        eprintln!("skipping: set HOPKEY_E2E=1 to run desktop end-to-end tests");
        return None;
    }
    Some(DESKTOP.lock().unwrap_or_else(|e| e.into_inner()))
}

pub fn h(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

pub fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < TIMEOUT {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for: {what}");
}

/// Find the fakeapp example exe. Cargo builds examples during `cargo test`, but where
/// they land relative to the hopkey binary depends on the cargo version's build layout,
/// so walk up from the hopkey binary looking for `examples/fakeapp.exe`.
pub fn fakeapp_exe() -> PathBuf {
    let mut dir = Path::new(env!("CARGO_BIN_EXE_hopkey")).parent();
    while let Some(d) = dir {
        for profile in ["", "debug", "release"] {
            let p = d.join(profile).join("examples").join("fakeapp.exe");
            if p.exists() {
                return p;
            }
        }
        dir = d.parent();
    }
    panic!("examples/fakeapp.exe not found near {} (run `cargo build --example fakeapp`)", env!("CARGO_BIN_EXE_hopkey"));
}

fn temp_dir() -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "hopkey-e2e-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A fake app window in its own process.
pub struct Fake {
    child: Child,
    pub hwnd: HWND,
}

impl Fake {
    pub fn raw(&self) -> isize {
        self.hwnd.0 as isize
    }
    pub fn set_title(&self, title: &str) {
        let t: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        unsafe { SetWindowTextW(self.hwnd, PCWSTR(t.as_ptr())).unwrap() };
    }
    pub fn title(&self) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe { InternalGetWindowText(self.hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
    pub fn minimize(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
        }
    }
    pub fn close(mut self) {
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        let _ = self.child.wait();
        let hwnd = self.hwnd;
        wait_until("fake window destroyed", || unsafe { !IsWindow(hwnd).as_bool() });
    }
    pub fn is_foreground(&self) -> bool {
        unsafe { GetForegroundWindow() == self.hwnd }
    }
    /// Make this window the foreground window, as a user click would.
    pub fn focus(&self) {
        focus(self.hwnd);
        wait_until("fake window in foreground", || self.is_foreground());
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A running hopkey with its own config folder and test log.
pub struct Hopkey {
    child: Option<Child>,
    pub dir: PathBuf,
    pub main: HWND,
}

impl Hopkey {
    /// Start hopkey with an empty config folder.
    pub fn start() -> Self {
        Self::start_in(temp_dir())
    }

    /// Start hopkey with a pre-written `slots.json` (raw JSON of the `slots` map).
    pub fn start_with_slots(slots_json: &str) -> Self {
        Self::start_with(None, Some(slots_json))
    }

    /// Start hopkey with a pre-written `config.json` and/or `slots` map.
    pub fn start_with(config_json: Option<&str>, slots_json: Option<&str>) -> Self {
        Self::start_in(Self::prepare(config_json, slots_json))
    }

    /// Start hopkey expecting some hotkeys to fail registration (does not assert on them).
    pub fn start_allowing_hotkey_failures() -> Self {
        Self::launch(temp_dir(), false)
    }

    fn prepare(config_json: Option<&str>, slots_json: Option<&str>) -> PathBuf {
        let dir = temp_dir();
        let cfg = dir.join("hopkey");
        std::fs::create_dir_all(&cfg).unwrap();
        if let Some(c) = config_json {
            std::fs::write(cfg.join("config.json"), c).unwrap();
        }
        if let Some(s) = slots_json {
            std::fs::write(cfg.join("slots.json"), format!("{{\"slots\":{s}}}")).unwrap();
        }
        dir
    }

    fn start_in(dir: PathBuf) -> Self {
        Self::launch(dir, true)
    }

    fn launch(dir: PathBuf, strict_hotkeys: bool) -> Self {
        let log = dir.join("events.log");
        let child = Command::new(env!("CARGO_BIN_EXE_hopkey"))
            .env("APPDATA", &dir)
            .env("HOPKEY_TEST_LOG", &log)
            .spawn()
            .expect("start hopkey");
        let mut hk = Self { child: Some(child), dir, main: HWND::default() };
        wait_until("hopkey ready", || hk.events().iter().any(|e| e[0] == "ready"));
        let ready = hk.events().into_iter().find(|e| e[0] == "ready").unwrap();
        hk.main = h(ready[1].parse().unwrap());
        if strict_hotkeys {
            assert_eq!(ready.get(2).map(String::as_str).unwrap_or(""), "", "hotkeys failed to register");
        }
        hk
    }

    /// The `ready` event's list of hotkeys that failed to register.
    pub fn failed_hotkeys(&self) -> String {
        self.events().into_iter().find(|e| e[0] == "ready").and_then(|e| e.get(2).cloned()).unwrap_or_default()
    }

    pub fn toast_count(&self, title: &str) -> usize {
        self.toasts().iter().filter(|(t, _)| t == title).count()
    }

    /// Assert a toast does NOT appear within `ms` milliseconds.
    pub fn assert_no_toast(&self, title: &str, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
        assert_eq!(self.toast_count(title), 0, "unexpected toast '{title}': {:?}", self.toasts());
    }

    pub fn slot_list_is_open(&self) -> bool {
        let ev = self.events();
        let opened = ev.iter().filter(|e| e[0] == "slotlist_open").count();
        let closed = ev.iter().filter(|e| e[0] == "slotlist_closed").count();
        opened > closed
    }

    /// Latest slot list rows as `n|state|exe|title`, slots 1..9.
    pub fn slot_list_rows(&self) -> Vec<String> {
        self.events().into_iter().filter(|e| e[0] == "slotlist").last().map(|e| e[1..].to_vec()).unwrap_or_default()
    }

    /// Wait until slot `n`'s stored title equals `title` (titles are saved on a 2 s timer).
    pub fn wait_saved_title(&self, n: u8, title: &str) {
        wait_until(&format!("slot {n} saved title '{title}'"), || self.slots()[n.to_string()]["title"] == title);
    }

    /// Restart hopkey on the same config folder (simulates quitting and relaunching).
    pub fn restart(mut self) -> Self {
        self.stop();
        let dir = self.dir.clone();
        std::fs::remove_file(dir.join("events.log")).ok();
        std::mem::forget(self);
        Self::start_in(dir)
    }

    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Spawn a fake app window whose process is named `exe` (e.g. "Code.exe").
    pub fn fake(&self, exe: &str, title: &str) -> Fake {
        let src = fakeapp_exe();
        let dst = self.dir.join("apps").join(exe);
        if !dst.exists() {
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(&src, &dst).unwrap_or_else(|e| panic!("copy {src:?}: {e}"));
        }
        let mut child = Command::new(&dst).arg(title).stdout(Stdio::piped()).spawn().expect("start fakeapp");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let hwnd = h(line.trim().parse().expect("fakeapp hwnd"));
        Fake { child, hwnd }
    }

    /// Every logged event, split on tabs: `[kind, fields...]`.
    pub fn events(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.dir.join("events.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| l.split('\t').map(str::to_string).collect())
            .collect()
    }

    pub fn toasts(&self) -> Vec<(String, String)> {
        self.events()
            .into_iter()
            .filter(|e| e[0] == "toast")
            .map(|e| (e.get(1).cloned().unwrap_or_default(), e.get(2).cloned().unwrap_or_default()))
            .collect()
    }

    pub fn wait_toast(&self, title: &str) -> String {
        let mut body = String::new();
        wait_until(&format!("toast '{title}' (have {:?})", self.toasts()), || {
            match self.toasts().into_iter().find(|(t, _)| t == title) {
                Some((_, b)) => {
                    body = b;
                    true
                }
                None => false,
            }
        });
        body
    }

    pub fn clear_events(&self) {
        std::fs::write(self.dir.join("events.log"), "").ok();
    }

    pub fn slots(&self) -> serde_json::Value {
        std::fs::read_to_string(self.dir.join("hopkey").join("slots.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .map(|v| v["slots"].clone())
            .unwrap_or(serde_json::Value::Null)
    }

    /// Deliver a hotkey straight to hopkey's window (bypasses the keyboard).
    /// ids: 1..9 jump, 11..19 bind, 100 slot list.
    pub fn post_hotkey(&self, id: usize) {
        unsafe { PostMessageW(self.main, WM_HOTKEY, WPARAM(id), LPARAM(0)).unwrap() };
    }
}

impl Drop for Hopkey {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Type a real key chord, e.g. `chord(&[VK_MENU, VK_SHIFT], b'1')`.
pub fn chord(mods: &[VIRTUAL_KEY], ch: u8) {
    let mut inputs: Vec<INPUT> = mods.iter().map(|m| key(*m, false)).collect();
    inputs.push(key(VIRTUAL_KEY(ch as u16), false));
    inputs.push(key(VIRTUAL_KEY(ch as u16), true));
    inputs.extend(mods.iter().rev().map(|m| key(*m, true)));
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    std::thread::sleep(Duration::from_millis(100));
}

/// Press and release one key with no modifiers.
pub fn press(vk: VIRTUAL_KEY) {
    unsafe { SendInput(&[key(vk, false), key(vk, true)], std::mem::size_of::<INPUT>() as i32) };
    std::thread::sleep(Duration::from_millis(100));
}

pub fn foreground() -> HWND {
    unsafe { GetForegroundWindow() }
}

pub const ALT: &[VIRTUAL_KEY] = &[VK_MENU];
pub const ALT_SHIFT: &[VIRTUAL_KEY] = &[VK_MENU, VK_SHIFT];
pub const CTRL_ALT: &[VIRTUAL_KEY] = &[VK_CONTROL, VK_MENU];

/// Foreground a window from the test process. Holding a synthetic Alt while calling
/// SetForegroundWindow lifts the foreground lock (same trick AutoHotkey uses).
pub fn focus(hwnd: HWND) {
    unsafe {
        SendInput(&[key(VK_MENU, false)], std::mem::size_of::<INPUT>() as i32);
        let _ = SetForegroundWindow(hwnd);
        // Unassigned vk 0xE8 between Alt down/up so the Alt tap doesn't enter menu mode.
        let mask = VIRTUAL_KEY(0xE8);
        SendInput(&[key(mask, false), key(mask, true), key(VK_MENU, true)], std::mem::size_of::<INPUT>() as i32);
    }
}
