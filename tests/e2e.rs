//! End-to-end tests: real hopkey.exe, real windows, real keystrokes.
//! Each test maps to a rule in the README "Behavior spec". See tests/common/mod.rs.

mod common;
use common::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_MENU, VK_RETURN, VK_SHIFT, VK_UP,
};

const CTRL_ALT_SHIFT: &[VIRTUAL_KEY] = &[VK_CONTROL, VK_MENU, VK_SHIFT];
const DIGIT_1: VIRTUAL_KEY = VIRTUAL_KEY(b'1' as u16);

/// Runs everywhere (no desktop needed): the harness can find both executables.
#[test]
fn harness_finds_binaries() {
    assert!(std::path::Path::new(env!("CARGO_BIN_EXE_hopkey")).exists());
    assert!(fakeapp_exe().exists());
}

// ---------- Binding ----------

#[test]
fn bind_then_jump() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    let b = hk.fake("fakeapp.exe", "b.rs - beta - Fake");

    a.focus();
    chord(ALT_SHIFT, b'1');
    assert_eq!(hk.wait_toast("Bound to slot 1"), "fakeapp.exe \u{b7} alpha");
    let slots = hk.slots();
    assert_eq!(slots["1"]["exe"], "fakeapp.exe");
    assert_eq!(slots["1"]["title"], "a.rs - alpha - Fake");

    b.focus();
    chord(ALT, b'1');
    wait_until("slot 1 window in foreground", || a.is_foreground());
}

#[test]
fn jump_restores_minimized_window() {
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

#[test]
fn binding_moves_window_to_new_slot() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    chord(ALT_SHIFT, b'3');
    hk.wait_toast("Bound to slot 3");
    let slots = hk.slots();
    assert!(slots.get("1").is_none(), "slot 1 should be cleared: {slots}");
    assert_eq!(slots["3"]["title"], "a.rs - alpha - Fake");
}

#[test]
fn binding_same_slot_twice_says_already_bound() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Already in slot 1");
}

#[test]
fn binding_replaces_previous_window_in_slot() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    let b = hk.fake("fakeapp.exe", "b.rs - beta - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    hk.clear_events();
    b.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    assert_eq!(hk.slots()["1"]["title"], "b.rs - beta - Fake");
    a.focus();
    chord(ALT, b'1');
    wait_until("slot 1 now jumps to b", || b.is_foreground());
}

// ---------- Jumping to empty / closed slots ----------

#[test]
fn jump_to_empty_slot_toasts_and_keeps_focus() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT, b'4');
    assert_eq!(hk.wait_toast("Slot 4 is empty"), "Press Alt+Shift+4 to bind the focused window.");
    assert!(a.is_foreground());
}

#[test]
fn jump_to_closed_window_toasts_and_keeps_slot() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    let b = hk.fake("fakeapp.exe", "b.rs - beta - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    a.close();
    b.focus();
    chord(ALT, b'1');
    assert_eq!(hk.wait_toast("Slot 1 isn't open"), "Waiting for fakeapp.exe \u{b7} alpha");
    assert!(b.is_foreground());
    assert_eq!(hk.slots()["1"]["exe"], "fakeapp.exe", "slot stays saved");
}

// ---------- Following title changes ----------

#[test]
fn bound_window_title_change_is_saved() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("Code.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    a.set_title("main.rs - gamma - Fake");
    hk.wait_saved_title(1, "main.rs - gamma - Fake");
}

#[test]
fn title_match_override_is_not_overwritten() {
    let Some(_desk) = desktop() else { return };
    let slots = r#"{"1":{"exe":"Code.exe","title":"x - alpha - Fake","title_match":"alpha"}}"#;
    let hk = Hopkey::start_with_slots(slots);
    let a = hk.fake("Code.exe", "a.rs - alpha - Fake");
    hk.wait_toast("Restored slot 1");
    a.set_title("b.rs - alpha - Fake");
    hk.wait_saved_title(1, "b.rs - alpha - Fake");
    assert_eq!(hk.slots()["1"]["title_match"], "alpha");
}

// ---------- Restore rules ----------

#[test]
fn reopened_window_with_same_title_key_is_restored() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("Code.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    a.close();

    // Same app, same project, different file.
    let a2 = hk.fake("Code.exe", "other.rs - alpha - Fake");
    assert_eq!(hk.wait_toast("Restored slot 1"), "Code.exe \u{b7} alpha");
    let b = hk.fake("fakeapp.exe", "b.rs - beta - Fake");
    b.focus();
    chord(ALT, b'1');
    wait_until("restored window focused", || a2.is_foreground());
}

