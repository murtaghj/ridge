//! Tabs slide to their places instead of jumping: when a drag makes room,
//! when a dragged tab is dropped, when a tab closes. Pure: the window asks
//! where each tab is drawn at a given moment.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

/// How long a slide takes.
pub const SLIDE: Duration = Duration::from_millis(160);

#[derive(Clone, Copy, Debug)]
struct Track {
    from: f32,
    to: f32,
    start: Instant,
}

impl Track {
    fn at(&self, now: Instant) -> f32 {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / SLIDE.as_secs_f32()).clamp(0.0, 1.0);
        // Ease out (cubic): quick away, gentle arrival.
        let eased = 1.0 - (1.0 - t).powi(3);
        self.from + (self.to - self.from) * eased
    }

    fn moving(&self, now: Instant) -> bool {
        self.from != self.to && now.saturating_duration_since(self.start) < SLIDE
    }
}

/// Where each tab (keyed by `K`) is drawn, easing toward where it belongs.
pub struct Slides<K> {
    tracks: HashMap<K, Track>,
    /// The tab you were in when last placed.
    active: Option<K>,
}

impl<K> Default for Slides<K> {
    fn default() -> Self {
        Slides { tracks: HashMap::new(), active: None }
    }
}

impl<K: Eq + Hash + Copy> Slides<K> {
    /// `key` belongs at `target`. A tab seen for the first time is simply
    /// there; one whose place changed starts sliding from where it is now.
    pub fn retarget(&mut self, key: K, target: f32, now: Instant) {
        match self.tracks.get_mut(&key) {
            Some(track) if track.to == target => {},
            Some(track) => *track = Track { from: track.at(now), to: target, start: now },
            None => {
                self.tracks.insert(key, Track { from: target, to: target, start: now });
            },
        }
    }

    /// Put `key` at `x` with no slide (a tab held by the pointer).
    pub fn hold(&mut self, key: K, x: f32, now: Instant) {
        self.tracks.insert(key, Track { from: x, to: x, start: now });
    }

    /// Where `key` is drawn at `now`.
    pub fn x(&self, key: K, now: Instant) -> Option<f32> {
        self.tracks.get(&key).map(|t| t.at(now))
    }

    /// Whether anything is still sliding.
    pub fn active(&self, now: Instant) -> bool {
        self.tracks.values().any(|t| t.moving(now))
    }

    /// Forget tabs that are gone.
    pub fn retain(&mut self, keys: &[K]) {
        self.tracks.retain(|k, _| keys.contains(k));
    }

    /// Where each tab is drawn at `now`, in order: `targets` are each
    /// tab's key and where it belongs; `held` the tab held by the pointer,
    /// and where (it stays where it belongs here: it is drawn at the
    /// pointer). When `active`, the tab you are in, changed outside a drag,
    /// every tab goes straight to its place: the tab widths changed with it,
    /// and tabs sliding at their new widths would cover each other.
    /// Forgets tabs no longer there.
    pub fn place(&mut self, targets: &[(K, f32)], held: Option<(K, f32)>, active: Option<K>, now: Instant) -> Vec<f32> {
        let snap = held.is_none() && active != self.active;
        self.active = active;
        let xs = targets
            .iter()
            .map(|&(key, x)| match held {
                Some((k, at)) if k == key => {
                    self.hold(key, at, now);
                    x
                },
                _ if snap => {
                    self.hold(key, x, now);
                    x
                },
                _ => {
                    self.retarget(key, x, now);
                    self.x(key, now).unwrap_or(x)
                },
            })
            .collect();
        let keys: Vec<K> = targets.iter().map(|t| t.0).collect();
        self.retain(&keys);
        xs
    }

