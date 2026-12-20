//! The menu bar, as data: what the menus hold and what each item does.
//! The platform builds its native menus from this (macOS: `platform::macos`).

use crate::input::shortcuts::Action;

pub const CMD: u8 = 1;
pub const SHIFT: u8 = 2;
pub const CTRL: u8 = 4;
pub const ALT: u8 = 8;

/// The menu command for revoking grants across all tabs.
pub const TAKE_BACK_APPROVALS: &str = "Take Back Hour-Long Approvals";

/// What choosing an item does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// One of Ridge's own actions, on the front window.
    Run(Action),
    About,
    Hide,
    HideOthers,
    ShowAll,
    Quit,
    Minimize,
    Zoom,
    FullScreen,
    BringAllToFront,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// `key` is the unshifted character (empty: no shortcut).
    Item { title: &'static str, key: &'static str, mods: u8, command: Command },
    Separator,
    /// The system's Services submenu.
    Services,
}

/// What the system should know a menu as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    App,
    Plain,
    /// The system lists the open windows in it.
    Window,
    /// The system puts its search field in it.
    Help,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    pub title: &'static str,
    pub role: Role,
    pub entries: Vec<Entry>,
}

/// The menu bar, left to right.
pub fn menus() -> Vec<Menu> {
    use Command::*;
    use Entry::{Separator, Services};
    let item = |title, key, mods, command| Entry::Item { title, key, mods, command };
    let plain = |title, command| Entry::Item { title, key: "", mods: 0, command };
    vec![
        Menu {
            title: "Ridge",
            role: Role::App,
            entries: vec![
                plain("About Ridge", About),
                plain("Check for Updates…", Run(Action::CheckUpdates)),
                Separator,
                plain(TAKE_BACK_APPROVALS, Run(Action::TakeBackApprovals)),
                Separator,
                Services,
                Separator,
                item("Hide Ridge", "h", CMD, Hide),
                item("Hide Others", "h", CMD | ALT, HideOthers),
                plain("Show All", ShowAll),
                Separator,
                item("Quit Ridge", "q", CMD, Quit),
            ],
        },
        Menu {
            title: "Shell",
            role: Role::Plain,
            entries: vec![
                item("New Window", "n", CMD, Run(Action::NewWindow)),
                item("New Tab", "t", CMD, Run(Action::NewTab)),
                plain("New Claude Code Tab", Run(Action::NewAgent(crate::agent::Provider::Claude))),
                plain("New Codex Tab", Run(Action::NewAgent(crate::agent::Provider::Codex))),
                Separator,
                item("Reopen Closed Tab", "t", CMD | SHIFT, Run(Action::ReopenTab)),
                item("Reopen Earlier Windows…", "r", CMD | SHIFT, Run(Action::ReopenEarlier)),
                Separator,
                item("Split Right", "d", CMD, Run(Action::Split(crate::splits::Axis::Right))),
                item("Split Below", "d", CMD | SHIFT, Run(Action::Split(crate::splits::Axis::Below))),
                plain("Zoom Pane", Run(Action::ZoomPane)),
                plain("Balance Panes", Run(Action::BalancePanes)),
                plain("Move Pane to New Tab", Run(Action::DetachPane)),
                plain("Show Team Side by Side", Run(Action::SplitTeam)),
                plain("Return to Separate Tabs", Run(Action::Unsplit)),
                Separator,
                item("Close Pane or Tab", "w", CMD, Run(Action::CloseTab)),
            ],
        },
        Menu {
            title: "Edit",
            role: Role::Plain,
            entries: vec![
                item("Copy", "c", CMD, Run(Action::Copy)),
                item("Paste", "v", CMD, Run(Action::Paste)),
                Separator,
                item("Find…", "f", CMD, Run(Action::Find)),
                item("Find Next", "g", CMD, Run(Action::FindNext)),
                item("Find Previous", "g", CMD | SHIFT, Run(Action::FindPrevious)),
            ],
        },
        Menu {
            title: "View",
            role: Role::Plain,
            entries: vec![
                item("Bigger", "=", CMD, Run(Action::FontBigger)),
                item("Smaller", "-", CMD, Run(Action::FontSmaller)),
                item("Actual Size", "0", CMD, Run(Action::FontReset)),
                Separator,
                item("Enter Full Screen", "f", CMD | CTRL, FullScreen),
            ],
        },
        Menu {
            title: "Window",
            role: Role::Window,
            entries: vec![
                item("Minimize", "m", CMD, Minimize),
                plain("Zoom", Zoom),
                Separator,
                item("Search Tabs…", "p", CMD | SHIFT, Run(Action::SearchTabs)),
                item("View Output", "o", CMD | SHIFT, Run(Action::ViewOutput)),
                item("Command Output", "k", CMD | SHIFT, Run(Action::ViewCommands)),
                item("Show Next Tab", "\t", CTRL, Run(Action::NextTab)),
                item("Show Previous Tab", "\t", CTRL | SHIFT, Run(Action::PrevTab)),
                Separator,
                item("Agents That Need You", "a", CMD | SHIFT, Run(Action::NeedsYou)),
                item("Go to Longest Waiting", "j", CMD, Run(Action::JumpToWaiting)),
                Separator,
                plain("Bring All to Front", BringAllToFront),
            ],
        },
        Menu { title: "Help", role: Role::Help, entries: Vec::new() },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::shortcuts::match_shortcut;
    use winit::keyboard::{Key, ModifiersState, NamedKey};

    fn items() -> Vec<(&'static str, &'static str, u8, Command)> {
        menus()
            .into_iter()
            .flat_map(|m| m.entries)
            .filter_map(|e| match e {
                Entry::Item { title, key, mods, command } => Some((title, key, mods, command)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_bar_has_the_menus_a_mac_app_is_expected_to() {
        let bar = menus();
        let titles: Vec<_> = bar.iter().map(|m| m.title).collect();
        assert_eq!(titles, ["Ridge", "Shell", "Edit", "View", "Window", "Help"]);
        let roles: Vec<_> = bar.iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::App, Role::Plain, Role::Plain, Role::Plain, Role::Window, Role::Help]);
        let commands: Vec<_> = items().into_iter().map(|i| i.3).collect();
        for expected in [
            Command::About,
            Command::Run(Action::CheckUpdates),
            Command::Hide,
            Command::HideOthers,
            Command::ShowAll,
            Command::Quit,
            Command::Minimize,
            Command::Zoom,
            Command::FullScreen,
            Command::BringAllToFront,
        ] {
            assert!(commands.contains(&expected), "{expected:?}");
        }
        assert!(bar[0].entries.contains(&Entry::Services));
        for provider in [crate::agent::Provider::Claude, crate::agent::Provider::Codex] {
            assert!(commands.contains(&Command::Run(Action::NewAgent(provider))));
        }
        // Hour-long approvals can all be taken back at once.
        assert!(items().contains(&(TAKE_BACK_APPROVALS, "", 0, Command::Run(Action::TakeBackApprovals))));
    }

    #[test]
    fn every_action_with_a_shortcut_is_in_a_menu() {
        let commands: Vec<_> = items().into_iter().map(|i| i.3).collect();
        for action in [
            Action::NewWindow,
            Action::NewTab,
            Action::Split(crate::splits::Axis::Right),
            Action::Split(crate::splits::Axis::Below),
            Action::ZoomPane,
            Action::ReopenTab,
            Action::ReopenEarlier,
            Action::CloseTab,
            Action::Copy,
            Action::Paste,
            Action::Find,
            Action::FindNext,
            Action::FindPrevious,
            Action::FontBigger,
            Action::FontSmaller,
            Action::FontReset,
            Action::SearchTabs,
            Action::ViewOutput,
            Action::ViewCommands,
            Action::NextTab,
            Action::PrevTab,
            Action::NeedsYou,
            Action::JumpToWaiting,
        ] {
            assert!(commands.contains(&Command::Run(action)), "{action:?}");
        }
    }

    #[test]
    fn a_menu_shortcut_is_the_shortcut_the_keyboard_already_has() {
        for (title, key, mods, command) in items() {
            let Command::Run(action) = command else { continue };
            if key.is_empty() {
                // Zoom is handled in split terminals only. A global menu
                // equivalent would take Cmd+Enter from ordinary shells.
                assert!(matches!(action, Action::CheckUpdates | Action::TakeBackApprovals | Action::NewAgent(_)
                    | Action::ZoomPane | Action::BalancePanes | Action::DetachPane | Action::SplitTeam | Action::Unsplit),
                    "missing menu shortcut for {title}");
                continue;
            }
            let mut state = ModifiersState::empty();
            for (bit, flag) in [(CMD, ModifiersState::SUPER), (SHIFT, ModifiersState::SHIFT), (CTRL, ModifiersState::CONTROL), (ALT, ModifiersState::ALT)] {
                if mods & bit != 0 {
                    state |= flag;
                }
            }
            let pressed = if key == "\t" { Key::Named(NamedKey::Tab) } else { Key::Character(key.into()) };
            assert_eq!(match_shortcut(&pressed, state, true), Some(action), "{title}");
        }
    }

    #[test]
    fn no_two_items_share_a_shortcut() {
        let mut seen = std::collections::HashSet::new();
        for (title, key, mods, _) in items() {
            if !key.is_empty() {
                assert!(seen.insert((key, mods)), "{title} repeats a shortcut");
            }
        }
    }
}