#[test]
fn restore_waits_for_title_to_match() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start_with_slots(r#"{"1":{"exe":"Code.exe","title":"a.rs - alpha - Fake"}}"#);
    hk.wait_toast("hopkey is running");
    // Opens with a generic title first, like VS Code does while loading.
    let a = hk.fake("Code.exe", "Fake");
    hk.assert_no_toast("Restored slot 1", 500);
    a.set_title("Welcome - alpha - Fake");
    hk.wait_toast("Restored slot 1");
}

#[test]
fn other_project_or_other_exe_is_not_restored() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start_with_slots(r#"{"1":{"exe":"Code.exe","title":"a.rs - alpha - Fake"}}"#);
    hk.wait_toast("hopkey is running");
    let _other_project = hk.fake("Code.exe", "a.rs - beta - Fake");
    let _other_exe = hk.fake("notepad2.exe", "a.rs - alpha - Fake");
    hk.assert_no_toast("Restored slot 1", 800);
}

#[test]
fn process_only_apps_restore_by_process() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start_with_slots(r#"{"5":{"exe":"chrome.exe","title":"GitHub - Google Chrome"}}"#);
    hk.wait_toast("hopkey is running");
    let _c = hk.fake("chrome.exe", "Inbox - Google Chrome");
    assert_eq!(hk.wait_toast("Restored slot 5"), "chrome.exe");
}

#[test]
fn matching_window_when_slot_taken_is_left_unbound_with_one_toast() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("Code.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");

    let b = hk.fake("Code.exe", "b.rs - alpha - Fake");
    assert!(hk.wait_toast("Slot 1 is already taken").contains("left unbound"));
    b.set_title("c.rs - alpha - Fake");
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(hk.toast_count("Slot 1 is already taken"), 1, "toast only once per window");

    b.focus();
    chord(ALT, b'1');
    wait_until("slot 1 still points at the original", || a.is_foreground());
}

#[test]
fn startup_restores_open_windows() {
    let Some(_desk) = desktop() else { return };
    let dir_slots = r#"{"1":{"exe":"Code.exe","title":"a.rs - alpha - Fake"},"2":{"exe":"Code.exe","title":"x - nothere - Fake"}}"#;
    // Open the window before a fresh hopkey starts on a prepared slots file.
    let mut first = Hopkey::start();
    let a = first.fake("Code.exe", "z.rs - alpha - Fake");
    first.stop();
    let hk = Hopkey::start_with_slots(dir_slots);
    assert_eq!(hk.wait_toast("hopkey is running"), "Restored slots 1; 1 waiting.");
    let b = hk.fake("fakeapp.exe", "b.rs - beta - Fake");
    b.focus();
    chord(ALT, b'1');
    wait_until("startup-restored window focused", || a.is_foreground());
}

#[test]
fn bindings_survive_restart() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("Code.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'7');
    hk.wait_toast("Bound to slot 7");
    let hk = hk.restart();
    assert_eq!(hk.wait_toast("hopkey is running"), "Restored slots 7.");
    let b = hk.fake("fakeapp.exe", "b.rs - beta - Fake");
    b.focus();
    chord(ALT, b'7');
    wait_until("window focused after restart", || a.is_foreground());
}

// ---------- Slot list ----------

fn open_slot_list(hk: &Hopkey) {
    chord(ALT_SHIFT, b'0');
    wait_until("slot list open", || hk.slot_list_is_open());
}

#[test]
fn slot_list_shows_slots_and_toggles() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    open_slot_list(&hk);
    let rows = hk.slot_list_rows();
    assert_eq!(rows.len(), 9);
    assert_eq!(rows[0], "1|open|fakeapp.exe|a.rs - alpha - Fake");
    assert_eq!(rows[1], "2|empty||");
    chord(ALT_SHIFT, b'0');
    wait_until("slot list closed by hotkey", || !hk.slot_list_is_open());
}

#[test]
fn slot_list_digit_jumps() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    open_slot_list(&hk);
    press(DIGIT_1);
    wait_until("jumped from slot list", || a.is_foreground());
    wait_until("slot list closed after jump", || !hk.slot_list_is_open());
}

#[test]
fn slot_list_enter_jumps_to_selection() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'2');
    hk.wait_toast("Bound to slot 2");
    open_slot_list(&hk);
    press(VK_DOWN);
    press(VK_RETURN);
    wait_until("jumped to selected slot 2", || a.is_foreground());
}

