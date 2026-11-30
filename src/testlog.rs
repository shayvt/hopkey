//! Optional event log for end-to-end tests. Enabled by setting `HOPKEY_TEST_LOG`
//! to a file path; each line is `kind<TAB>detail...`. A no-op otherwise.

use std::io::Write;
use std::sync::OnceLock;

fn path() -> Option<&'static str> {
    static PATH: OnceLock<Option<String>> = OnceLock::new();
    PATH.get_or_init(|| std::env::var("HOPKEY_TEST_LOG").ok().filter(|p| !p.is_empty()))
        .as_deref()
}

pub fn log(kind: &str, fields: &[&str]) {
    let Some(p) = path() else { return };
    let mut line = String::from(kind);
    for f in fields {
        line.push('\t');
        line.push_str(&f.replace(['\t', '\n', '\r'], " "));
    }
    line.push('\n');
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = f.write_all(line.as_bytes());
    }
}
