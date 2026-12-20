//! App shortcuts: Cmd on macOS, Ctrl+Shift elsewhere (so plain Ctrl keys
//! always reach the program).

use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Copy,
    Paste,
    FontBigger,
    FontSmaller,
    FontReset,
    NewTab,
    NewAgent(crate::agent::Provider),
    /// Open a tab where the last closed one was (macOS: Cmd+Shift+T).
    ReopenTab,
    /// Offer the snapshots of earlier runs (macOS: Cmd+Shift+R).
    ReopenEarlier,
    CloseTab,
    NewWindow,
    NextTab,
    PrevTab,
    SearchTabs,
    ViewOutput,
    ViewCommands,
    Split(crate::splits::Axis),
    PaneFocus(crate::splits::Direction),
    ZoomPane,
    BalancePanes,
    DetachPane,
    Unsplit,
    SplitTeam,
    JoinNext,
    CloseGroup,
    CheckUpdates,
    /// 0–7 select that tab; 8 selects the last tab (like Chrome's 9).
    SelectTab(usize),
    /// Open the needs-you list.
    NeedsYou,
    /// Find in the tab's text, scrollback included.
    Find,
    /// The match before the current one (older), and the one after.
    FindNext,
    FindPrevious,
    /// Go to the agent that has waited longest.
    JumpToWaiting,
    /// Take back every hour-long approval (menu only).
    TakeBackApprovals,
}

pub const FONT_STEP_PT: f32 = 1.0;
pub const FONT_MIN_PT: f32 = 6.0;
pub const FONT_MAX_PT: f32 = 48.0;