    /// Everything is where it belongs (after a resize, which moves every
    /// tab at once and mustn't trail behind the window edge).
    pub fn settle(&mut self) {
        self.tracks.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_tab_to_be_in_puts_every_tab_straight_in_its_place() {
        use crate::chrome::strip::{Platform, StripLayout, layout_strip};
        let t0 = Instant::now();
        let at = |active: usize| layout_strip(1280.0, 15, active, None, Platform::MacOs, Default::default());
        let targets = |l: &StripLayout| -> Vec<(usize, f32)> { l.tabs.iter().enumerate().map(|(k, t)| (k, t.rect.x)).collect() };
        let mut slides = Slides::default();
        let first = at(0);
        assert_eq!(slides.place(&targets(&first), None, Some(0), t0), targets(&first).iter().map(|t| t.1).collect::<Vec<_>>());
        // Going to tab 7 widens it and narrows tab 0: all at once, no
        // overlap, nothing left sliding.
        let now = t0 + ms(500);
        let second = at(7);
        let xs = slides.place(&targets(&second), None, Some(7), now);
        assert_eq!(xs, targets(&second).iter().map(|t| t.1).collect::<Vec<_>>());
        assert!(!slides.active(now));
        for k in 1..15 {
            assert!(xs[k - 1] + second.tabs[k - 1].rect.w <= xs[k], "tab {k} covered");
        }
        // The same tab you are in, a tab gone (tab 3): the rest still slide.
        let later = now + ms(500);
        let gone: Vec<(usize, f32)> = targets(&at(6)).into_iter().enumerate().map(|(k, (_, x))| (if k < 3 { k } else { k + 1 }, x)).take(14).collect();
        let xs = slides.place(&gone, None, Some(7), later);
        assert!(slides.active(later), "a close still slides");
        assert_ne!(xs[3], gone[3].1);
        assert!(slides.x(3, later).is_none(), "forgotten");
        // During a drag the tab you are in does not change: the held tab
        // stays where it belongs here (it is drawn at the pointer), and the
        // tab it passes slides to make room.
        let mut slides = Slides::default();
        let l = at(2);
        slides.place(&targets(&l), None, Some(2), t0);
        let mut room = targets(&l);
        room[1].1 = l.tabs[2].rect.x;
        let xs = slides.place(&room, Some((2, 300.0)), Some(2), t0 + ms(10));
        assert_eq!(xs[2], l.tabs[2].rect.x, "the held tab");
        assert!(slides.active(t0 + ms(10)) && xs[1] != room[1].1, "its neighbour slides");
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_new_tab_is_simply_there() {
        let (mut s, t) = (Slides::default(), Instant::now());
        s.retarget(1, 300.0, t);
        assert_eq!(s.x(1, t), Some(300.0));
        assert!(!s.active(t));
        assert_eq!(s.x(2, t), None);
    }

    #[test]
    fn a_moved_tab_slides_and_arrives() {
        let (mut s, t) = (Slides::default(), Instant::now());
        s.retarget(1, 100.0, t);
        s.retarget(1, 300.0, t);
        assert_eq!(s.x(1, t), Some(100.0));
        assert!(s.active(t));
        let mid = s.x(1, t + ms(60)).unwrap();
        assert!(mid > 200.0 && mid < 300.0, "ease-out: past halfway early, got {mid}");
        assert_eq!(s.x(1, t + SLIDE), Some(300.0));
        assert!(!s.active(t + SLIDE));
    }

    #[test]
    fn the_same_target_does_not_restart_the_slide() {
        let (mut s, t) = (Slides::default(), Instant::now());
        s.retarget(1, 100.0, t);
        s.retarget(1, 300.0, t);
        let before = s.x(1, t + ms(80)).unwrap();
        s.retarget(1, 300.0, t + ms(80));
        assert_eq!(s.x(1, t + ms(80)), Some(before));
        assert_eq!(s.x(1, t + SLIDE), Some(300.0), "still arrives on the first schedule");
    }

    #[test]
    fn a_new_target_mid_slide_starts_from_where_it_is() {
        let (mut s, t) = (Slides::default(), Instant::now());
        s.retarget(1, 100.0, t);
        s.retarget(1, 300.0, t);
        let here = s.x(1, t + ms(80)).unwrap();
        s.retarget(1, 100.0, t + ms(80));
        assert_eq!(s.x(1, t + ms(80)), Some(here), "no jump");
        assert_eq!(s.x(1, t + ms(80) + SLIDE), Some(100.0));
    }

    #[test]
    fn a_held_tab_slides_home_when_let_go() {
        let (mut s, t) = (Slides::default(), Instant::now());
        s.retarget(1, 100.0, t);
        s.hold(1, 420.0, t);
        assert_eq!(s.x(1, t), Some(420.0));
        assert!(!s.active(t), "holding isn't sliding");
        s.retarget(1, 300.0, t);
        assert!(s.active(t));
        assert_eq!(s.x(1, t + SLIDE), Some(300.0));
    }

    #[test]
    fn gone_tabs_are_forgotten_and_settle_stops_everything() {
        let (mut s, t) = (Slides::default(), Instant::now());
        s.retarget(1, 100.0, t);
        s.retarget(2, 200.0, t);
        s.retarget(2, 400.0, t);
        s.retain(&[2]);
        assert_eq!(s.x(1, t), None);
        s.settle();
        assert!(!s.active(t));
        s.retarget(2, 400.0, t);
        assert_eq!(s.x(2, t), Some(400.0));
    }
}
