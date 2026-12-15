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
    if line.starts_with(['>', '"', '“', '\'', '‘', '#', '|'])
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
    // A command name can start the explanation. Reject questions inside
    // inline code without suppressing a separate request after the code.
    let preceding = &tail[..tail.len() - sentence.len()];
    if sentence.starts_with('`') || !preceding.matches('`').count().is_multiple_of(2) {
        return None;
    }
    let before = message.strip_suffix(sentence)?.trim_end();
    // The preceding line often introduces a sample CLI prompt, even when
    // the sample itself is a perfectly plausible question.
    let lead = before.trim_end_matches(['*', '_']).trim_end();
    if lead.ends_with(['?', ':']) {
        return None;
    }
    let sentence =
        sentence.strip_prefix("- ").or_else(|| sentence.strip_prefix("* ")).unwrap_or(sentence);
    let request =
        if let Some(marker) = bold { sentence.strip_prefix(marker)?.trim() } else { sentence };
    let request = ["**Quick question:** ", "**Question:** ", "Quick question: "]
        .iter()
        .find_map(|prefix| request.strip_prefix(prefix))
        .unwrap_or(request);
    (request.chars().count() <= 400 && is_request(request)).then_some((before, request))
}

pub(super) fn is_request(request: &str) -> bool {
    let words = request
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('’', "'")
        .to_ascii_lowercase();
    // An offer of extra work, or a fallback that goes ahead without us.
    if contains(
        &words,
        &[
            " unless ",
            " if you have time",
            " if you want",
            " if you'd like",
            " no need to ",
            " no reply ",
            " otherwise i'll ",
        ],
    ) {
        return false;
    }
    let sentence = words.trim_end_matches('.');
    if let Some(q) = sentence.strip_suffix('?') {
        return !q.contains('?') && (direct_question(q) || waiting(q));
    }
    if sentence.contains('?') {
        return false;
    }
    // A reason and the request can be part of one sentence. Keep the
    // whole sentence for display, only split the clause for matching.
    asks_for_reply(sentence)
        || waiting(sentence)
        || ["; ", ", so ", ", and ", ", "]
            .iter()
            .any(|sep| sentence.rsplit_once(sep).is_some_and(|(_, tail)| waiting(tail)))
}

fn starts(text: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|phrase| text.starts_with(phrase))
}

fn contains(text: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|phrase| text.contains(phrase))
}

fn direct_question(q: &str) -> bool {
    if starts(
        q,
        &[
            "should i have ",
            "should we have ",
            "can i help ",
            "can i do anything ",
            "can i suggest ",
        ],
    ) || contains(
        q,
        &[" also ", "anything else", " as well", " walk you through ", " explain how "],
    ) || q.ends_with(" too")
    {
        return false;
    }
    if starts(
        q,
        &[
            "should i ",
            "should we ",
            "shall i ",
            "shall we ",
            "can i ",
            "may i ",
            "do i have your approval ",
            "do i have your go-ahead ",
            "is it ok to ",
            "is it okay to ",
            "ok to ",
            "okay to ",
            "ok if i ",
            "okay if i ",
            "is it ok if i ",
            "is it okay if i ",
            "is it alright if i ",
            "do you want me to ",
            "want me to ",
            "would you like me to ",
            "would you prefer ",
            "do you prefer ",
            "how would you like ",
        ],
    ) {
        return true;
    }
    if let Some(rest) = q.strip_prefix("can you ").or_else(|| q.strip_prefix("could you ")) {
        return starts(
            rest.strip_prefix("please ").unwrap_or(rest),
            &[
                "confirm ",
                "choose ",
                "pick ",
                "share ",
                "provide ",
                "paste ",
                "send ",
                "tell me ",
                "let me know ",
            ],
        );
    }
    if starts(q, &["which ", "what ", "what's ", "where ", "when ", "how "]) {
        return contains(q, &[" should ", " or "])
            || starts(q, &["which ", "what is the ", "what's the ", "where is ", "where's "])
            || (!q.starts_with("how ") && q.contains(" you "));
    }
    q.starts_with("for ") && contains(q, &[", should i ", ", should we "])
        || starts(q, &["do you want ", "your call: "]) && q.contains(" or ")
}

// Bare imperatives ("Paste this in the terminal") are often instructions.
// Require a request to report back or make a specific choice.
fn asks_for_reply(words: &str) -> bool {
    let rest = words.strip_prefix("please ").unwrap_or(words);
    // "Pick one and I'll implement it" makes the next step conditional
    // on a reply. "Pick one from the menu" does not.
    if starts(rest, &["pick ", "choose ", "confirm ", "send ", "give me ", "say ", "let me know "])
        && contains(rest, &[" and i'll ", " and i can ", " and i will "])
    {
        return true;
    }
    starts(
        rest,
        &[
            "confirm before ",
            "confirm whether ",
            "confirm which ",
            "confirm you want ",
            "choose between ",
            "pick between ",
            "send me ",
            "tell me ",
            "let me know which ",
            "let me know whether ",
            "let me know what ",
            "let me know if i should ",
        ],
    )
}

fn waiting(words: &str) -> bool {
    if starts(words, &["i need you to ", "waiting for you to ", "i'm waiting for you to "])
        || starts(
            words,
            &[
                "i'm blocked ",
                "we're blocked ",
                "i'll hold ",
                "holding ",
                "i won't continue ",
                "i'll wait ",
            ],
        ) && words.contains(" until you ")
        || words.starts_with("i'll wait to hear from you")
    {
        return true;
    }
    // Match what the agent is waiting for. "Waiting for your CI job"
    // and "Waiting for your confirmation" have different owners.
    let Some(rest) = [
        "i'll wait for your ",
        "i will wait for your ",
        "i'm waiting for your ",
        "i'm waiting on your ",
        "waiting for your ",
        "waiting on your ",
        "i need your ",
        "i'll need your ",
        "awaiting your ",
        "standing by for your ",
    ]
    .iter()
    .find_map(|prefix| words.strip_prefix(prefix)) else {
        return false;
    };
    let noun = rest.split([' ', ':']).next().unwrap_or_default();
    matches!(
        noun,
        "approval"
            | "confirmation"
            | "decision"
            | "input"
            | "go-ahead"
            | "choice"
            | "answer"
            | "sign-off"
            | "reply"
            | "word"
            | "call"
    ) && (rest == noun
        || starts(&rest[noun.len()..], &[" before ", " on ", " to ", " for ", " about ", ": "]))
}
