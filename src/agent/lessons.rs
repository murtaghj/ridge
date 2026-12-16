//! Only a constant sentence can cross from a private fix into a draft.
//! Deliberately prefer a blank editor to guessing what fixed an incident.
use super::memory::valid_text;

const FIXES: &[(&[&str], &str)] = &[
    (
        &[
            "added row count check against manifest",
            "checked row count against manifest",
            "matched row count to manifest",
        ],
        "Check the export row count against the manifest before publishing.",
    ),
    (
        &[
            "added exponential backoff",
            "implemented exponential backoff",
        ],
        "Use exponential backoff between retries.",
    ),
    (
        &[
            "added idempotency keys to webhook retries",
            "made webhook retries idempotent",
        ],
        "Make webhook retries idempotent to prevent duplicate processing.",
    ),
    (
        &[
            "verified webhook signatures",
            "added webhook signature verification",
        ],
        "Verify webhook signatures before processing events.",
    ),
    (
        &["renewed expired tls certificate", "renewed tls certificate"],
        "Check the TLS certificate expiry and renew it before it expires.",
    ),
    (
        &["rotated expired api token", "replaced expired api token"],
        "Check the API token expiry before retrying authentication.",
    ),
    (
        &[
            "rebuilt stale dependency cache",
            "cleared stale dependency cache",
        ],
        "Check for a stale dependency cache before rebuilding it.",
    ),
    (
        &["pinned dependency version", "pinned dependency versions"],
        "Pin dependency versions for reproducible builds.",
    ),
    (
        &[
            "applied missing database migration",
            "ran missing database migrations",
        ],
        "Check for missing database migrations before deploying.",
    ),
    (
        &["regenerated lockfile", "rebuilt lockfile"],
        "Check that the lockfile matches the dependency manifest.",
    ),
];

pub(crate) fn suggestion(resolution: &str) -> Option<&'static str> {
    if resolution.contains('?') {
        return None;
    }
    let lower = resolution.to_ascii_lowercase().replace('’', "'");
    if lower.contains("n't") {
        return None;
    }
    let mut words = String::from(" ");
    for word in lower.split(|c: char| !c.is_alphanumeric()) {
        match word {
            "" | "a" | "an" | "the" => continue,
            "no" | "not" | "never" | "without" | "failed" | "unsuccessful" | "reverted"
            | "undid" | "tried" | "maybe" | "might" | "perhaps" | "possibly" | "probably"
            | "should" | "if" | "or" | "but" | "instead" | "could" | "would" | "unless"
            | "unsure" | "unclear" | "attempted" | "ineffective" | "reversed" | "rolled"
            | "cannot" | "didnt" | "nothing" | "still" | "however" | "and" | "then" | "also"
            | "plus" => return None,
            _ => {
                words.push_str(word);
                words.push(' ');
            }
        }
    }
    let mut matches = FIXES.iter().filter(|(patterns, _)| {
        patterns
            .iter()
            .any(|phrase| words.contains(&format!(" {phrase} ")))
    });
    let (_, text) = *matches.next()?;
    (matches.next().is_none() && valid_text(text)).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_fix_produces_only_its_static_sentence() {
        for &(patterns, text) in FIXES {
            for pattern in patterns {
                let resolution = format!("PRIVATE-123: {pattern} on /tmp/secret at 16:45.");
                assert_eq!(suggestion(&resolution), Some(text));
            }
        }
        assert_eq!(
            suggestion("We renewed the expired TLS certificate."),
            Some(FIXES[4].1)
        );
    }

    #[test]
    fn abstain_when_the_fix_is_unclear() {
        for text in [
            "Observed an expired TLS certificate",
            "Maybe we regenerated the lockfile",
            "We didn't rebuild it. Regenerated the lockfile?",
            "We haven't regenerated the lockfile",
            "Regenerated the lockfile but it failed",
            "Regenerated the lockfile and pinned dependency versions",
            "Pinned dependency versions. Regenerated the lockfile.",
            "Regenerated lockfile and upgraded dependencies",
            "Renewed TLS certificate. However the service still fails.",
            "Regenerated the lockfile. Rolled back the change.",
            "Regenerated lockfiles",
        ] {
            assert_eq!(suggestion(text), None, "{text}");
        }
    }
}
