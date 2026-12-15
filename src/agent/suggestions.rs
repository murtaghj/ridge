//! An English reply hint for a reported final message. This has no authority
//! to request a permission, send a reply, or write a decision.
use unicode_segmentation::UnicodeSegmentation;

/// Return the lead-in, the request and any closing recommendation separately.
/// Only the request can be pinned. The caller excludes fenced code.
pub(super) fn closing_request(message: &str) -> Option<(&str, &str, &str)> {
    let message = message.trim_end();
    let (message, followup) = split_recommendation(message);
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
    // Sentence segmentation leaves clauses joined by a semicolon or
    // dash together. Keep the setup in the preview, out of a pinned ask.
    let (before, sentence) = if sentence.ends_with('?')
        && let Some((setup, question)) = sentence.rsplit_once([';', '—'])
        && !setup.contains(['?', ':', '`', '"', '“', '”'])
        && is_request(question.trim_start())
    {
        (message.strip_suffix(question)?.trim_end(), question.trim_start())
    } else {
        (before, sentence)
    };
    let sentence =
        sentence.strip_prefix("- ").or_else(|| sentence.strip_prefix("* ")).unwrap_or(sentence);
    let request =
        if let Some(marker) = bold { sentence.strip_prefix(marker)?.trim() } else { sentence };
    let request = ["**Quick question:** ", "**Question:** ", "Quick question: "]
        .iter()
        .find_map(|prefix| request.strip_prefix(prefix))
        .unwrap_or(request);
    (request.chars().count() <= 400
        && is_request(request)
        && (followup.is_empty() || asks_for_choice(request)))
    .then_some((before, request, followup))
}

/// A short recommendation can follow a real choice. Don't scan backwards
/// past another sentence, an answer, or a change of topic.
fn split_recommendation(message: &str) -> (&str, &str) {
    let tail = &message[message.ceil_char_boundary(message.len().saturating_sub(512))..];
    let Some((_, rest)) = tail.rsplit_once('?') else {
        return (message, "");
    };
    let rest = rest.strip_prefix("**").or_else(|| rest.strip_prefix("__")).unwrap_or(rest);
    if rest.is_empty() || rest.len() > 480 || !rest.starts_with(char::is_whitespace) {
        return (message, "");
    }
    let line = rest.trim();
    if line.is_empty() || line.contains(['\r', '\n']) || line.unicode_sentences().nth(1).is_some() {
        return (message, "");
    }
    let words = line.replace('’', "'").to_ascii_lowercase();
    let alternative = words.starts_with("i can ") && words.contains(" or ");
    if (alternative
        || starts(
            &words,
            &[
                "i'd recommend ",
                "i recommend ",
                "i'd suggest ",
                "i'd prefer ",
                "i'd lean ",
                "i'd go with ",
                "i'd pick ",
                "i'd put ",
                "my recommendation ",
                "my pick ",
                "if so, i'll ",
                "if so, i can ",
                "or if you'd rather ",
                "or tell me which ",
                "or tell me what ",
                "say go and i'll ",
                "if so, tell me ",
                "tell me once ",
            ],
        ))
        && !contains(&words, &[" already ", " went ahead ", " no need ", " unless "])
    {
        return (message[..message.len() - rest.len()].trim_end(), line);
    }
    (message, "")
}

pub(super) fn matches_preview(text: &str, request: &str) -> bool {
    if request.is_empty() || !is_request(request) {
        return false;
    }
    text.ends_with(request)
        || (request.ends_with('?')
            && asks_for_choice(request)
            && split_recommendation(text).0.ends_with(request))
}

// A recommendation may answer a factual question. Require a choice
// or a direct request to the reader before looking past it.
fn asks_for_choice(request: &str) -> bool {
    let words = request.to_ascii_lowercase();
    starts(&words, &["should ", "shall ", "can i ", "may i ", "want me ", "does that "])
        || contains(&words, &[" you ", " or ", " should "])
}

