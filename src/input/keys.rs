//! Key presses → bytes, in legacy xterm encoding or the kitty keyboard
//! protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/), whichever
//! the running program asked for.

use alacritty_terminal::term::TermMode;
use winit::event::ElementState;
use winit::keyboard::{Key, ModifiersState, NamedKey};

pub struct KeyInput<'a> {
    pub key: &'a Key,
    /// The text the key produced (after layout, Shift, dead keys), if any.
    pub text: Option<&'a str>,
    pub mods: ModifiersState,
    pub state: ElementState,
    pub repeat: bool,
}

/// The bytes to send for a key event, or `None` to send nothing.
///
/// Super (Cmd) combinations are never sent: they are app shortcuts.
/// Supported kitty flags: disambiguate escape codes, report event types
/// (releases and repeats for keys sent as CSI u), and report all keys as
/// escape codes. Alternate-key and associated-text reporting are not
/// implemented; programs still get correct unshifted codes.
pub fn encode_key(input: &KeyInput, mode: TermMode) -> Option<Vec<u8>> {
    if input.mods.super_key() {
        return None;
    }
    let kitty = mode.intersects(TermMode::KITTY_KEYBOARD_PROTOCOL);
    let all_as_esc = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
    let event_types = mode.contains(TermMode::REPORT_EVENT_TYPES);
    let released = input.state == ElementState::Released;
    if released && !(kitty && event_types) {
        return None;
    }
    let mods = Mods::from(input.mods);
    // ":2" repeat, ":3" release, only with REPORT_EVENT_TYPES.
    let event = if !event_types {
        ""
    } else if released {
        ":3"
    } else if input.repeat {
        ":2"
    } else {
        ""
    };

    match input.key {
        Key::Named(named) => encode_named(*named, mods, mode, kitty, all_as_esc, event, released),
        Key::Character(c) => {
            let ch = c.chars().next()?;
            let code = ch.to_lowercase().next().unwrap_or(ch) as u32;
            let plain_text = !mods.ctrl && !mods.alt;
            if kitty && (all_as_esc || !plain_text) {
                return Some(csi_u(code, mods, event));
            }
            if released {
                return None;
            }
            if plain_text {
                let text = input.text.unwrap_or(c.as_str());
                return Some(text.as_bytes().to_vec());
            }
            // Legacy Ctrl / Alt.
            let mut out = Vec::new();
            if mods.alt {
                out.push(0x1b);
            }
            if mods.ctrl {
                out.push(ctrl_byte(ch)?);
            } else {
                out.extend_from_slice(input.text.unwrap_or(c.as_str()).as_bytes());
            }
            Some(out)
        },
        _ => None,
    }
}

/// Focus in/out reports, only when the program enabled them (DECSET 1004).
/// The modifiers to encode with. On macOS the right Option key composes
/// characters (é, #, €), so when it is the only Alt held, Alt is dropped and
/// the composed text is sent as typed.
pub fn effective_mods(state: ModifiersState, lalt: bool, ralt: bool, macos: bool) -> ModifiersState {
    if macos && state.alt_key() && ralt && !lalt {
        state - ModifiersState::ALT
    } else {
        state
    }
}

pub fn encode_focus(focused: bool, mode: TermMode) -> Option<&'static [u8]> {
    if !mode.contains(TermMode::FOCUS_IN_OUT) {
        return None;
    }
    Some(if focused { b"\x1b[I" } else { b"\x1b[O" })
}

#[derive(Clone, Copy)]
struct Mods {
    shift: bool,
    alt: bool,
    ctrl: bool,
}

impl From<ModifiersState> for Mods {
    fn from(m: ModifiersState) -> Mods {
        Mods { shift: m.shift_key(), alt: m.alt_key(), ctrl: m.control_key() }
    }
}

impl Mods {
    fn any(self) -> bool {
        self.shift || self.alt || self.ctrl
    }

    /// The xterm / kitty modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
    fn param(self) -> u32 {
        1 + self.shift as u32 + 2 * self.alt as u32 + 4 * self.ctrl as u32
    }
}

