//! Which tabs were opened by which: an agent that opens tabs for others
//! to work in leads a team, and its members' tabs go with it.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use crate::pane::PaneId;

/// Positions in one saved window, never live pane IDs. Moving a tab or
/// opening the same snapshot twice cannot link two different windows.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SavedTeam {
    lead: usize,
    members: Vec<usize>,
    #[serde(default)]
    folded: bool,
}

impl SavedTeam {
    /// A tab belongs to at most one group and cannot be both member and
    /// lead. A malformed layout leaves the underlying flat tabs intact.
    pub(super) fn read(value: &serde_json::Value, count: usize) -> Option<Vec<Self>> {
        if value.get("version")?.as_u64()? != 1 { return None; }
        let groups = Vec::<Self>::deserialize(value.get("groups")?).ok()?;
        let mut seen = HashSet::new();
        for group in &groups {
            if group.members.is_empty() || std::iter::once(&group.lead).chain(&group.members)
                .any(|&index| index >= count || !seen.insert(index)) {
                return None;
            }
        }
        Some(groups)
    }
}

#[derive(Default)]
pub struct Teams {
    /// Each member's lead.
    leads: HashMap<PaneId, PaneId>,
    /// The leads whose teams are folded into their tabs.
    folded: HashSet<PaneId>,
    /// Each team's colour number, by its lead, and the next to give out.
    hues: HashMap<PaneId, u8>,
    next_hue: u8,
}

impl Teams {
    pub(crate) fn snapshot(&self, order: impl Iterator<Item = PaneId>) -> Vec<SavedTeam> {
        if self.leads.is_empty() { return Vec::new(); }
        let mut groups: HashMap<PaneId, Vec<usize>> = HashMap::new();
        let mut positions = HashMap::new();
        for (index, id) in order.enumerate() {
            positions.insert(id, index);
            if let Some(lead) = self.lead_of(id) {
                groups.entry(lead).or_default().push(index);
            }
        }
        let mut saved: Vec<_> = groups.into_iter().filter_map(|(id, members)| {
            Some(SavedTeam { lead: *positions.get(&id)?, members, folded: self.is_folded(id) })
        }).collect();
        saved.sort_unstable_by_key(|group| group.lead);
        saved
    }

    /// Keep gaps when a shell fails to start. Never substitute another
    /// tab for a missing lead or attach a member to an existing window tab.
    pub(crate) fn restore(&mut self, groups: &[SavedTeam], opened: &[Option<PaneId>]) {
        let pane = |i: usize| opened.get(i).copied().flatten();
        for group in groups {
            let Some(lead) = pane(group.lead) else { continue };
            for &index in &group.members {
                if let Some(member) = pane(index) {
                    self.join(member, lead);
                }
            }
            if group.folded {
                self.toggle_fold(lead);
            }
        }
    }

    /// `member` was opened by `by` to work with it.
    pub fn join(&mut self, member: PaneId, by: PaneId) {
        // One lead a team: a member's own tabs join its lead.
        let lead = self.lead_of(by).unwrap_or(by);
        if member != lead {
            self.leads.insert(member, lead);
            if !self.hues.contains_key(&lead) {
                self.hues.insert(lead, self.next_hue);
                self.next_hue = self.next_hue.wrapping_add(1);
            }
            // The newcomer is seen arriving.
            self.folded.remove(&lead);
        }
    }

    /// The tab that leads `pane`'s team, if it is a member of one.
    pub fn lead_of(&self, pane: PaneId) -> Option<PaneId> {
        self.leads.get(&pane).copied()
    }

    /// The members `lead` leads, oldest first.
    pub fn members(&self, lead: PaneId) -> Vec<PaneId> {
        // Ids go up as tabs open.
        let mut members: Vec<PaneId> = self.leads.iter().filter(|(_, l)| **l == lead).map(|(m, _)| *m).collect();
        members.sort_by_key(|m| m.0);
        members
    }

