//! The strip explains itself: what a tooltip says about the thing under
//! the pointer, when it shows and where. Pure; drawing is in `draw.rs`,
//! input in `window.rs`.

use std::path::Path;
use std::time::{Duration, Instant};

use winit::dpi::LogicalSize;

use super::draw::AwakeIcon;
use super::strip::{Platform, Rect, StripHit, StripLayout};

/// How long the pointer rests on something before it is explained.
pub const DELAY: Duration = Duration::from_millis(600);

pub struct TipMetrics;

impl TipMetrics {
    pub const PAD_X: f32 = 8.0;
    pub const PAD_Y: f32 = 5.0;
    pub const LINE_H: f32 = 17.0;
    /// Below the thing it explains.
    pub const GAP: f32 = 6.0;
    /// Kept clear of the window's edges.
    pub const MARGIN: f32 = 6.0;
    pub const RADIUS: f32 = 6.0;
}

/// What a tab's tooltip says: its whole title and its folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabTip {
    pub title: String,
    /// Where it is, `~` for home; `None` when unknown.
    pub folder: Option<String>,
}

/// `path`, with the home folder at its start written `~`.
pub fn home_relative(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// What the tooltip for `hit` says, one line a line: a tab's whole title
/// then its folder, what the waiting count counts, what the cup does
/// in the current mode. `None` for what needs no explaining.
pub fn tip_text(hit: StripHit, tabs: &[TabTip], waiting: usize, awake: AwakeIcon, platform: Platform) -> Option<String> {
    match hit {
        StripHit::Tab(i) => {
            let tab = tabs.get(i)?;
            Some(match &tab.folder {
                Some(folder) => format!("{}\n{folder}", tab.title),
                None => tab.title.clone(),
            })
        },
        StripHit::SearchTabs => Some(match platform {
            Platform::MacOs => "Search tabs   ⇧⌘P",
            Platform::Linux => "Search tabs   Ctrl+Shift+P",
        }.into()),
        StripHit::NeedsYou => {
            let (open, next) = match platform {
                Platform::MacOs => ("⇧⌘A", "⌘J"),
                Platform::Linux => ("Ctrl+Shift+A", "Ctrl+Shift+J"),
            };
            let status = match waiting {
                0 => "No agents waiting".to_string(),
                1 => format!("1 agent waiting · {next} to jump"),
                n => format!("{n} agents waiting · {next} to jump"),
            };
            Some(format!("Needs You   {open}\n{status}"))
        },
        StripHit::KeepAwake => Some(match (platform, awake) {
            (Platform::Linux, _) => "Keep Awake is available on macOS",
            (_, AwakeIcon::Off) => "Keep Awake · Automatic\nClick to keep awake until unpinned",
            (_, AwakeIcon::Holding) => "Keeping Mac awake automatically\nClick to keep awake until unpinned",
            (_, AwakeIcon::Pinned) => "Keep Awake · Pinned\nClick to return to automatic",
        }.to_string()),
        _ => None,
    }
}

/// What a tooltip explains: where it hangs from.
pub fn anchor(layout: &StripLayout, hit: StripHit) -> Option<Rect> {
    match hit {
        StripHit::Tab(i) => layout.tabs.get(i).map(|t| t.rect).filter(|r| r.w > 0.0),
        StripHit::SearchTabs => Some(layout.search),
        StripHit::NeedsYou => Some(layout.count),
        StripHit::KeepAwake => Some(layout.awake),
        _ => None,
    }
}

/// Where a tooltip `size` (logical px) goes: under `anchor`, centred on
/// it, inside `window`.
pub fn place(anchor: Rect, size: (f32, f32), window: LogicalSize<f32>) -> Rect {
    type T = TipMetrics;
    let w = size.0.min(window.width - 2.0 * T::MARGIN).max(0.0);
    let (cx, _) = anchor.centre();
    let x = (cx - w / 2.0).min(window.width - T::MARGIN - w).max(T::MARGIN);
    let below = anchor.y + anchor.h + T::GAP;
    let y = below.min(window.height - T::MARGIN - size.1).max(0.0);
    Rect { x, y, w, h: size.1 }
}

/// The pointer resting on the strip: on what, since when, and whether a
/// click or a key has put its tooltip away.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rest {
    on: Option<(StripHit, Instant)>,
    dismissed: bool,
    drawn: bool,
}

