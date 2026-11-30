//! Settings (`config.json`, user-owned) and slot state (`slots.json`, app-owned).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    #[serde(default = "default_modifier")]
    pub modifier: String,
    #[serde(default = "default_process_only")]
    pub process_only: Vec<String>,
}

fn default_modifier() -> String {
    "alt".into()
}

fn default_process_only() -> Vec<String> {
    ["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

impl Default for Settings {
    fn default() -> Self {
        Self { modifier: default_modifier(), process_only: default_process_only() }
    }
}

impl Settings {
    pub fn is_process_only(&self, exe: &str) -> bool {
        self.process_only.iter().any(|p| p.eq_ignore_ascii_case(exe))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SavedSlot {
    pub exe: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_match: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct SlotFile {
    #[serde(default)]
    slots: BTreeMap<u8, SavedSlot>,
}

pub fn dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("hopkey")
}

/// Load settings, creating the file with defaults if missing. Returns a warning on parse errors.
pub fn load_settings() -> (Settings, Option<String>) {
    let path = dir().join("config.json");
    match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(s) => (s, None),
            Err(e) => (Settings::default(), Some(format!("config.json is invalid ({e}); using defaults"))),
        },
        Err(_) => {
            let s = Settings::default();
            let _ = fs::create_dir_all(dir());
            let _ = fs::write(&path, serde_json::to_string_pretty(&s).unwrap_or_default());
            (s, None)
        }
    }
}

pub fn load_slots() -> BTreeMap<u8, SavedSlot> {
    fs::read_to_string(dir().join("slots.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<SlotFile>(&t).ok())
        .map(|f| f.slots.into_iter().filter(|(n, _)| (1..=9).contains(n)).collect())
        .unwrap_or_default()
}

pub fn save_slots(slots: &BTreeMap<u8, SavedSlot>) -> std::io::Result<()> {
    fs::create_dir_all(dir())?;
    let file = SlotFile { slots: slots.clone() };
    let text = serde_json::to_string_pretty(&file).map_err(std::io::Error::other)?;
    let tmp = dir().join("slots.json.tmp");
    fs::write(&tmp, text)?;
    fs::rename(tmp, dir().join("slots.json"))
}

/// Parse `"alt"`, `"ctrl+alt"`, `"win"`... into MOD_* bits. Shift is reserved for binding.
pub fn parse_modifier(s: &str) -> Result<u32, String> {
    let mut bits = 0;
    for part in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        bits |= match part.as_str() {
            "alt" => MOD_ALT,
            "ctrl" | "control" => MOD_CONTROL,
            "win" | "super" => MOD_WIN,
            "shift" => return Err("shift is reserved for the bind key".into()),
            other => return Err(format!("unknown modifier '{other}'")),
        };
    }
    if bits == 0 {
        return Err("modifier is empty".into());
    }
    Ok(bits)
}

pub fn modifier_label(bits: u32) -> String {
    let mut parts = Vec::new();
    if bits & MOD_CONTROL != 0 {
        parts.push("Ctrl");
    }
    if bits & MOD_WIN != 0 {
        parts.push("Win");
    }
    if bits & MOD_ALT != 0 {
        parts.push("Alt");
    }
    if bits & MOD_SHIFT != 0 {
        parts.push("Shift");
    }
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers() {
        assert_eq!(parse_modifier("alt"), Ok(MOD_ALT));
        assert_eq!(parse_modifier("Ctrl + Alt"), Ok(MOD_CONTROL | MOD_ALT));
        assert!(parse_modifier("alt+shift").is_err());
        assert!(parse_modifier("hyper").is_err());
        assert!(parse_modifier("").is_err());
        assert_eq!(modifier_label(MOD_ALT | MOD_SHIFT), "Alt+Shift");
    }

    #[test]
    fn slot_json_roundtrip() {
        let mut m = BTreeMap::new();
        m.insert(3u8, SavedSlot { exe: "Code.exe".into(), title: "a - b - c".into(), title_match: None });
        let text = serde_json::to_string(&SlotFile { slots: m.clone() }).unwrap();
        assert!(!text.contains("title_match"));
        let back: SlotFile = serde_json::from_str(&text).unwrap();
        assert_eq!(back.slots, m);
    }
}