    /// The number `lead`'s team shows its colour by.
    pub fn hue(&self, lead: PaneId) -> u8 {
        self.hues.get(&lead).copied().unwrap_or(0)
    }

    /// Whether `lead`'s team is folded into its tab.
    pub fn is_folded(&self, lead: PaneId) -> bool {
        self.folded.contains(&lead)
    }

    /// Whether `pane`'s tab is folded away.
    pub fn is_hidden(&self, pane: PaneId) -> bool {
        self.lead_of(pane).is_some_and(|lead| self.is_folded(lead))
    }

    /// Fold `lead`'s team, or unfold it. False if it leads no team.
    pub fn toggle_fold(&mut self, lead: PaneId) -> bool {
        if !self.leads.values().any(|l| *l == lead) {
            return false;
        }
        if !self.folded.remove(&lead) {
            self.folded.insert(lead);
        }
        true
    }

    /// `pane` is being gone to: its team unfolds if it was folded away.
    pub fn show(&mut self, pane: PaneId) {
        if let Some(lead) = self.lead_of(pane) {
            self.folded.remove(&lead);
        }
    }

    /// `member` carries on alone.
    pub fn leave(&mut self, member: PaneId) {
        self.leads.remove(&member);
        self.tidy();
    }

    /// Where, among `tabs`, a tab opened for `by`'s team goes: after the
    /// lead and the members beside it.
    pub fn place(&self, tabs: &[PaneId], by: PaneId) -> usize {
        let lead = self.lead_of(by).unwrap_or(by);
        let Some(at) = tabs.iter().position(|t| *t == lead) else { return tabs.len() };
        at + 1 + tabs[at + 1..].iter().take_while(|t| self.lead_of(**t) == Some(lead)).count()
    }

    /// `pane` is gone: as a member it leaves; as a lead its team ends.
    pub fn forget(&mut self, pane: PaneId) {
        self.leads.retain(|member, lead| *member != pane && *lead != pane);
        self.tidy();
    }
}

