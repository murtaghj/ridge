//! An English reply hint for a reported final message. This has no authority
//! to request a permission, send a reply, or write a decision.
use unicode_segmentation::UnicodeSegmentation;

/// Return the lead-in, the request and any short explanation separately.
/// Only the request can be pinned. The caller excludes fenced code.
pub(super) fn closing_request(message: &str) -> Option<(&str, &str, &str)> {
    let message = message.trim_end();
    if let Some((before, request)) = last_request(message) {
        return Some((before, request, ""));
    }
    let (head, note) = split_followup(message)?;
    let (before, request) = last_request(head)?;
    supports_request(request, note).then_some((before, request, note))
}

fn last_request(message: &str) -> Option<(&str, &str)> {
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
    (request.chars().count() <= 400 && is_request(request)).then_some((before, request))
}

/// Try the preceding request only when the final sentence is supporting
/// context. Keep the scan bounded even when a turn contains a long log.
fn split_followup(message: &str) -> Option<(&str, &str)> {
    let tail = &message[message.ceil_char_boundary(message.len().saturating_sub(512))..];
    // A request can also end in a period. Skip the one ending the note.
    let split = tail.rfind('?').or_else(|| tail.trim_end_matches('.').rfind('.'))?;
    let suffix = &tail[split + 1..];
    let rest = suffix.strip_prefix("**").or_else(|| suffix.strip_prefix("__")).unwrap_or(suffix);
    if !rest.starts_with(char::is_whitespace) || rest.lines().count() > 2 {
        return None;
    }
    let note = rest.trim_start();
    let head = message.strip_suffix(note)?.trim_end();
    Some((head, note))
}

// An agent often explains the effect of its proposed action after asking.
// Keep that line as context, provided it doesn't resolve the question.
fn supports_request(request: &str, note: &str) -> bool {
    if note.is_empty()
        || note.len() > 480
        || note.contains(['\r', '\n', '?'])
        || note.starts_with(['>', '#', '|', '`', '"', '“'])
        || note.unicode_sentences().nth(1).is_some()
    {
        return false;
    }
    let words = note.replace('’', "'").to_ascii_lowercase();
    if resolved_or_optional(&words) {
        return false;
    }

    // Evidence that a value is still missing also distinguishes a factual
    // question from an FAQ entry followed by the answer.
    if starts(
        &words,
        &[
            "i can't ",
            "i cannot ",
            "i couldn't ",
            "i didn't find ",
            "i'm blocked ",
            "blocked on ",
            "waiting on you",
            "please let me know",
            "once i have ",
        ],
    ) || contains(
        &words,
        &[
            " depends on ",
            " determines ",
            " so i need ",
            " so i can't ",
            " once you ",
            " until you ",
            " has no ",
            " isn't in ",
            " without your ",
        ],
    ) {
        return true;
    }
    if !request.ends_with('?') {
        return false;
    }
    // Stronger questions address a person, seek permission or present
    // alternatives. Don't require the explanation to use a stock phrase.
    let q = request.to_ascii_lowercase();
    let direct = starts(
        &q,
        &[
            "should ",
            "shall ",
            "can i ",
            "may i ",
            "want me ",
            "does that ",
            "ok to ",
            "okay to ",
            "mind if i ",
        ],
    ) || contains(&q, &[" you ", " your ", " or ", " should ", " supposed to "]);
    if direct {
        return words.split_whitespace().count() >= 3;
    }
    contains(&words, &[" would ", " requires ", " different ", " both "])
        || starts(&words, &["neither ", "both ", "i'll "])
}

fn resolved_or_optional(words: &str) -> bool {
    // A past action ("I deployed it", "it worked") can settle a question
    // without an explicit yes or no. Keep "I need ..." as a live request.
    let mut terms = words.split_whitespace();
    if matches!(terms.next(), Some("i" | "we" | "it"))
        && terms.next().is_some_and(|verb| verb != "need" && verb.ends_with("ed"))
    {
        return true;
    }
    let tokens = words.split(|c: char| !c.is_ascii_alphabetic()).filter(|s| !s.is_empty());
    tokens.enumerate().any(|(i, w)| {
        (i == 0 && matches!(w, "yes" | "no" | "nope" | "done" | "fixed" | "use"))
            || matches!(
                w,
                "answered"
                    | "cancelled"
                    | "canceled"
                    | "resolved"
                    | "already"
                    | "chose"
                    | "picked"
                    | "decided"
                    | "optional"
                    | "unless"
                    | "completed"
                    | "handled"
                    | "finished"
                    | "failed"
                    | "succeeded"
                    | "stopped"
                    | "rejected"
            )
    }) || starts(
        words,
        &[
            "i did ",
            "i found ",
            "i went ",
            "i ran ",
            "it was ",
            "the answer ",
            "i can't,",
            "i cannot,",
            "i won't,",
            "i've ",
            "we've ",
            "i have now ",
            "i'll go ahead ",
            "i'll proceed ",
            "i'll assume ",
        ],
    ) || contains(
        words,
        &[
            " went ahead ",
            " went live",
            " said no",
            " is complete",
            " is fine",
            "no need ",
            "no action",
            "no reply",
            "never mind",
            "you approved",
            "so i won't",
            "not needed",
            "no longer ",
            "no decision",
            "feel free",
            "no worries",
        ],
    )
}

