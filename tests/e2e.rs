//! End-to-end tests: real hopkey.exe, real windows, real hotkeys. See tests/common/mod.rs.

mod common;
use common::*;

/// Runs everywhere (no desktop needed): the harness can find both executables.
#[test]
fn harness_finds_binaries() {
    assert!(std::path::Path::new(env!("CARGO_BIN_EXE_hopkey")).exists());
    assert!(fakeapp_exe().exists());
}

#[test]
fn real_keys_bind_then_jump() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    let b = hk.fake("fakeapp.exe", "b.rs - beta - Fake");

    a.focus();
    chord(ALT_SHIFT, b'1');
    let body = hk.wait_toast("Bound to slot 1");
    assert_eq!(body, "fakeapp.exe \u{b7} alpha");
    let slots = hk.slots();
    assert_eq!(slots["1"]["exe"], "fakeapp.exe");
    assert_eq!(slots["1"]["title"], "a.rs - alpha - Fake");

    b.focus();
    chord(ALT, b'1');
    wait_until("slot 1 window in foreground", || a.is_foreground());
}

#[test]
fn real_keys_restore_minimized_window() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    let b = hk.fake("fakeapp.exe", "b.rs - beta - Fake");
    a.focus();
    chord(ALT_SHIFT, b'2');
    hk.wait_toast("Bound to slot 2");
    a.minimize();
    b.focus();
    chord(ALT, b'2');
    wait_until("minimized window restored and focused", || a.is_foreground());
}