impl Teams {
    /// A team with nobody left in it is not folded.
    fn tidy(&mut self) {
        let leads = &self.leads;
        self.folded.retain(|lead| leads.values().any(|l| l == lead));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_rebinds_nonadjacent_members_and_folded_teams_to_new_panes() {
        let mut original = Teams::default();
        original.join(PaneId(9), PaneId(4));
        original.join(PaneId(8), PaneId(9));
        original.join(PaneId(12), PaneId(7));
        original.toggle_fold(PaneId(4));
        let saved = original.snapshot([8, 7, 4, 12, 9].into_iter().map(PaneId));
        let mut restored = Teams::default();
        let opened = [80, 81, 82, 83, 84].map(|n| Some(PaneId(n)));
        restored.restore(&saved, &opened);
        assert_eq!(restored.members(PaneId(82)), vec![PaneId(80), PaneId(84)]);
        assert!(restored.is_hidden(PaneId(80)));
        assert_eq!(restored.lead_of(PaneId(83)), Some(PaneId(81)));
        assert!(!restored.is_hidden(PaneId(83)));
        assert_eq!(restored.snapshot(opened.into_iter().flatten()), saved);
        restored.show(PaneId(84));
        assert!(!restored.is_hidden(PaneId(80)));
    }

    #[test]
    fn failed_spawns_do_not_shift_members_onto_other_teams() {
        let saved = [SavedTeam { lead: 1, members: vec![0, 2], folded: true }];
        let mut restored = Teams::default();
        restored.restore(&saved, &[Some(PaneId(8)), None, Some(PaneId(9))]);
        assert!(restored.leads.is_empty());
        restored.restore(&saved, &[None, Some(PaneId(13)), Some(PaneId(14))]);
        assert_eq!(restored.members(PaneId(13)), vec![PaneId(14)]);
        assert!(restored.is_hidden(PaneId(14)));
    }

    #[test]
    fn tabs_opened_for_a_team_follow_one_lead() {
        let (lead, a, b, c, other) = (PaneId(1), PaneId(2), PaneId(3), PaneId(4), PaneId(9));
        let mut teams = Teams::default();
        teams.join(b, lead);
        teams.join(a, lead);
        assert_eq!((teams.lead_of(a), teams.lead_of(lead), teams.lead_of(other)), (Some(lead), None, None));
        assert_eq!(teams.members(lead), vec![a, b]);
        // A member that opens a tab adds to the same team: one lead, no tree.
        teams.join(c, a);
        assert_eq!(teams.lead_of(c), Some(lead));
        assert_eq!(teams.members(lead), vec![a, b, c]);
        assert!(teams.members(a).is_empty());
        // A member closing leaves; the lead closing ends the team.
        teams.forget(b);
        assert_eq!(teams.members(lead), vec![a, c]);
        teams.forget(lead);
        assert_eq!((teams.lead_of(a), teams.lead_of(c)), (None, None));
        // Nobody joins itself.
        teams.join(a, a);
        assert_eq!(teams.lead_of(a), None);
    }

    #[test]
    fn a_team_folds_into_its_lead_and_opens_for_a_member() {
        let (lead, a, b, other) = (PaneId(1), PaneId(2), PaneId(3), PaneId(9));
        let mut teams = Teams::default();
        teams.join(a, lead);
        teams.join(b, lead);
        assert!(!teams.is_hidden(a));
        // Only a lead folds.
        assert!(!teams.toggle_fold(other) && !teams.toggle_fold(a));
        assert!(teams.toggle_fold(lead));
        assert!(teams.is_folded(lead) && teams.is_hidden(a) && teams.is_hidden(b) && !teams.is_hidden(lead));
        // Going to a member opens its team; going elsewhere leaves it be.
        teams.show(other);
        teams.show(lead);
        assert!(teams.is_folded(lead));
        teams.show(b);
        assert!(!teams.is_folded(lead) && !teams.is_hidden(a));
        // A new member is seen arriving, and a team that ends is not kept folded.
        teams.toggle_fold(lead);
        teams.join(PaneId(4), lead);
        assert!(!teams.is_folded(lead));
        teams.toggle_fold(lead);
        teams.forget(a);
        teams.forget(b);
        teams.forget(PaneId(4));
        assert!(!teams.is_folded(lead) && !teams.toggle_fold(lead));
        // A member can leave and carry on alone.
        teams.join(a, lead);
        teams.leave(a);
        assert_eq!((teams.lead_of(a), teams.members(lead)), (None, vec![]));
    }

    #[test]
    fn each_team_keeps_a_colour_of_its_own() {
        let mut teams = Teams::default();
        teams.join(PaneId(2), PaneId(1));
        teams.join(PaneId(11), PaneId(10));
        teams.join(PaneId(3), PaneId(1));
        let (first, second) = (teams.hue(PaneId(1)), teams.hue(PaneId(10)));
        assert_ne!(first, second);
        // Kept as members come and go; a new team takes the next.
        teams.forget(PaneId(2));
        assert_eq!(teams.hue(PaneId(1)), first);
        teams.join(PaneId(21), PaneId(20));
        assert!(![first, second].contains(&teams.hue(PaneId(20))));
    }

    #[test]
    fn members_tabs_go_after_their_lead() {
        let (lead, a, b, x) = (PaneId(1), PaneId(2), PaneId(3), PaneId(7));
        let mut teams = Teams::default();
        // No members yet: right after the lead.
        assert_eq!(teams.place(&[lead, x], lead), 1);
        teams.join(a, lead);
        assert_eq!(teams.place(&[lead, a, x], lead), 2);
        teams.join(b, lead);
        // A member opening a tab adds it at the team's end too.
        assert_eq!(teams.place(&[x, lead, a, b], a), 4);
        // Only the run beside the lead counts: one dragged away is not followed.
        assert_eq!(teams.place(&[lead, a, x, b], lead), 2);
        // A lead that is not there: at the end.
        assert_eq!(teams.place(&[x], lead), 1);
    }
}