impl Rest {
    /// The pointer is over `hit` (`None`: off the strip) at `now`.
    /// Somewhere new starts the wait again. True when a tooltip that
    /// showed went.
    pub fn moved(&mut self, hit: Option<StripHit>, now: Instant) -> bool {
        if self.on.map(|(on, _)| on) == hit {
            return false;
        }
        let was = self.drawn;
        *self = Rest { on: hit.map(|hit| (hit, now)), dismissed: false, drawn: false };
        was
    }

    /// A click or a key: the tooltip goes until the pointer moves on.
    /// True when one showed.
    pub fn dismiss(&mut self) -> bool {
        self.dismissed = true;
        std::mem::take(&mut self.drawn)
    }

    /// What a tooltip explains at `now`, if one shows.
    pub fn showing(&self, now: Instant) -> Option<StripHit> {
        let (hit, since) = self.on?;
        (explains(hit) && !self.dismissed && now.saturating_duration_since(since) >= DELAY).then_some(hit)
    }

    /// When a tooltip still to come is due.
    pub fn due(&self) -> Option<Instant> {
        let (hit, since) = self.on?;
        (explains(hit) && !self.dismissed && !self.drawn).then_some(since + DELAY)
    }

    /// Whether the frame drawn at `now` drew it. Once drawn it is not due
    /// again; one that was showing but could not be drawn (its tab gone,
    /// something over the strip) is put away, so it is never due in the past.
    pub fn drew(&mut self, now: Instant, drew: bool) {
        if !drew && self.showing(now).is_some() {
            self.dismissed = true;
        }
        self.drawn = drew;
    }
}