#[test]
fn slot_list_delete_clears_selected_slot() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    open_slot_list(&hk);
    press(VK_DELETE);
    wait_until("slot 1 shown empty", || hk.slot_list_rows().first().map(String::as_str) == Some("1|empty||"));
    assert!(hk.slots().get("1").is_none());
}

#[test]
fn slot_list_closes_on_escape_and_on_focus_loss() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    open_slot_list(&hk);
    press(VK_ESCAPE);
    wait_until("closed by Esc", || !hk.slot_list_is_open());
    open_slot_list(&hk);
    a.focus();
    wait_until("closed on focus loss", || !hk.slot_list_is_open());
}

// ---------- Settings ----------

#[test]
fn custom_modifier_is_used() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start_with(Some(r#"{"modifier":"ctrl+alt"}"#), None);
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    let b = hk.fake("fakeapp.exe", "b.rs - beta - Fake");
    a.focus();
    chord(CTRL_ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    b.focus();
    chord(ALT, b'1');
    hk.assert_no_toast("Slot 1 isn't open", 300);
    assert!(b.is_foreground(), "plain Alt+1 must not be bound");
    chord(CTRL_ALT, b'1');
    wait_until("Ctrl+Alt+1 jumps", || a.is_foreground());
}

#[test]
fn invalid_modifier_falls_back_to_alt() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start_with(Some(r#"{"modifier":"shift"}"#), None);
    assert!(hk.wait_toast("hopkey settings").contains("Using Alt"));
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
}

#[test]
fn hotkeys_taken_by_another_app_are_reported() {
    let Some(_desk) = desktop() else { return };
    let _first = Hopkey::start();
    let second = Hopkey::start_allowing_hotkey_failures();
    assert!(second.failed_hotkeys().contains("Alt+1"), "failed: {}", second.failed_hotkeys());
    assert!(second.wait_toast("Some hotkeys are taken").contains("Alt+1"));
}

// ---------- Slot list: mouse, navigation, theme ----------

#[test]
fn slot_list_click_jumps() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    chord(ALT_SHIFT, b'3');
    hk.wait_toast("Bound to slot 3");
    open_slot_list(&hk);
    let (l, t, r, b) = hk.slot_row_rect(3);
    click((l + r) / 2, (t + b) / 2);
    wait_until("clicked row jumps", || a.is_foreground());
    assert!(hk.events().iter().any(|e| e[0] == "slotlist_click" && e[1] == "3"));
}

#[test]
fn slot_list_arrow_keys_move_selection() {
    let Some(_desk) = desktop() else { return };
    let hk = Hopkey::start();
    let a = hk.fake("fakeapp.exe", "a.rs - alpha - Fake");
    a.focus();
    open_slot_list(&hk);
    let last_select = || hk.events().into_iter().filter(|e| e[0] == "slotlist_select").last().map(|e| e[1].clone());
    press(VK_END);
    wait_until("End selects slot 9", || last_select().as_deref() == Some("9"));
    press(VK_UP);
    wait_until("Up selects slot 8", || last_select().as_deref() == Some("8"));
    press(VK_HOME);
    wait_until("Home selects slot 1", || last_select().as_deref() == Some("1"));
}

#[test]
fn slot_list_follows_system_theme_live() {
    let Some(_desk) = desktop() else { return };
    let theme = AppTheme::set(true);
    let hk = Hopkey::start();
    let code = hk.fake("Code.exe", "main.rs - hopkey - Visual Studio Code");
    code.focus();
    chord(ALT_SHIFT, b'1');
    hk.wait_toast("Bound to slot 1");
    let chrome = hk.fake("chrome.exe", "Inbox - Google Chrome");
    chrome.focus();
    chord(ALT_SHIFT, b'2');
    hk.wait_toast("Bound to slot 2");
    let notes = hk.fake("Notepad.exe", "notes.txt - Notepad");
    notes.focus();
    chord(ALT_SHIFT, b'3');
    hk.wait_toast("Bound to slot 3");
    notes.close();
    code.focus();

    open_slot_list(&hk);
    wait_until("dark theme", || hk.slot_list_theme().as_deref() == Some("dark"));
    let list = hk.slot_list_hwnd();
    let (l, t, r, b) = hk.slot_row_rect(2);
    move_mouse((l + r) / 2, (t + b) / 2); // show the hover state too
    screenshot(list, "slotlist-dark");

    theme.switch(false);
    wait_until("switched to light while open", || hk.slot_list_theme().as_deref() == Some("light"));
    screenshot(list, "slotlist-light");
    assert!(hk.slot_list_is_open(), "theme switch must not close the list");
    press(VK_ESCAPE);
}