fn csi_u(code: u32, mods: Mods, event: &str) -> Vec<u8> {
    let s = if mods.any() || !event.is_empty() {
        format!("\x1b[{code};{}{event}u", mods.param())
    } else {
        format!("\x1b[{code}u")
    };
    s.into_bytes()
}

/// Ctrl+key in legacy encoding.
fn ctrl_byte(ch: char) -> Option<u8> {
    let c = ch.to_ascii_lowercase();
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | ' ' | '2' => Some(0x00),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '7' | '/' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

/// `CSI <n> ; <mods> <final>` with the parameters left out when unmodified.
fn csi_param(n: u32, mods: Mods, final_byte: char, event: &str) -> Vec<u8> {
    if mods.any() || !event.is_empty() {
        format!("\x1b[{n};{}{event}{final_byte}", mods.param()).into_bytes()
    } else if n == 1 {
        format!("\x1b[{final_byte}").into_bytes()
    } else {
        format!("\x1b[{n}{final_byte}").into_bytes()
    }
}

fn encode_named(
    key: NamedKey,
    mods: Mods,
    mode: TermMode,
    kitty: bool,
    all_as_esc: bool,
    event: &str,
    released: bool,
) -> Option<Vec<u8>> {
    use NamedKey::*;

    // Cursor keys, Home/End and F1–F4: `CSI 1;m X`, or the short forms.
    let letter = match key {
        ArrowUp => Some('A'),
        ArrowDown => Some('B'),
        ArrowRight => Some('C'),
        ArrowLeft => Some('D'),
        Home => Some('H'),
        End => Some('F'),
        F1 => Some('P'),
        F2 => Some('Q'),
        F3 => Some('R'),
        F4 => Some('S'),
        _ => None,
    };
    if let Some(letter) = letter {
        if mods.any() || !event.is_empty() {
            return Some(csi_param(1, mods, letter, event));
        }
        if released {
            return None;
        }
        let is_fkey = matches!(key, F1 | F2 | F3 | F4);
        let ss3 = is_fkey || mode.contains(TermMode::APP_CURSOR);
        return Some(if ss3 { format!("\x1bO{letter}") } else { format!("\x1b[{letter}") }.into_bytes());
    }

    // `CSI n ~` keys.
    let tilde = match key {
        Insert => Some(2),
        Delete => Some(3),
        PageUp => Some(5),
        PageDown => Some(6),
        F5 => Some(15),
        F6 => Some(17),
        F7 => Some(18),
        F8 => Some(19),
        F9 => Some(20),
        F10 => Some(21),
        F11 => Some(23),
        F12 => Some(24),
        _ => None,
    };
    if let Some(n) = tilde {
        if released && event.is_empty() {
            return None;
        }
        return Some(csi_param(n, mods, '~', event));
    }

    // Keys with a legacy single-byte form and a kitty code.
    let (code, legacy): (u32, &[u8]) = match key {
        Enter => (13, b"\r"),
        Tab => (9, b"\t"),
        Backspace => (127, b"\x7f"),
        Escape => (27, b"\x1b"),
        Space => (32, b" "),
        _ => return None,
    };
    if kitty {
        // Disambiguate: Escape always, others only when modified; with
        // REPORT_ALL_KEYS_AS_ESC, everything.
        let as_csi = all_as_esc || key == Escape || (mods.any() && !(key == Space && mods.shift && !mods.alt && !mods.ctrl));
        if as_csi {
            return Some(csi_u(code, mods, event));
        }
    }
    if released {
        return None;
    }
    let out: Vec<u8> = match (key, mods.shift, mods.alt, mods.ctrl) {
        // Shift+Enter: agents treat ESC CR (as sent by Alt+Enter) as "new line".
        (Enter, true, _, _) | (Enter, _, true, _) => b"\x1b\r".to_vec(),
        (Tab, true, false, false) => b"\x1b[Z".to_vec(),
        (Backspace, _, alt, true) => if alt { b"\x1b\x08".to_vec() } else { b"\x08".to_vec() },
        (Space, _, alt, true) => if alt { b"\x1b\x00".to_vec() } else { b"\x00".to_vec() },
        (_, _, true, _) => [b"\x1b".as_slice(), legacy].concat(),
        _ => legacy.to_vec(),
    };
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::NamedKey::{self, *};

    const NONE: ModifiersState = ModifiersState::empty();
    const SHIFT: ModifiersState = ModifiersState::SHIFT;
    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const ALT: ModifiersState = ModifiersState::ALT;
    const SUPER: ModifiersState = ModifiersState::SUPER;

    fn legacy() -> TermMode {
        TermMode::empty()
    }
    fn kitty() -> TermMode {
        TermMode::DISAMBIGUATE_ESC_CODES
    }

    fn named(k: NamedKey, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
        let key = Key::Named(k);
        encode_key(&KeyInput { key: &key, text: None, mods, state: ElementState::Pressed, repeat: false }, mode)
    }

    fn chr(c: &str, text: Option<&str>, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
        let key = Key::Character(c.into());
        encode_key(&KeyInput { key: &key, text, mods, state: ElementState::Pressed, repeat: false }, mode)
    }

    fn b(s: &[u8]) -> Option<Vec<u8>> {
        Some(s.to_vec())
    }

    #[test] fn enter() { assert_eq!(named(Enter, NONE, legacy()), b(b"\r")); }
    #[test] fn shift_enter_legacy_sends_esc_cr() { assert_eq!(named(Enter, SHIFT, legacy()), b(b"\x1b\r")); }
    #[test] fn alt_enter_legacy() { assert_eq!(named(Enter, ALT, legacy()), b(b"\x1b\r")); }
    #[test] fn shift_enter_kitty() { assert_eq!(named(Enter, SHIFT, kitty()), b(b"\x1b[13;2u")); }
    #[test] fn ctrl_enter_kitty() { assert_eq!(named(Enter, CTRL, kitty()), b(b"\x1b[13;5u")); }
    #[test] fn plain_enter_kitty() { assert_eq!(named(Enter, NONE, kitty()), b(b"\r")); }
    #[test] fn escape_kitty() { assert_eq!(named(Escape, NONE, kitty()), b(b"\x1b[27u")); }
    #[test] fn escape_legacy() { assert_eq!(named(Escape, NONE, legacy()), b(b"\x1b")); }
    #[test] fn ctrl_c_legacy() { assert_eq!(chr("c", None, CTRL, legacy()), b(b"\x03")); }
    #[test] fn ctrl_c_kitty() { assert_eq!(chr("c", None, CTRL, kitty()), b(b"\x1b[99;5u")); }
    #[test] fn ctrl_shift_c_kitty_reports_shift() { assert_eq!(chr("C", None, CTRL | SHIFT, kitty()), b(b"\x1b[99;6u")); }
    #[test] fn alt_b_legacy() { assert_eq!(chr("b", Some("b"), ALT, legacy()), b(b"\x1bb")); }
    #[test] fn alt_b_kitty() { assert_eq!(chr("b", Some("b"), ALT, kitty()), b(b"\x1b[98;3u")); }
    #[test] fn ctrl_alt_x_legacy() { assert_eq!(chr("x", None, CTRL | ALT, legacy()), b(b"\x1b\x18")); }
    #[test] fn ctrl_space_legacy() { assert_eq!(named(Space, CTRL, legacy()), b(b"\x00")); }
    #[test] fn space() { assert_eq!(named(Space, NONE, legacy()), b(b" ")); }
    #[test] fn text_passes_through() { assert_eq!(chr("e", Some("é"), NONE, kitty()), b("é".as_bytes())); }
    #[test] fn shifted_text_passes_through() { assert_eq!(chr("A", Some("A"), SHIFT, kitty()), b(b"A")); }
    #[test] fn backspace() { assert_eq!(named(Backspace, NONE, legacy()), b(b"\x7f")); }
    #[test] fn ctrl_backspace() { assert_eq!(named(Backspace, CTRL, legacy()), b(b"\x08")); }
    #[test] fn alt_backspace() { assert_eq!(named(Backspace, ALT, legacy()), b(b"\x1b\x7f")); }
    #[test] fn tab() { assert_eq!(named(Tab, NONE, legacy()), b(b"\t")); }
    #[test] fn shift_tab() { assert_eq!(named(Tab, SHIFT, legacy()), b(b"\x1b[Z")); }
    #[test] fn arrows_normal_and_app() {
        assert_eq!(named(ArrowUp, NONE, legacy()), b(b"\x1b[A"));
        assert_eq!(named(ArrowUp, NONE, TermMode::APP_CURSOR), b(b"\x1bOA"));
        assert_eq!(named(ArrowDown, NONE, legacy()), b(b"\x1b[B"));
        assert_eq!(named(ArrowRight, NONE, legacy()), b(b"\x1b[C"));
    }
    #[test] fn ctrl_arrow() { assert_eq!(named(ArrowLeft, CTRL, legacy()), b(b"\x1b[1;5D")); }
    #[test] fn modified_arrow_ignores_app_cursor() { assert_eq!(named(ArrowLeft, SHIFT, TermMode::APP_CURSOR), b(b"\x1b[1;2D")); }
    #[test] fn page_and_delete() {
        assert_eq!(named(PageUp, NONE, legacy()), b(b"\x1b[5~"));
        assert_eq!(named(PageDown, NONE, legacy()), b(b"\x1b[6~"));
        assert_eq!(named(Delete, NONE, legacy()), b(b"\x1b[3~"));
        assert_eq!(named(Insert, NONE, legacy()), b(b"\x1b[2~"));
        assert_eq!(named(Home, NONE, legacy()), b(b"\x1b[H"));
        assert_eq!(named(End, NONE, legacy()), b(b"\x1b[F"));
        assert_eq!(named(Delete, CTRL, legacy()), b(b"\x1b[3;5~"));
    }
    #[test] fn function_keys() {
        assert_eq!(named(F1, NONE, legacy()), b(b"\x1bOP"));
        assert_eq!(named(F4, NONE, legacy()), b(b"\x1bOS"));
        assert_eq!(named(F5, NONE, legacy()), b(b"\x1b[15~"));
        assert_eq!(named(F12, NONE, legacy()), b(b"\x1b[24~"));
        assert_eq!(named(F1, SHIFT, legacy()), b(b"\x1b[1;2P"));
    }
    #[test] fn super_keys_are_never_sent() { assert_eq!(chr("c", Some("c"), SUPER, legacy()), None); }
    #[test] fn modifier_keys_alone_send_nothing() { assert_eq!(named(Shift, SHIFT, kitty()), None); }
    #[test] fn release_sends_nothing_without_event_types() {
        let key = Key::Named(Enter);
        let input = KeyInput { key: &key, text: None, mods: NONE, state: ElementState::Released, repeat: false };
        assert_eq!(encode_key(&input, kitty()), None);
        assert_eq!(encode_key(&input, legacy()), None);
    }
    #[test] fn report_all_keys_encodes_plain_text() {
        let mode = TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALL_KEYS_AS_ESC;
        assert_eq!(chr("a", Some("a"), NONE, mode), b(b"\x1b[97u"));
        assert_eq!(named(Enter, NONE, mode), b(b"\x1b[13u"));
    }
    #[test] fn focus_reporting_only_when_enabled() {
        assert_eq!(encode_focus(true, TermMode::FOCUS_IN_OUT), Some(&b"\x1b[I"[..]));
        assert_eq!(encode_focus(false, TermMode::FOCUS_IN_OUT), Some(&b"\x1b[O"[..]));
        assert_eq!(encode_focus(true, TermMode::empty()), None);
    }

    #[test]
    fn right_option_composes_on_mac() {
        let m = effective_mods(ModifiersState::ALT, false, true, true);
        assert!(!m.alt_key());
    }

    #[test]
    fn left_option_is_alt_on_mac() {
        assert!(effective_mods(ModifiersState::ALT, true, false, true).alt_key());
        assert!(effective_mods(ModifiersState::ALT, true, true, true).alt_key());
    }

    #[test]
    fn alt_untouched_elsewhere_or_when_side_unknown() {
        assert!(effective_mods(ModifiersState::ALT, false, true, false).alt_key());
        assert!(effective_mods(ModifiersState::ALT, false, false, true).alt_key());
    }

    #[test]
    fn right_option_keeps_other_modifiers() {
        let m = effective_mods(ModifiersState::ALT | ModifiersState::CONTROL, false, true, true);
        assert!(m.control_key() && !m.alt_key());
    }
}