pub(super) fn matches_preview(text: &str, request: &str) -> bool {
    if request.is_empty() || !is_request(request) {
        return false;
    }
    let Some((before, tail)) = text.rsplit_once(request) else { return false };
    (before.is_empty() || before.ends_with(' '))
        && (tail.is_empty()
            || tail.strip_prefix(' ').is_some_and(|note| supports_request(request, note)))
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
    // Keep the full question on the card, including any setup clause.
    let q = if starts(q, &["for ", "before i ", "before we ", "to finish ", "to proceed "]) {
        q.split_once(", ").map_or(q, |(_, ask)| ask)
    } else {
        q
    };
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
    if scope_choice || asks_for_confirmation(q) || choice_question(q) {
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
            "do i have permission ",
            "mind if i ",
            "do you mind if i ",
            "do you know which ",
            "do you know what ",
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
    asks_for_detail(q)
}

fn choice_question(q: &str) -> bool {
    let Some((left, right)) = q.split_once(" or ") else { return false };
    if starts(q, &["should ", "do you want ", "your call: "])
        || q.contains(", or would you rather ")
    {
        return true;
    }
    // Terse choices can omit "which do you want?". Avoid treating a
    // sentence reporting somebody else's options as a choice.
    !q.contains([':', '"', '“', '`'])
        && (starts(left, &["keep ", "use ", "switch ", "split ", "drop ", "merge ", "skip "])
            || left.split_whitespace().count() <= 3 && right.contains(" for "))
}

fn asks_for_detail(q: &str) -> bool {
    if !starts(q, &["which ", "what ", "what's ", "where ", "when ", "how ", "who "])
        || starts(q, &["what if ", "what is the catch", "what's the catch"])
    {
        return false;
    }
    // "What version does the runner use?" asks for a value. "What
    // does it mean?" on its own is not a reliable signal.
    let asks_value = q.strip_prefix("what ").is_some_and(|value| {
        contains(value, &[" is ", " does ", " will ", " must ", " are the "])
            && !starts(value, &["does ", "is ", "was ", "did "])
    });
    asks_value
        || contains(q, &[" should ", " or ", " your "])
        || starts(
            q,
            &[
                "which ",
                "what is the ",
                "what's the ",
                "where can i find ",
                "where is ",
                "where are ",
                "where's ",
                "when is ",
            ],
        )
        || starts(q, &["how many ", "how much ", "how often "])
            && contains(q, &[" is ", " are ", " does "])
        || (!q.starts_with("how ") && q.contains(" you "))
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
    if starts(words, &["please share ", "please provide ", "please send "])
        && !contains(words, &[" with ", " when prompted", " in the form", " at the prompt"])
    {
        return true;
    }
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
            "point me to ",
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
            "let me know the ",
            "let me know which ",
            "let me know whether ",
            "let me know what ",
            "let me know if i should ",
        ],
    )
}

fn waiting(words: &str) -> bool {
    // A pause only matters here if resuming depends on the person.
    // Do not infer this from "until" or "waiting" by themselves.
    if starts(
        words,
        &[
            "i won't ",
            "i can't ",
            "i'm holding ",
            "i'm pausing ",
            "i'm stopping ",
            "i'm paused ",
            "i'll hold ",
            "i'll pause ",
            "i'll wait ",
            "paused ",
            "holding ",
        ],
    ) && !contains(words, &[" until you are ", " until you're "])
        && contains(
            words,
            &[
                " until you ",
                " until you've ",
                " until i hear from you",
                " until i hear back from you",
                " without your approval",
                " without your confirmation",
            ],
        )
    {
        return true;
    }
    if starts(
        words,
        &["i need ", "i still need ", "waiting on ", "waiting for ", "i'm waiting for "],
    ) && (words.ends_with(" from you") || contains(words, &[" from you before ", " from you: "]))
    {
        return true;
    }
    if words.starts_with("i can't ") && words.contains(" without knowing ") {
        return true;
    }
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
    if words.starts_with("i need you to know ") {
        return false;
    }
    if starts(words, &["i need you to ", "waiting for you to ", "i'm waiting for you to "])
        || starts(words, &["i'm blocked ", "we're blocked "]) && words.contains(" until you ")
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
        "i'd like your ",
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
            | "pick"
            | "okay"
            | "ok"
    ) && (rest == noun
        || starts(
            &rest[noun.len()..],
            &[" before ", " on ", " to ", " for ", " about ", ": ", " first"],
        ))
}