fn is_request(request: &str) -> bool {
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
    // A constraint can precede the request. Apply the same checks for
    // casual offers to both standalone and qualified questions.
    let q = q
        .rsplit_once(", but ")
        .map(|(_, clause)| clause)
        .filter(|clause| starts(clause, &["may i ", "can i "]))
        .unwrap_or(q);
    // In "A only, or B too?" the extra scope is the choice itself.
    let scope_choice = q.contains(" only, or ") || q.contains(" only or ");
    if starts(
        q,
        &[
            "should i have ",
            "should we have ",
            "can i help ",
            "may i help ",
            "what else can i help ",
            "can i do anything ",
            "can i suggest ",
        ],
    ) || q.ends_with(" ask you something else")
        || q.ends_with(" ask something else")
        || contains(q, &["anything else", " walk you through ", " explain how ", " as a bonus"])
        || (!scope_choice && (contains(q, &[" also ", " as well"]) || q.ends_with(" too")))
    {
        return false;
    }
    if scope_choice || asks_for_confirmation(q) || (q.starts_with("should ") && q.contains(" or "))
    {
        return true;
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
            "am i allowed to ",
            "do you approve ",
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
            "do you want the ",
            "do you want it ",
            "do you want them ",
            "want it ",
            "want them ",
            "want me to ",
            "would you like me to ",
            "would you prefer ",
            "would you rather ",
            "do you prefer ",
            "how would you like ",
            "how do you want ",
        ],
    ) {
        return true;
    }
    if let Some(rest) = q.strip_prefix("can you ").or_else(|| q.strip_prefix("could you ")) {
        let rest = rest.strip_prefix("please ").unwrap_or(rest);
        return rest == "clarify"
            || starts(
                rest,
                &[
                    "confirm ",
                    "choose ",
                    "pick ",
                    "share ",
                    "provide ",
                    "describe ",
                    "clarify ",
                    "show me ",
                    "paste ",
                    "send ",
                    "tell me ",
                    "let me know ",
                ],
            );
    }
    if starts(q, &["which ", "what ", "what's ", "where ", "when ", "how "]) {
        return contains(q, &[" should ", " or ", " does your "])
            || q.starts_with("where can i find ")
            || starts(q, &["which ", "what is the ", "what's the ", "where is ", "where's "])
            || (!q.starts_with("how ") && q.contains(" you "));
    }
    q.starts_with("for ") && contains(q, &[", should i ", ", should we ", ", would you rather "])
        || q.contains(", or would you rather ")
        || starts(q, &["do you want ", "your call: "]) && q.contains(" or ")
}

fn asks_for_confirmation(q: &str) -> bool {
    matches!(q, "do you want both" | "do you want that")
        || starts(
            q,
            &[
                "are you happy with ",
                "are you ok with ",
                "are you okay with ",
                "is that what you meant",
                "is that what you had in mind",
                "is that alright with you",
            ],
        )
        || starts(q, &["does this ", "does that ", "does the "])
            && contains(
                q,
                &[
                    " what you want",
                    " where you want ",
                    " what you had in mind",
                    " sound right",
                    " feel right",
                    " look right",
                ],
            )
        || q.starts_with("do you have ") && q.contains(" in mind")
}

// Bare imperatives ("Paste this in the terminal") are often instructions.
// Require a request to report back or make a specific choice.
fn asks_for_reply(words: &str) -> bool {
    let rest = words.strip_prefix("please ").unwrap_or(words);
    // "Pick one and I'll implement it" makes the next step conditional
    // on a reply. "Pick one from the menu" does not.
    if starts(
        rest,
        &[
            "pick ",
            "choose ",
            "confirm ",
            "approve ",
            "reply with ",
            "send ",
            "give me ",
            "say ",
            "let me know ",
        ],
    ) && contains(rest, &[" and i'll ", " and i can ", " and i will ", " so i can "])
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
    if let Some((condition, action)) = words.split_once(", ")
        && starts(action, &["i'll ", "i can ", "i will "])
        && (matches!(condition, "with your go-ahead" | "with your approval" | "with your ok")
            || condition.strip_prefix("once you ").is_some_and(|clause| {
                matches!(
                    clause.split_whitespace().next(),
                    Some("approve" | "confirm" | "choose" | "decide")
                )
            }))
    {
        return true;
    }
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
        "i still need your ",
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