/// Whether `hit` has something to say.
fn explains(hit: StripHit) -> bool {
    matches!(hit, StripHit::Tab(_) | StripHit::SearchTabs | StripHit::NeedsYou | StripHit::KeepAwake)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::strip::{Platform::*, StripExtras, layout_strip};

    fn tabs() -> Vec<TabTip> {
        vec![
            TabTip { title: "Agent 07 — ridge".into(), folder: Some("~/code/ridge".into()) },
            TabTip { title: "zsh — ~".into(), folder: None },
        ]
    }

    #[test]
    fn the_strip_says_what_its_things_are() {
        let t = tabs();
        let say = |hit, waiting, awake, platform| tip_text(hit, &t, waiting, awake, platform);
        assert_eq!(say(StripHit::Tab(0), 0, AwakeIcon::Off, MacOs).as_deref(), Some("Agent 07 — ridge\n~/code/ridge"));
        assert_eq!(say(StripHit::Tab(1), 0, AwakeIcon::Off, MacOs).as_deref(), Some("zsh — ~"), "folder unknown: the title alone");
        assert_eq!(say(StripHit::Tab(5), 0, AwakeIcon::Off, MacOs), None);
        assert_eq!(say(StripHit::NeedsYou, 3, AwakeIcon::Off, MacOs).as_deref(), Some("Needs You   ⇧⌘A\n3 agents waiting · ⌘J to jump"));
        assert_eq!(say(StripHit::NeedsYou, 1, AwakeIcon::Off, MacOs).as_deref(), Some("Needs You   ⇧⌘A\n1 agent waiting · ⌘J to jump"));
        assert_eq!(say(StripHit::NeedsYou, 0, AwakeIcon::Off, MacOs).as_deref(), Some("Needs You   ⇧⌘A\nNo agents waiting"));
        assert_eq!(say(StripHit::NeedsYou, 2, AwakeIcon::Off, Linux).as_deref(), Some("Needs You   Ctrl+Shift+A\n2 agents waiting · Ctrl+Shift+J to jump"));
        assert_eq!(say(StripHit::KeepAwake, 0, AwakeIcon::Holding, MacOs).as_deref(), Some("Keeping Mac awake automatically\nClick to keep awake until unpinned"));
        assert_eq!(say(StripHit::KeepAwake, 0, AwakeIcon::Off, MacOs).as_deref(), Some("Keep Awake · Automatic\nClick to keep awake until unpinned"));
        assert_eq!(say(StripHit::KeepAwake, 0, AwakeIcon::Off, Linux).as_deref(), Some("Keep Awake is available on macOS"));
        assert_eq!(say(StripHit::KeepAwake, 0, AwakeIcon::Pinned, MacOs).as_deref(), Some("Keep Awake · Pinned\nClick to return to automatic"));
        for quiet in [StripHit::Close(0), StripHit::Plus, StripHit::Empty, StripHit::Outside] {
            assert_eq!(say(quiet, 2, AwakeIcon::Holding, MacOs), None, "{quiet:?}");
        }
    }

    #[test]
    fn a_tooltip_that_cannot_be_drawn_is_never_due_in_the_past() {
        // Resting on the last tab, when another tab's shell exits: Tab(4)
        // is past the end, there is nothing to draw.
        let t0 = Instant::now();
        let mut rest = Rest::default();
        rest.moved(Some(StripHit::Tab(4)), t0);
        // A frame before it was due: still to come.
        rest.drew(t0 + DELAY / 2, false);
        assert_eq!(rest.due(), Some(t0 + DELAY));
        for late in [DELAY, DELAY * 2, DELAY * 10] {
            let mut rest = rest;
            let now = t0 + late;
            rest.drew(now, false);
            assert!(rest.due().is_none_or(|due| due > now), "{late:?}: {:?}", rest.due());
            assert_eq!(rest.showing(now), None);
        }
        // Somewhere new, it can come again.
        rest.drew(t0 + DELAY, false);
        rest.moved(Some(StripHit::Tab(1)), t0 + DELAY * 2);
        assert_eq!(rest.due(), Some(t0 + DELAY * 3));
    }

    #[test]
    fn home_is_written_as_a_tilde() {
        let home = Path::new("/Users/me");
        assert_eq!(home_relative(Path::new("/Users/me/code/ridge"), home), "~/code/ridge");
        assert_eq!(home_relative(Path::new("/Users/me"), home), "~");
        assert_eq!(home_relative(Path::new("/Users/meg/x"), home), "/Users/meg/x", "only the whole folder");
        assert_eq!(home_relative(Path::new("/tmp"), home), "/tmp");
    }

    #[test]
    fn a_tooltip_hangs_under_what_it_explains_and_stays_in_the_window() {
        let window = LogicalSize::new(800.0, 400.0);
        let tab = Rect { x: 300.0, y: 10.0, w: 100.0, h: 36.0 };
        let r = place(tab, (120.0, 27.0), window);
        assert_eq!(r, Rect { x: 290.0, y: 46.0 + TipMetrics::GAP, w: 120.0, h: 27.0 }, "centred under it");
        // At the right edge (the count), kept in.
        let count = Rect { x: 760.0, y: 14.0, w: 33.0, h: 28.0 };
        let r = place(count, (300.0, 27.0), window);
        assert_eq!(r.right(), 800.0 - TipMetrics::MARGIN);
        // At the left edge too.
        let r = place(Rect { x: 0.0, ..tab }, (300.0, 27.0), window);
        assert_eq!(r.x, TipMetrics::MARGIN);
        // Wider than the window: as wide as fits.
        let r = place(tab, (2000.0, 27.0), window);
        assert_eq!((r.x, r.right()), (TipMetrics::MARGIN, 800.0 - TipMetrics::MARGIN));
        // A window too short for it below: lifted, never above the top.
        let r = place(tab, (120.0, 40.0), LogicalSize::new(800.0, 70.0));
        assert_eq!(r.y + r.h, 70.0 - TipMetrics::MARGIN);
        let r = place(tab, (120.0, 200.0), LogicalSize::new(800.0, 70.0));
        assert_eq!(r.y, 0.0);
    }

    #[test]
    fn it_hangs_from_the_tab_the_count_or_the_cup() {
        let l = layout_strip(1000.0, 3, 0, None, MacOs, StripExtras::default());
        assert_eq!(anchor(&l, StripHit::Tab(1)), Some(l.tabs[1].rect));
        assert_eq!(anchor(&l, StripHit::NeedsYou), Some(l.count));
        assert_eq!(anchor(&l, StripHit::KeepAwake), Some(l.awake));
        assert_eq!(anchor(&l, StripHit::Tab(9)), None);
        assert_eq!(anchor(&l, StripHit::Plus), None);
    }

    #[test]
    fn a_tooltip_waits_for_the_pointer_to_rest_and_goes_when_it_moves_on() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut rest = Rest::default();
        assert!(!rest.moved(Some(StripHit::Tab(2)), t0));
        assert_eq!(rest.showing(ms(599)), None, "not yet");
        assert_eq!(rest.due(), Some(t0 + DELAY));
        assert_eq!(rest.showing(ms(600)), Some(StripHit::Tab(2)));
        rest.drew(ms(600), true);
        assert_eq!(rest.due(), None, "drawn: nothing more to wait for");
        // Moving about on the same thing keeps it.
        assert!(!rest.moved(Some(StripHit::Tab(2)), ms(900)));
        assert_eq!(rest.showing(ms(900)), Some(StripHit::Tab(2)));
        // Off it: gone, and the wait starts again on the next thing.
        assert!(rest.moved(Some(StripHit::NeedsYou), ms(1000)));
        assert_eq!(rest.showing(ms(1500)), None);
        assert_eq!(rest.showing(ms(1600)), Some(StripHit::NeedsYou));
        rest.drew(ms(1600), true);
        // Off the strip.
        assert!(rest.moved(None, ms(1700)));
        assert_eq!(rest.showing(ms(5000)), None);
        assert_eq!(rest.due(), None);
    }

    #[test]
    fn a_click_or_a_key_puts_a_tooltip_away_until_the_pointer_moves_on() {
        let t0 = Instant::now();
        let mut rest = Rest::default();
        rest.moved(Some(StripHit::KeepAwake), t0);
        rest.drew(t0 + DELAY, true);
        assert!(rest.dismiss(), "it was showing");
        assert_eq!(rest.showing(t0 + DELAY), None);
        assert!(!rest.dismiss(), "nothing showing to put away");
        // Before it shows, too.
        rest.moved(Some(StripHit::Tab(0)), t0);
        rest.dismiss();
        assert_eq!(rest.showing(t0 + DELAY * 2), None);
        assert_eq!(rest.due(), None);
        // Still there after: still away. Somewhere else: it can come again.
        rest.moved(Some(StripHit::Tab(0)), t0 + DELAY * 3);
        assert_eq!(rest.showing(t0 + DELAY * 4), None);
        rest.moved(Some(StripHit::Tab(1)), t0 + DELAY * 5);
        assert_eq!(rest.showing(t0 + DELAY * 6), Some(StripHit::Tab(1)));
    }

    #[test]
    fn controls_that_say_what_they_do_get_no_tooltip() {
        let t0 = Instant::now();
        let mut rest = Rest::default();
        rest.moved(Some(StripHit::Close(0)), t0);
        assert_eq!(rest.showing(t0 + DELAY), None);
        assert_eq!(rest.due(), None);
        assert!(explains(StripHit::Tab(0)) && !explains(StripHit::Plus));
    }
}
