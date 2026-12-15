//! An English reply hint for a reported final message. This has no authority
//! to request a permission, send a reply, or write a decision.
use unicode_segmentation::UnicodeSegmentation;

/// Only consider a closing sentence. A question followed by an explanation
/// is often the agent answering itself. The caller excludes fenced code.
pub(super) fn closing_request(message: &str) -> Option<(&str, &str)> {
    let message = message.trim_end();
    // UAX #29 can split the closing Markdown markers off after a '?',
    // so remove the matched formatting around the sentence separately.
    let bold = ["**", "__"].into_iter().find(|marker| message.ends_with(marker));
    let message = bold.and_then(|marker| message.strip_suffix(marker)).unwrap_or(message);
    let line = message.rsplit('\n').next()?;
    if line.starts_with("    ") || line.starts_with('\t') {
        return None;
    }
    let line = line.trim_start();
    if line.starts_with(['>', '"', '“', '\'', '‘', '`', '#', '|'])
        || line.split_once(". ").is_some_and(|(n, _)| n.parse::<usize>().is_ok())
    {
        return None;
    }

    // Don't segment a long build log. If we cut into a sentence, ignore it.
    let start = line.ceil_char_boundary(line.len().saturating_sub(2048));
    let tail = &line[start..];
    let sentence = tail.unicode_sentences().last()?.trim();
    if (start > 0 && sentence == tail.trim()) || !line.ends_with(sentence) {
        return None;
    }
    let before = message.strip_suffix(sentence)?.trim_end();
    let lead = before[before.ceil_char_boundary(before.len().saturating_sub(48))..].to_ascii_lowercase();
    if lead.trim_end_matches(['*', '_']).ends_with('?')
        || [
            "example:",
            "examples:",
            "e.g.:",
            "sample:",
            "quoted text:",
            "prompt:",
            "ask:",
            "asks:",
            "asked:",
        ]
        .iter()
        .any(|label| lead.ends_with(label))
    {
        return None;
    }
    let sentence = sentence
        .strip_prefix("- ")
        .or_else(|| sentence.strip_prefix("* "))
        .unwrap_or(sentence);
    let request = if let Some(marker) = bold {
        sentence.strip_prefix(marker)?.trim()
    } else {
        sentence
    };
    (request.chars().count() <= 400 && is_request(request)).then_some((before, request))
}

pub(super) fn is_request(request: &str) -> bool {
    let words = request
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('’', "'")
        .to_ascii_lowercase();
    let direct = words.strip_suffix('?').is_some_and(|question| {
        !question.contains('?')
            && !question.starts_with("should i have ")
            && !question.starts_with("should we have ")
            && !question.contains(" also ")
            && !question.contains("anything else")
            && ([
                "should i ",
                "should we ",
                "shall i ",
                "shall we ",
                "do you want me to ",
                "would you like me to ",
                "would you prefer ",
                "do you prefer ",
                "can you confirm ",
                "could you confirm ",
                "can i proceed",
                "may i proceed",
            ]
            .iter()
            .any(|prefix| question.starts_with(prefix))
                || (question.starts_with("which ") || question.starts_with("what "))
                    && [
                        " would you prefer",
                        " do you prefer",
                        " do you want",
                        " should i ",
                        " should we ",
                    ]
                    .iter()
                    .any(|phrase| question.contains(phrase)))
    });
    let waiting = [
        "i'll wait for your ",
        "i will wait for your ",
        "i'm waiting for your ",
        "waiting for your ",
    ]
    .iter()
    .filter_map(|prefix| words.strip_prefix(prefix))
    .any(|rest| {
        ["approval", "confirmation", "decision", "input", "go-ahead"]
            .iter()
            .any(|noun| {
                rest.trim_end_matches('.') == *noun
                    || rest.strip_prefix(noun).is_some_and(|s| s.starts_with(" before "))
            })
    });
    direct || waiting
}
