//! Slot state and the rules from the README spec.
//!
//! Handlers never call into other windows or the shell directly; they queue side
//! effects in `App::fx`, which `dispatch` runs after the state borrow is released.
//! That keeps re-entrant messages (Win32 pumps sent messages while we wait on
//! other processes) from hitting a borrowed `RefCell`.

use crate::config::{self, SavedSlot, Settings, MOD_ALT, MOD_SHIFT, MOD_WIN};
use crate::matcher;
use crate::win;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use windows::Win32::Foundation::HWND;

pub enum Fx {
    Toast(String, String),
    Focus(isize),
    ToggleManager,
    CloseManager,
    RefreshManager,
}

pub struct Live {
    pub hwnd: isize,
    pub pid: u32,
}

pub struct App {
    pub settings: Settings,
    pub jump_mods: u32,
    pub slots: BTreeMap<u8, SavedSlot>,
    pub live: BTreeMap<u8, Live>,
    /// Windows we already told the user about (slot taken), so we toast once each.
    notified: HashSet<isize>,
    dirty: bool,
    pub fx: Vec<Fx>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub fn install(app: App) {
    APP.with(|c| *c.borrow_mut() = Some(app));
}

pub fn take() -> Option<App> {
    APP.with(|c| c.borrow_mut().take())
}

/// Run `f` against the app state, then perform its queued effects.
/// Returns false if the state is busy (re-entrant call); the caller should retry later.
pub fn dispatch(f: impl FnOnce(&mut App)) -> bool {
    let fx = APP.with(|c| {
        let mut guard = c.try_borrow_mut().ok()?;
        let app = guard.as_mut()?;
        f(app);
        Some((std::mem::take(&mut app.fx), app.jump_mods))
    });
    match fx {
        None => false,
        Some((fx, mods)) => {
            crate::run_fx(fx, mods & (MOD_ALT | MOD_WIN) != 0);
            true
        }
    }
}

/// Direct access without running effects, for building UI text.
pub fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|c| c.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

impl App {
    pub fn new(settings: Settings, jump_mods: u32) -> Self {
        Self {
            settings,
            jump_mods,
            slots: config::load_slots(),
            live: BTreeMap::new(),
            notified: HashSet::new(),
            dirty: false,
            fx: Vec::new(),
        }
    }

    pub fn toast(&mut self, title: impl Into<String>, body: impl Into<String>) {
        self.fx.push(Fx::Toast(title.into(), body.into()));
    }

    fn bind_label(&self) -> String {
        config::modifier_label(self.jump_mods | MOD_SHIFT)
    }

    /// Short human description of a slot: `Code.exe · hopkey`.
    pub fn describe(&self, n: u8) -> String {
        match self.slots.get(&n) {
            None => "empty".into(),
            Some(s) => {
                let key = s.title_match.clone().unwrap_or_else(|| matcher::title_key(&s.title));
                if key.is_empty() || self.settings.is_process_only(&s.exe) {
                    s.exe.clone()
                } else {
                    format!("{} \u{b7} {}", s.exe, win::truncate(&key, 40))
                }
            }
        }
    }

    /// The slot's live window, dropping the binding if the window is gone.
    pub fn live_hwnd(&mut self, n: u8) -> Option<isize> {
        let l = self.live.get(&n)?;
        if win::is_alive(win::h(l.hwnd), l.pid) {
            Some(l.hwnd)
        } else {
            self.live.remove(&n);
            None
        }
    }

    pub fn slot_of(&mut self, hwnd: isize) -> Option<u8> {
        let n = self.live.iter().find(|(_, l)| l.hwnd == hwnd).map(|(n, _)| *n)?;
        self.live_hwnd(n).map(|_| n)
    }

    pub fn jump(&mut self, n: u8) {
        if !self.slots.contains_key(&n) {
            let hint = format!("Press {}+{n} to bind the focused window.", self.bind_label());
            self.toast(format!("Slot {n} is empty"), hint);
            return;
        }
        match self.live_hwnd(n) {
            Some(h) => {
                self.fx.push(Fx::CloseManager);
                self.fx.push(Fx::Focus(h));
            }
            None => {
                let what = self.describe(n);
                self.toast(format!("Slot {n} isn't open"), format!("Waiting for {what}"));
            }
        }
    }

    pub fn bind(&mut self, n: u8, hwnd: HWND) {
        let root = win::root(hwnd);
        if !win::is_bindable(root) {
            self.toast("Nothing to bind", "Focus a window first.");
            return;
        }
        let Some(info) = win::info(root) else {
            self.toast("Can't bind this window", "hopkey couldn't read its process.");
            return;
        };
        let r = win::raw(root);
        if let Some(old) = self.slot_of(r) {
            if old == n {
                let what = self.describe(n);
                self.toast(format!("Already in slot {n}"), what);
                return;
            }
            self.live.remove(&old);
            self.slots.remove(&old);
        }
        self.slots.insert(n, SavedSlot { exe: info.exe, title: info.title, title_match: None });
        self.live.insert(n, Live { hwnd: r, pid: info.pid });
        self.notified.remove(&r);
        self.save_now();
        let what = self.describe(n);
        self.toast(format!("Bound to slot {n}"), what);
        self.fx.push(Fx::RefreshManager);
    }

    pub fn clear(&mut self, n: u8) {
        if self.slots.remove(&n).is_some() {
            if let Some(l) = self.live.remove(&n) {
                self.notified.remove(&l.hwnd);
            }
            self.save_now();
            self.fx.push(Fx::RefreshManager);
        }
    }

