//! Private project history. Only the current reviewed wording goes to tools.
use super::{
    inbox::{Kind, Record},
    memory::{Kept, Memory, Origin, Project, valid_text},
};
use serde::{Deserialize, Serialize};

const HISTORY: usize = 10;
const MAX_LINKS: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Relation {
    Related,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Link {
    left: u64,
    right: u64,
    relation: Relation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Previous {
    pub owner: u64,
    pub original: u64,
    pub text: String,
    pub at: u64,
    pub via: Origin,
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connections {
    links: Vec<Link>,
    prior: Vec<Previous>,
    // Keep the pointer for as long as its source remains in History, even
    // after the older wording has fallen out of the ten-version window.
    #[serde(default)]
    successors: std::collections::BTreeMap<u64, u64>,
}

impl Connections {
    pub fn history(&self, id: u64) -> impl Iterator<Item = &Previous> {
        self.prior.iter().rev().filter(move |v| v.owner == id)
    }

    pub fn successor(&self, id: u64) -> Option<u64> {
        self.successors.get(&id).copied()
    }

    pub fn pairs(&self) -> impl Iterator<Item = (u64, u64, Relation)> + '_ {
        self.links.iter().map(|l| (l.left, l.right, l.relation))
    }

    pub fn versions(&self) -> impl Iterator<Item = u64> + '_ {
        self.prior.iter().map(|p| p.owner)
    }

    pub fn for_item(&self, id: u64) -> impl Iterator<Item = (u64, Relation)> + '_ {
        self.links.iter().filter_map(move |l| {
            if l.left == id {
                Some((l.right, l.relation))
            } else if l.right == id {
                Some((l.left, l.relation))
            } else {
                None
            }
        })
    }

    pub(super) fn remove(&mut self, id: u64) {
        self.links.retain(|l| l.left != id && l.right != id);
        self.prior.retain(|v| v.owner != id && v.original != id);
        self.successors.retain(|_, owner| *owner != id);
    }

    pub(super) fn archive(&mut self, owner: u64, old: &Kept) {
        // A changed statement requires fresh judgement about conflicts.
        self.links.retain(|l| {
            if owner != old.id {
                return l.left != old.id && l.right != old.id;
            }
            l.relation != Relation::Conflict || (l.left != owner && l.right != owner)
        });
        if owner != old.id {
            for successor in self.successors.values_mut() {
                if *successor == old.id {
                    *successor = owner;
                }
            }
            self.successors.insert(old.id, owner);
        }
        for v in &mut self.prior {
            if v.owner == old.id {
                v.owner = owner;
            }
        }
        self.prior.push(Previous {
            owner,
            original: old.id,
            text: old.text.clone(),
            at: old.at,
            via: old.via,
        });
        let mut count = 0;
        // Keep the most recent ten steps in the order the user made them.
        self.prior.reverse();
        self.prior.retain(|v| {
            if v.owner != owner {
                return true;
            }
            count += 1;
            count <= HISTORY
        });
        self.prior.reverse();
    }

    pub(super) fn valid(&self, kept: &[Kept]) -> bool {
        use std::collections::{HashMap, HashSet};
        let legal = |id| id > 0 && id < i64::MAX as u64;
        let mut pairs = HashSet::new();
        let mut counts = HashMap::new();
        let owners: HashSet<_> = kept.iter().map(|k| k.id).collect();
        self.links.len() <= MAX_LINKS
            && self
                .successors
                .iter()
                .all(|(old, new)| legal(*old) && !owners.contains(old) && owners.contains(new))
            && self.links.iter().all(|l| {
                legal(l.left)
                    && legal(l.right)
                    && l.left < l.right
                    && pairs.insert((l.left, l.right))
            })
            && self.prior.iter().all(|v| {
                let n = counts.entry(v.owner).or_insert(0);
                *n += 1;
                *n <= HISTORY
                    && legal(v.original)
                    && owners.contains(&v.owner)
                    && (v.owner == v.original || !owners.contains(&v.original))
                    && valid_text(&v.text)
            })
    }
}

impl Memory {
    // History can be cleared independently. Never reuse an ID still referenced here.
    pub(super) fn high_water(&self) -> u64 {
        self.kept
            .iter()
            .map(|k| k.id)
            .chain(self.connections.links.iter().map(|l| l.right))
            .chain(self.connections.successors.keys().copied())
            .chain(self.connections.prior.iter().map(|v| v.original))
            .max()
            .unwrap_or_default()
    }

    pub fn saved(&self, p: &Project, id: u64) -> Option<&Kept> {
        self.kept.iter().find(|k| k.id == id && k.project == *p)
    }

    pub(super) fn connect(
        &mut self,
        p: &Project,
        a: u64,
        b: u64,
        relation: Option<Relation>,
        records: &[Record],
    ) -> Result<(), &'static str> {
        let kind = |id| {
            self.saved(p, id)
                .map(|k| if k.lesson { Kind::Incident } else { Kind::Decision })
                .or_else(|| {
                    records
                        .iter()
                        .find(|r| r.id == id && r.project.as_ref() == Some(p))
                        .map(|r| r.kind)
                })
        };
        let (Some(x), Some(y)) = (kind(a), kind(b)) else {
            return Err("That entry is no longer available in this project.");
        };
        if a == b || !self.enabled(p) || !p.current() {
            return Err("Project or entry changed. Reopen Needs You.");
        }
        if relation == Some(Relation::Conflict) && (x != Kind::Decision || y != Kind::Decision) {
            return Err("Only two decisions can be marked as conflicting.");
        }
        let left = a.min(b);
        let right = a.max(b);
        let links = &mut self.connections.links;
        links.retain(|l| l.left != left || l.right != right);
        if let Some(relation) = relation {
            // Forget dangling links when adding a new one. Never retain a log entry for a link.
            let live: std::collections::HashSet<_> =
                records.iter().map(|r| r.id).chain(self.kept.iter().map(|k| k.id)).collect();
            links.retain(|l| live.contains(&l.left) && live.contains(&l.right));
            if links.len() >= MAX_LINKS {
                return Err("Link limit reached. Remove a link first.");
            }
            links.push(Link { left, right, relation });
        }
        Ok(())
    }

    pub(super) fn supersede(
        &mut self,
        p: &Project,
        current: u64,
        old: u64,
        records: &[Record],
    ) -> Result<(), &'static str> {
        if current == old
            || !self.enabled(p)
            || !p.current()
            || ![current, old].into_iter().all(|id| self.saved(p, id).is_some_and(|k| !k.lesson))
        {
            return Err("Choose two different kept decisions in the same project.");
        }
        let index = self.kept.iter().position(|k| k.id == old).unwrap();
        self.connections.archive(current, &self.kept.remove(index));
        let retained: std::collections::HashSet<_> = records.iter().map(|r| r.id).collect();
        self.connections.successors.retain(|id, _| retained.contains(id));
        Ok(())
    }
}
