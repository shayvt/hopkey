//! Pure title/process matching rules used to re-attach windows to saved slots.

const SEPS: [&str; 4] = [" - ", " \u{2014} ", " \u{2013} ", " | "];

/// Split a window title into its ` - ` / ` — ` / ` – ` / ` | ` separated parts,
/// dropping leading dirty markers (`●`, `*`).
pub fn segments(title: &str) -> Vec<String> {
    let mut s = title.to_string();
    for sep in SEPS {
        s = s.replace(sep, "\u{1f}");
    }
    s.split('\u{1f}')
        .map(|p| {
            p.trim()
                .trim_start_matches(|c| c == '\u{25cf}' || c == '*')
                .trim()
                .to_string()
        })
        .filter(|p| !p.is_empty())
        .collect()
}

/// The stable part of a title: the segment before the trailing app name, or the
/// whole title when it has a single segment.
pub fn title_key(title: &str) -> String {
    let s = segments(title);
    match s.len() {
        0 => String::new(),
        1 => s[0].clone(),
        n => s[n - 2].clone(),
    }
}

/// Does a window (`exe`, `title`) belong to a saved slot?
pub fn matches(
    saved_exe: &str,
    saved_title: &str,
    title_match: Option<&str>,
    process_only: bool,
    exe: &str,
    title: &str,
) -> bool {
    if !saved_exe.eq_ignore_ascii_case(exe) {
        return false;
    }
    if process_only {
        return true;
    }
    let key = match title_match {
        Some(m) if !m.trim().is_empty() => m.trim().to_string(),
        _ => title_key(saved_title),
    };
    if key.is_empty() {
        return true;
    }
    title.to_lowercase().contains(&key.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "Code.exe";

    #[test]
    fn keys() {
        assert_eq!(title_key("main.rs - hopkey - Visual Studio Code"), "hopkey");
        assert_eq!(title_key("\u{25cf} lib.rs - hopkey - Visual Studio Code"), "hopkey");
        assert_eq!(title_key("*notes.txt - Notepad"), "notes.txt");
        assert_eq!(title_key("hopkey"), "hopkey");
        assert_eq!(title_key("Inbox \u{2014} Mozilla Firefox"), "Inbox");
        assert_eq!(title_key(""), "");
    }

    #[test]
    fn vscode_same_repo_matches() {
        let saved = "main.rs - hopkey - Visual Studio Code";
        assert!(matches(CODE, saved, None, false, "code.exe", "Welcome - hopkey - Visual Studio Code"));
        assert!(!matches(CODE, saved, None, false, CODE, "Welcome - other - Visual Studio Code"));
        // Startup title before the folder loads does not match yet.
        assert!(!matches(CODE, saved, None, false, CODE, "Visual Studio Code"));
    }

    #[test]
    fn different_exe_never_matches() {
        assert!(!matches(CODE, "a - hopkey - X", None, true, "notepad.exe", "hopkey"));
    }

    #[test]
    fn process_only_ignores_title() {
        assert!(matches("chrome.exe", "GitHub - Google Chrome", None, true, "chrome.exe", "Inbox - Google Chrome"));
    }

    #[test]
    fn title_match_override() {
        assert!(matches(CODE, "x - y - Z", Some("hop"), false, CODE, "a - hopkey - Z"));
        assert!(!matches(CODE, "x - hopkey - Z", Some("zzz"), false, CODE, "a - hopkey - Z"));
        // Blank override falls back to the title key.
        assert!(matches(CODE, "x - hopkey - Z", Some("  "), false, CODE, "a - hopkey - Z"));
    }
}