    pub fn on_destroy(&mut self, hwnd: isize) {
        self.notified.remove(&hwnd);
        let gone: Vec<u8> = self.live.iter().filter(|(_, l)| l.hwnd == hwnd).map(|(n, _)| *n).collect();
        for n in gone {
            self.live.remove(&n);
            self.fx.push(Fx::RefreshManager);
        }
    }

    /// A window was shown or renamed.
    pub fn on_window_event(&mut self, hwnd: isize, renamed: bool) {
        if let Some(n) = self.slot_of(hwnd) {
            if renamed {
                let t = win::title(win::h(hwnd));
                if let Some(s) = self.slots.get_mut(&n) {
                    if !t.is_empty() && s.title != t {
                        s.title = t;
                        self.dirty = true;
                        self.fx.push(Fx::RefreshManager);
                    }
                }
            }
            return;
        }
        let w = win::h(hwnd);
        if !win::is_candidate(w) {
            return;
        }
        if let Some(info) = win::info(w) {
            if let Some(n) = self.try_attach(hwnd, &info, true) {
                let what = self.describe(n);
                self.toast(format!("Restored slot {n}"), what);
            }
        }
    }

    /// Attach a newly seen window to the first free matching slot.
    /// Toasts (once per window) when every matching slot is taken.
    fn try_attach(&mut self, hwnd: isize, info: &win::WinInfo, notify_conflict: bool) -> Option<u8> {
        let matching: Vec<u8> = self
            .slots
            .iter()
            .filter(|(_, s)| {
                matcher::matches(
                    &s.exe,
                    &s.title,
                    s.title_match.as_deref(),
                    self.settings.is_process_only(&s.exe),
                    &info.exe,
                    &info.title,
                )
            })
            .map(|(n, _)| *n)
            .collect();
        if matching.is_empty() {
            return None;
        }
        if let Some(n) = matching.iter().copied().find(|n| self.live_hwnd(*n).is_none()) {
            self.live.insert(n, Live { hwnd, pid: info.pid });
            if let Some(s) = self.slots.get_mut(&n) {
                if s.title != info.title {
                    s.title = info.title.clone();
                    self.dirty = true;
                }
            }
            self.notified.remove(&hwnd);
            self.fx.push(Fx::RefreshManager);
            return Some(n);
        }
        if notify_conflict && self.notified.insert(hwnd) {
            let n = matching[0];
            self.toast(
                format!("Slot {n} is already taken"),
                format!("{} \u{b7} {} was left unbound", info.exe, win::truncate(&info.title, 50)),
            );
        }
        None
    }

    /// Initial pass over existing windows. Shows one summary toast.
    pub fn scan(&mut self) {
        let mut restored = Vec::new();
        for w in win::top_level_windows() {
            let r = win::raw(w);
            if self.slot_of(r).is_some() || !win::is_candidate(w) {
                continue;
            }
            if let Some(info) = win::info(w) {
                if let Some(n) = self.try_attach(r, &info, false) {
                    restored.push(n);
                }
            }
        }
        let missing = self.slots.len().saturating_sub(self.live.len());
        if !self.slots.is_empty() {
            restored.sort();
            let list: Vec<String> = restored.iter().map(|n| n.to_string()).collect();
            let body = if list.is_empty() {
                format!("No saved windows are open yet ({missing} waiting).")
            } else if missing == 0 {
                format!("Restored slots {}.", list.join(", "))
            } else {
                format!("Restored slots {}; {missing} waiting.", list.join(", "))
            };
            self.toast("hopkey is running", body);
        } else {
            let hint = format!("Press {}+1..9 to bind the focused window.", self.bind_label());
            self.toast("hopkey is running", hint);
        }
    }

    fn save_now(&mut self) {
        self.dirty = false;
        if let Err(e) = config::save_slots(&self.slots) {
            self.toast("Couldn't save slots", e.to_string());
        }
    }

    pub fn save_if_dirty(&mut self) {
        if self.dirty {
            self.save_now();
        }
    }

    /// Display name for a slot: the title key, or the app name for process-only apps.
    fn label(&self, s: &SavedSlot) -> String {
        let key = s.title_match.clone().unwrap_or_else(|| matcher::title_key(&s.title));
        if key.is_empty() || self.settings.is_process_only(&s.exe) {
            s.exe.trim_end_matches(".exe").trim_end_matches(".EXE").to_string()
        } else {
            key
        }
    }

    /// Rows for the slot list window, one per slot 1..9.
    pub fn rows(&mut self) -> Vec<Row> {
        (1..=9u8)
            .map(|n| {
                let state = if !self.slots.contains_key(&n) {
                    SlotState::Empty
                } else if self.live_hwnd(n).is_some() {
                    SlotState::Open
                } else {
                    SlotState::Closed
                };
                let s = self.slots.get(&n);
                let label = s.map(|s| self.label(s)).unwrap_or_default();
                Row {
                    n,
                    state,
                    label,
                    exe: s.map(|s| s.exe.clone()).unwrap_or_default(),
                    title: s.map(|s| s.title.clone()).unwrap_or_default(),
                }
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SlotState {
    Empty,
    Open,
    Closed,
}

impl SlotState {
    pub fn as_str(self) -> &'static str {
        match self {
            SlotState::Empty => "empty",
            SlotState::Open => "open",
            SlotState::Closed => "closed",
        }
    }
}

/// One slot as shown in the slot list.
#[derive(Clone, Debug)]
pub struct Row {
    pub n: u8,
    pub state: SlotState,
    /// Short name to show for the slot: its title key, or the app name.
    pub label: String,
    pub exe: String,
    pub title: String,
}

impl Row {
    /// Stable machine-readable form for the test log: `n|state|exe|title`.
    pub fn log_form(&self) -> String {
        format!("{}|{}|{}|{}", self.n, self.state.as_str(), self.exe, self.title)
    }
}