/// The app action for a key press, if any. Pass the key *without*
/// modifiers applied (winit's `key_without_modifiers`), so Ctrl+Shift+1
/// arrives as `1`; shifted characters are accepted too, for callers that
/// can't.
pub fn match_shortcut(key: &Key, mods: ModifiersState, is_macos: bool) -> Option<Action> {
    if *key == Key::Named(NamedKey::Enter) && mods == if is_macos { ModifiersState::SUPER } else { ModifiersState::CONTROL | ModifiersState::SHIFT } {
        return Some(Action::ZoomPane);
    }
    let other = mods.super_key() || mods.alt_key();
    if let Key::Named(NamedKey::Tab) = key {
        // Literally Ctrl+Tab everywhere (Cmd+Tab is the macOS app switcher).
        return match (mods.control_key() && !other, mods.shift_key()) {
            (true, false) => Some(Action::NextTab),
            (true, true) => Some(Action::PrevTab),
            _ => None,
        };
    }
    let Key::Character(c) = key else { return None };
    let (held, shift) = if is_macos {
        (mods.super_key() && !mods.control_key() && !mods.alt_key(), mods.shift_key())
    } else {
        (mods.control_key() && mods.shift_key() && !mods.super_key() && !mods.alt_key(), false)
    };
    if !held {
        return None;
    }
    let c = c.to_lowercase();
    // Font keys, matching both the unshifted and shifted characters (US).
    match c.as_str() {
        "=" | "+" => return Some(Action::FontBigger),
        "-" | "_" => return Some(Action::FontSmaller),
        "0" | ")" => return Some(Action::FontReset),
        _ => {},
    }
    // On macOS, Cmd+Shift+letter is its own set of shortcuts.
    if shift {
        return match c.as_str() {
            "d" => Some(Action::Split(crate::splits::Axis::Below)),
            "a" => Some(Action::NeedsYou),
            "p" => Some(Action::SearchTabs),
            "o" => Some(Action::ViewOutput),
            "k" => Some(Action::ViewCommands),
            "t" => Some(Action::ReopenTab),
            "r" => Some(Action::ReopenEarlier),
            "g" => Some(Action::FindPrevious),
            _ => None,
        };
    }
    match c.as_str() {
        "a" if !is_macos => Some(Action::NeedsYou),
        "p" if !is_macos => Some(Action::SearchTabs),
        "o" if !is_macos => Some(Action::ViewOutput),
        "k" if !is_macos => Some(Action::ViewCommands),
        "d" => Some(Action::Split(crate::splits::Axis::Right)),
        "e" if !is_macos => Some(Action::Split(crate::splits::Axis::Below)),
        "j" => Some(Action::JumpToWaiting),
        "f" => Some(Action::Find),
        "g" => Some(Action::FindNext),
        "c" => Some(Action::Copy),
        "v" => Some(Action::Paste),
        "t" => Some(Action::NewTab),
        "w" => Some(Action::CloseTab),
        "n" => Some(Action::NewWindow),
        d if d.len() == 1 && ("1"..="9").contains(&d) => {
            Some(Action::SelectTab(d.parse::<usize>().ok()? - 1))
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUPER: ModifiersState = ModifiersState::SUPER;
    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const SHIFT: ModifiersState = ModifiersState::SHIFT;

    #[test]
    fn split_keys_leave_shell_control_sequences_alone() {
        use crate::splits::Axis;
        for (mac, mods, below) in [(true, SUPER, "d"), (false, CTRL | SHIFT, "e")] {
            assert_eq!(match_shortcut(&ch("d"), mods, mac), Some(Action::Split(Axis::Right)));
            assert_eq!(match_shortcut(&ch(below), mods | SHIFT, mac), Some(Action::Split(Axis::Below)));
            assert_eq!(match_shortcut(&named(NamedKey::Enter), mods, mac), Some(Action::ZoomPane));
            for key in [ch("d"), ch("e"), named(NamedKey::Enter)] {
                assert_eq!(match_shortcut(&key, CTRL, mac), None);
            }
        }
    }

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }

    #[test] fn cmd_shift_t_reopens_a_tab_on_mac() {
        assert_eq!(match_shortcut(&ch("T"), SUPER | SHIFT, true), Some(Action::ReopenTab));
        assert_eq!(match_shortcut(&ch("t"), SUPER, true), Some(Action::NewTab));
    }
    #[test] fn cmd_shift_r_offers_earlier_snapshots_on_mac() {
        assert_eq!(match_shortcut(&ch("R"), SUPER | SHIFT, true), Some(Action::ReopenEarlier));
        assert_eq!(match_shortcut(&ch("f"), SUPER, true), Some(Action::Find));
        assert_eq!(match_shortcut(&ch("g"), SUPER, true), Some(Action::FindNext));
        assert_eq!(match_shortcut(&ch("G"), SUPER | SHIFT, true), Some(Action::FindPrevious));
        assert_eq!(match_shortcut(&ch("r"), SUPER, true), None);
    }
    #[test]
    fn search_tabs_has_a_dedicated_shortcut() {
        for (mac, mods) in [(true, SUPER), (false, CTRL)] {
            let action = match_shortcut(&ch("P"), mods | SHIFT, mac);
            assert_eq!(action, Some(Action::SearchTabs));
            assert_eq!(match_shortcut(&ch("p"), mods, mac), None);
        }
    }

    #[test] fn cmd_c_is_copy_on_mac() { assert_eq!(match_shortcut(&ch("c"), SUPER, true), Some(Action::Copy)); }
    #[test] fn cmd_v_is_paste_on_mac() { assert_eq!(match_shortcut(&ch("v"), SUPER, true), Some(Action::Paste)); }
    #[test] fn ctrl_shift_c_is_copy_on_linux() { assert_eq!(match_shortcut(&ch("C"), CTRL | SHIFT, false), Some(Action::Copy)); }
    #[test] fn ctrl_shift_v_is_paste_on_linux() { assert_eq!(match_shortcut(&ch("V"), CTRL | SHIFT, false), Some(Action::Paste)); }
    #[test] fn ctrl_c_is_not_a_shortcut() {
        assert_eq!(match_shortcut(&ch("c"), CTRL, false), None);
        assert_eq!(match_shortcut(&ch("c"), CTRL, true), None);
    }
    #[test] fn cmd_shortcuts_dont_apply_on_linux() { assert_eq!(match_shortcut(&ch("c"), SUPER, false), None); }
    #[test] fn cmd_plus_minus_zero() {
        assert_eq!(match_shortcut(&ch("="), SUPER, true), Some(Action::FontBigger));
        assert_eq!(match_shortcut(&ch("+"), SUPER | SHIFT, true), Some(Action::FontBigger));
        assert_eq!(match_shortcut(&ch("-"), SUPER, true), Some(Action::FontSmaller));
        assert_eq!(match_shortcut(&ch("0"), SUPER, true), Some(Action::FontReset));
    }
    #[test] fn ctrl_shift_font_keys_on_linux() {
        assert_eq!(match_shortcut(&ch("+"), CTRL | SHIFT, false), Some(Action::FontBigger));
        assert_eq!(match_shortcut(&ch("_"), CTRL | SHIFT, false), Some(Action::FontSmaller));
        assert_eq!(match_shortcut(&ch(")"), CTRL | SHIFT, false), Some(Action::FontReset));
    }
    #[test] fn extra_modifiers_dont_match() { assert_eq!(match_shortcut(&ch("c"), SUPER | CTRL, true), None); }

    fn named(k: NamedKey) -> Key {
        Key::Named(k)
    }

    #[test] fn cmd_t_w_n_on_mac() {
        assert_eq!(match_shortcut(&ch("t"), SUPER, true), Some(Action::NewTab));
        assert_eq!(match_shortcut(&ch("w"), SUPER, true), Some(Action::CloseTab));
        assert_eq!(match_shortcut(&ch("n"), SUPER, true), Some(Action::NewWindow));
    }
    #[test] fn ctrl_shift_t_w_n_on_linux() {
        assert_eq!(match_shortcut(&ch("t"), CTRL | SHIFT, false), Some(Action::NewTab));
        assert_eq!(match_shortcut(&ch("w"), CTRL | SHIFT, false), Some(Action::CloseTab));
        assert_eq!(match_shortcut(&ch("n"), CTRL | SHIFT, false), Some(Action::NewWindow));
    }
    #[test] fn digits_select_tabs_and_nine_is_last() {
        assert_eq!(match_shortcut(&ch("1"), SUPER, true), Some(Action::SelectTab(0)));
        assert_eq!(match_shortcut(&ch("8"), SUPER, true), Some(Action::SelectTab(7)));
        assert_eq!(match_shortcut(&ch("9"), SUPER, true), Some(Action::SelectTab(8)));
        assert_eq!(match_shortcut(&ch("1"), CTRL | SHIFT, false), Some(Action::SelectTab(0)));
    }
    #[test] fn ctrl_tab_cycles_on_every_platform() {
        for mac in [true, false] {
            assert_eq!(match_shortcut(&named(NamedKey::Tab), CTRL, mac), Some(Action::NextTab));
            assert_eq!(match_shortcut(&named(NamedKey::Tab), CTRL | SHIFT, mac), Some(Action::PrevTab));
        }
    }
    #[test] fn plain_tab_and_ctrl_t_are_not_shortcuts() {
        assert_eq!(match_shortcut(&named(NamedKey::Tab), ModifiersState::empty(), true), None);
        assert_eq!(match_shortcut(&ch("t"), CTRL, false), None);
    }
    #[test] fn cmd_shift_letters_are_left_free_on_mac() {
        assert_eq!(match_shortcut(&ch("w"), SUPER | SHIFT, true), None);
        assert_eq!(match_shortcut(&ch("1"), SUPER | SHIFT, true), None);
    }

    #[test] fn needs_you_shortcuts() {
        assert_eq!(match_shortcut(&ch("a"), SUPER | SHIFT, true), Some(Action::NeedsYou));
        assert_eq!(match_shortcut(&ch("A"), SUPER | SHIFT, true), Some(Action::NeedsYou));
        assert_eq!(match_shortcut(&ch("j"), SUPER, true), Some(Action::JumpToWaiting));
        assert_eq!(match_shortcut(&ch("a"), SUPER, true), None, "Cmd+A stays free");
        assert_eq!(match_shortcut(&ch("A"), CTRL | SHIFT, false), Some(Action::NeedsYou));
        assert_eq!(match_shortcut(&ch("J"), CTRL | SHIFT, false), Some(Action::JumpToWaiting));
        assert_eq!(match_shortcut(&ch("j"), CTRL, false), None, "Ctrl+J is a newline for the program");
    }
}
