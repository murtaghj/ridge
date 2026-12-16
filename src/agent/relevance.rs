//! Local matching over at most fifty reviewed entries per project. The same
//! vocabulary is used for the UI and provider lookup, never over raw history.
use super::memory::{Kept, Memory, Project};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub id: u64,
    pub possible_conflict: bool,
}

#[derive(Default)]
struct Terms {
    subject: Vec<String>,
    direction: Option<(&'static str, bool)>,
    ambiguous: bool,
}

#[derive(Clone, Copy)]
enum Mode {
    Suggestion,
    Incident,
    Query,
}

impl Terms {
    fn parse(text: &str) -> Self {
        let mut out = Self::default();
        let lower = text.to_lowercase().replace('’', "'");
        // In "No, enable it" the opening reply doesn't negate the directive.
        let lower = lower.trim_start().strip_prefix("no,").unwrap_or(&lower);
        let mut negative = false;
        for word in lower.split(|c: char| !c.is_alphanumeric() && c != '\'') {
            if word.is_empty() {
                continue;
            }
            if matches!(word, "don't" | "not" | "never" | "avoid" | "without" | "no") {
                out.ambiguous |= negative;
                negative = true;
                continue;
            }
            if matches!(
                word,
                "or" | "except"
                    | "unless"
                    | "if"
                    | "but"
                    | "instead"
                    | "only"
                    | "when"
                    | "shouldn't"
            ) {
                out.ambiguous = true;
                continue;
            }
            let verb = match word {
                "enable" | "disable" => Some(("enable", (word == "enable") != negative)),
                "allow" | "disallow" | "forbid" => Some(("allow", (word == "allow") != negative)),
                "use" => Some(("use", !negative)),
                "keep" | "remove" | "drop" => Some(("keep", (word == "keep") != negative)),
                _ => None,
            };
            if let Some(direction) = verb {
                if out.direction.replace(direction).is_some() {
                    out.ambiguous = true;
                }
                negative = false;
                continue;
            }
            if matches!(
                word,
                "the"
                    | "and"
                    | "for"
                    | "from"
                    | "with"
                    | "into"
                    | "that"
                    | "this"
                    | "these"
                    | "those"
                    | "should"
                    | "shall"
                    | "would"
                    | "could"
                    | "can"
                    | "may"
                    | "must"
                    | "need"
                    | "needs"
                    | "want"
                    | "does"
                    | "have"
                    | "has"
                    | "all"
                    | "your"
                    | "you"
                    | "our"
                    | "what"
                    | "which"
                    | "where"
                    | "how"
                    | "are"
                    | "was"
                    | "will"
                    | "using"
                    | "please"
                    | "new"
                    | "old"
                    | "project"
                    | "before"
                    | "after"
                    | "about"
                    | "now"
                    | "still"
                    | "continue"
                    | "always"
                    | "rather"
                    | "just"
                    | "going"
                    | "there"
                    | "any"
            ) {
                continue;
            }
            if word.chars().count() < 3
                && !matches!(word, "id" | "db" | "ui" | "ci" | "ip" | "go" | "os")
            {
                continue;
            }
            let stem = if let Some(base) = word.strip_suffix("ies")
                && base.len() >= 2
                && !matches!(word, "series" | "species")
            {
                format!("{base}y")
            } else if word.len() > 3 && !["ss", "is", "us", "ies"].iter().any(|s| word.ends_with(s))
                || word == "ids"
            {
                word.strip_suffix('s').unwrap_or(word).to_owned()
            } else {
                word.to_owned()
            };
            if !out.subject.contains(&stem) {
                out.subject.push(stem);
            }
        }
        out
    }

    // Two distinct subject words must carry an incident match. Boilerplate
    // from a failed command and numeric exit codes don't count.
    fn incident_terms(&mut self) {
        self.subject.retain(|s| {
            s.chars().any(char::is_alphabetic)
                && !matches!(
                    s.as_str(),
                    "error"
                        | "fail"
                        | "failed"
                        | "failing"
                        | "failure"
                        | "timeout"
                        | "timed"
                        | "out"
                        | "connection"
                        | "exception"
                        | "test"
                        | "exit"
                        | "exited"
                        | "command"
                        | "code"
                        | "status"
                        | "process"
                        | "request"
                        | "invalid"
                        | "returned"
                        | "run"
                        | "running"
                        | "unable"
                        | "unexpected"
                        | "crash"
                        | "crashe" // "crashes" after stripping the final s
                        | "crashed"
                        | "issue"
                        | "problem"
                        | "network"
                        | "check"
                )
        });
    }

    fn score(&self, other: &Self, mode: Mode) -> Option<(bool, usize)> {
        if self.subject.is_empty() {
            return None;
        }
        let common = self
            .subject
            .iter()
            .filter(|s| other.subject.contains(s))
            .count();
        let relevant = match mode {
            Mode::Suggestion => {
                common >= 2
                    || self
                        .subject
                        .iter()
                        .any(|s| s.len() >= 7 && other.subject.contains(s))
            }
            Mode::Incident => common >= 2,
            Mode::Query => common >= 2 && common * 2 >= self.subject.len(),
        };
        if !relevant {
            return None;
        }
        // Shared terms suggest relevance. Only opposing explicit directives
        // with the same subject justify flagging a *possible* conflict.
        let conflict = !self.ambiguous
            && !other.ambiguous
            && common == self.subject.len()
            && common == other.subject.len()
            && self
                .direction
                .zip(other.direction)
                .is_some_and(|((a, x), (b, y))| a == b && x != y);
        Some((conflict, common * 100 + common * 100 / other.subject.len()))
    }
}

pub(crate) struct Corpus<'a>(Vec<(&'a Kept, Terms)>);

impl<'a> Corpus<'a> {
    pub fn new(m: &'a Memory, p: &Project) -> Self {
        Self(
            m.kept
                .iter()
                .rev()
                .filter(|k| k.project == *p)
                .map(|k| (k, Terms::parse(&k.text)))
                .collect(),
        )
    }
    pub fn related(&self, source: Option<u64>, text: &str, incident: bool) -> Vec<Match> {
        if self.0.is_empty() {
            return vec![];
        }
        let mut terms = Terms::parse(text);
        let mode = if incident {
            terms.incident_terms();
            Mode::Incident
        } else {
            Mode::Suggestion
        };
        let mut matches: Vec<_> = self
            .0
            .iter()
            .filter(|(k, _)| Some(k.id) != source && (!incident || k.lesson))
            .filter_map(|(k, other)| {
                let (conflict, score) = terms.score(other, mode)?;
                Some((
                    score,
                    Match {
                        id: k.id,
                        possible_conflict: conflict && !k.lesson,
                    },
                ))
            })
            .collect();
        matches.sort_by_key(|(score, m)| std::cmp::Reverse((m.possible_conflict, *score)));
        matches.into_iter().take(3).map(|(_, m)| m).collect()
    }
}

impl Memory {
    pub(super) fn ranked<'a>(&'a self, p: &Project, term: &str) -> Vec<&'a Kept> {
        let term = term.trim().to_lowercase();
        let terms = Terms::parse(&term);
        let mut entries: Vec<_> = self
            .kept
            .iter()
            .rev()
            .filter(|k| k.project == *p)
            .filter_map(|k| {
                let score = if k.text.to_lowercase().contains(&term) {
                    usize::MAX
                } else {
                    let other = Terms::parse(&k.text);
                    if terms.subject.len() == 1
                        && term.chars().all(char::is_alphanumeric)
                        && other.subject.contains(&terms.subject[0])
                    {
                        // Match a single inflected word, e.g. retry vs retries.
                        1
                    } else {
                        terms.score(&other, Mode::Query)?.1
                    }
                };
                Some((score, k))
            })
            .collect();
        entries.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        entries.into_iter().take(5).map(|(_, k)| k).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, Terms};

    #[test]
    fn failure_vocabulary_and_codes_cannot_supply_the_second_word() {
        let lesson = Terms::parse("Webhook tests failed with connection timeout error 502");
        let mut incident = Terms::parse(
            "Webhook webhook tests failed, network connection timeouts, errors 502 and crashes",
        );
        incident.incident_terms();
        assert_eq!(incident.subject, ["webhook"]);
        assert!(incident.score(&lesson, Mode::Incident).is_none());
        assert!(incident.score(&lesson, Mode::Suggestion).is_some());
    }

    #[test]
    fn negation_qualifiers_and_plural_forms_affect_conflict_hints() {
        let kept = Terms::parse("Enable webhook retries");
        let conflict = |s| Terms::parse(s).score(&kept, Mode::Suggestion).unwrap().0;
        assert!(conflict("Disable webhook retry"));
        assert!(conflict("Don't enable webhook retries"));
        assert!(!conflict("Should I not disable webhook retries?"));
        assert!(!conflict("No, enable webhook retries"));
        assert!(conflict("No, disable webhook retries"));
        assert!(!conflict("Shouldn't we disable webhook retries?"));
        assert!(!conflict("Disable webhook retries only if asked"));
    }
}
