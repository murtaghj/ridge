//! What an agent says it has used: its context window, the session's
//! cost, and the plan's limits. Claude Code reports all of it to its
//! status line command, which the add-on passes on (`ridge statusline`).

use serde_json::{Value, json};

/// One of the plan's limits: how much is used, and when it starts over
/// (seconds since 1970).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Limit {
    pub used_pct: u8,
    pub resets_at: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Usage {
    pub total_tokens: Option<u64>,
    /// How full the context window is.
    pub context_pct: Option<u8>,
    pub cost_usd: Option<f64>,
    pub model: Option<String>,
    pub five_hour: Option<Limit>,
    pub seven_day: Option<Limit>,
}

/// The event name a passed-on status line report travels under.
pub const EVENT: &str = "StatusLine";

/// The report Claude Code gives its status line, cut down to what Ridge
/// shows and shaped like a hook report. `None` if it isn't one.
pub fn compact_statusline(json: &str) -> Option<String> {
    let report: Value = serde_json::from_str(json).ok()?;
    report.as_object()?;
    let pct = |value: &Value| value.as_f64().map(|p| p.clamp(0.0, 100.0) as u8);
    let limit = |name: &str| {
        let limit = report.get("rate_limits")?.get(name)?;
        Some(json!({ "used": pct(limit.get("used_percentage")?)?, "resets_at": limit.get("resets_at").and_then(Value::as_u64) }))
    };
    let small = json!({
        "hook_event_name": EVENT,
        "session_id": report.get("session_id").and_then(Value::as_str),
        "usage": {
            "context": report.get("context_window").and_then(|c| c.get("used_percentage")).and_then(pct),
            "cost": report.get("cost").and_then(|c| c.get("total_cost_usd")).and_then(Value::as_f64),
            "model": report.get("model").and_then(|m| m.get("display_name")).and_then(Value::as_str).map(|m| m.chars().take(40).collect::<String>()),
            "five_hour": limit("five_hour"),
            "seven_day": limit("seven_day"),
        },
    });
    Some(small.to_string())
}

/// The usage in a passed-on report (see [`compact_statusline`]).
pub fn usage_from_report(json: &str) -> Option<Usage> {
    let report: Value = serde_json::from_str(json).ok()?;
    if report.get("hook_event_name")?.as_str()? != EVENT {
        return None;
    }
    let usage = report.get("usage")?;
    let pct = |value: &Value| value.as_u64().map(|p| p.min(100) as u8);
    let limit = |name: &str| {
        let limit = usage.get(name)?;
        Some(Limit { used_pct: pct(limit.get("used")?)?, resets_at: limit.get("resets_at").and_then(Value::as_u64) })
    };
    Some(Usage {
        total_tokens: None,
        context_pct: usage.get("context").and_then(pct),
        cost_usd: usage.get("cost").and_then(Value::as_f64),
        model: usage.get("model").and_then(Value::as_str).map(str::to_string),
        five_hour: limit("five_hour"),
        seven_day: limit("seven_day"),
    })
}

/// The usage a received message carries, and the pane it is for.
pub fn decode(message: &str) -> Option<(crate::pane::PaneId, Usage)> {
    let (pane, json) = message.split_once('\n')?;
    Some((crate::pane::PaneId(pane.trim().parse().ok()?), usage_from_report(json)?))
}

/// `42%`, amber-worthy or not: whether the context is nearly full.
pub fn context_is_high(pct: u8) -> bool {
    pct >= 80
}

/// Whether the plan has limits (a subscription) and not a bill by spend
/// (enterprise, an API key): there the dollar figure is only notional.
pub fn has_limits(usage: &Usage) -> bool {
    usage.five_hour.is_some() || usage.seven_day.is_some()
}

/// Codex does not give the relay an account identity. Show a shared
/// reading only while the connected sessions with limits agree.
pub fn shared_limits<'a>(reports: impl Iterator<Item = &'a Usage>) -> Option<&'a Usage> {
    let mut reports = reports.filter(|u| has_limits(u));
    let first = reports.next()?;
    reports.all(|u| (u.five_hour, u.seven_day) == (first.five_hour, first.seven_day)).then_some(first)
}

/// What the open sessions have spent between them, where the plan is
/// billed by spend: `3 sessions, $12.40`. `None` under a plan with limits
/// or with nothing spent.
pub fn spend_line<'a>(sessions: impl IntoIterator<Item = &'a Usage>) -> Option<String> {
    let mut costs = Vec::new();
    for usage in sessions {
        if has_limits(usage) {
            return None;
        }
        costs.extend(usage.cost_usd.filter(|c| *c > 0.0));
    }
    let noun = if costs.len() == 1 { "session" } else { "sessions" };
    (!costs.is_empty()).then(|| format!("{} {noun}, ${:.2}", costs.len(), costs.iter().sum::<f64>()))
}

/// A tab's usage in a few words: `ctx 42% · $1.20` (the dollars only
/// where the plan is billed by spend).
pub fn usage_line(usage: &Usage) -> Option<String> {
    let tokens = usage.total_tokens.map(|n| match n {
        0..1000 => format!("{n} tokens"),
        1000..1_000_000 => format!("{:.1}k tokens", n as f64 / 1000.0),
        _ => format!("{:.1}M tokens", n as f64 / 1_000_000.0),
    });
    let parts: Vec<String> =
        [usage.context_pct.map(|p| format!("ctx {p}%")), tokens, usage.cost_usd.filter(|_| !has_limits(usage)).map(|c| format!("${c:.2}"))]
            .into_iter()
            .flatten()
            .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// One limit as the list draws it: a labelled bar and when it resets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meter {
    pub label: &'static str,
    pub used_pct: u8,
    /// `resets in 48m`, when known.
    pub note: Option<String>,
}

/// The plan section of the list: meters for a plan with limits, or what
/// the open sessions have spent where it is billed by spend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanView {
    Limits(Vec<Meter>),
    Spend(String),
    Accounts { meters: Vec<Meter>, spend: Option<String> },
}

impl PlanView {
    pub fn meters(&self) -> &[Meter] {
        match self {
            Self::Limits(m) | Self::Accounts { meters: m, .. } => m,
            Self::Spend(_) => &[],
        }
    }

    pub fn spend(&self) -> Option<&str> {
        match self {
            Self::Spend(text) => Some(text),
            Self::Accounts { spend, .. } => spend.as_deref(),
            Self::Limits(_) => None,
        }
    }

    pub fn rows(&self) -> usize {
        (self.meters().len() + usize::from(self.spend().is_some())).max(1)
    }
}

/// Keep each account's windows distinct. A Codex limit never hides
/// the amount spent on an API-billed Claude account.
pub fn account_view(claude: Option<&Usage>, codex: Option<&Usage>, sessions: &[Usage], now: u64) -> Option<PlanView> {
    let claude = claude.and_then(|u| plan_meters(u, now));
    let spend = if claude.is_none() { spend_line(sessions) } else { None };
    let Some(mut cx) = codex.and_then(|u| plan_meters(u, now)) else {
        return claude.map(PlanView::Limits).or_else(|| spend.map(PlanView::Spend));
    };
    let mut meters = claude.unwrap_or_default();
    for m in &mut meters {
        m.label = if m.label == "Week" { "Claude wk" } else { "Claude 5h" };
    }
    for m in &mut cx {
        m.label = if m.label == "Week" { "Codex wk" } else { "Codex 5h" };
    }
    meters.extend(cx);
    Some(PlanView::Accounts { meters, spend: spend.map(|s| format!("Claude   {s}")) })
}

/// The plan's limits as meters; one past its reset is left out. `None`
/// when nothing current is known.
pub fn plan_meters(usage: &Usage, now: u64) -> Option<Vec<Meter>> {
    let meter = |label: &'static str, limit: Option<Limit>| {
        let limit = limit?;
        let note = match limit.resets_at {
            Some(at) if at <= now => return None,
            Some(at) => Some(format!("resets in {}", until(at - now))),
            None => None,
        };
        Some(Meter { label, used_pct: limit.used_pct, note })
    };
    let meters: Vec<Meter> = [meter("5-hour", usage.five_hour), meter("Week", usage.seven_day)].into_iter().flatten().collect();
    (!meters.is_empty()).then_some(meters)
}

/// A wait in its largest whole unit: `48m`, `3h`, `5d`.
fn until(seconds: u64) -> String {
    match seconds {
        s if s < 3600 => format!("{}m", (s / 60).max(1)),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

/// The plan's limits in a line: `5h 70%, resets in 48m · week 2%`.
pub fn plan_line(usage: &Usage, now: u64) -> Option<String> {
    let part = |name: &str, limit: Option<Limit>| {
        let limit = limit?;
        match limit.resets_at {
            // Past its reset, the number no longer holds.
            Some(at) if at <= now => None,
            Some(at) => {
                Some(format!("{name} {}%, resets in {}", limit.used_pct, until(at - now)))
            },
            None => Some(format!("{name} {}%", limit.used_pct)),
        }
    };
    let parts: Vec<String> = [part("5h", usage.five_hour), part("week", usage.seven_day)].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_mix_conflicting_codex_accounts_or_keep_the_last_closed_one() {
        let a = Usage { five_hour: Some(Limit { used_pct: 42, resets_at: Some(800) }), ..Usage::default() };
        let b = Usage { five_hour: Some(Limit { used_pct: 90, resets_at: Some(900) }), ..Usage::default() };
        assert_eq!(shared_limits([&a, &b].into_iter()), None);
        assert_eq!(shared_limits([&a, &a].into_iter()), Some(&a));
        assert_eq!(shared_limits([].into_iter()), None);
    }

    const REPORT: &str = r#"{"session_id":"s1","transcript_path":"/x/y.jsonl","model":{"id":"claude-fable-5-2","display_name":"Fable 5.2"},
        "cost":{"total_cost_usd":1.2698381,"total_duration_ms":3029},
        "context_window":{"total_input_tokens":40793,"context_window_size":1000000,"used_percentage":42,"remaining_percentage":58},
        "rate_limits":{"five_hour":{"used_percentage":70,"resets_at":100000},"seven_day":{"used_percentage":2.4,"resets_at":600000}}}"#;

    #[test]
    fn the_statusline_report_is_cut_down_and_read_back() {
        let small = compact_statusline(REPORT).expect("a report");
        assert!(small.len() < 400, "{small}");
        assert!(!small.contains("transcript_path"));
        let value: Value = serde_json::from_str(&small).unwrap();
        assert_eq!((value["hook_event_name"].as_str(), value["session_id"].as_str()), (Some(EVENT), Some("s1")));
        assert_eq!(
            usage_from_report(&small),
            Some(Usage {
                total_tokens: None,
                context_pct: Some(42),
                cost_usd: Some(1.2698381),
                model: Some("Fable 5.2".into()),
                five_hour: Some(Limit { used_pct: 70, resets_at: Some(100000) }),
                seven_day: Some(Limit { used_pct: 2, resets_at: Some(600000) }),
            })
        );
    }

    #[test]
    fn missing_parts_are_just_missing() {
        // An API-key session has no plan limits; early on, no context yet.
        let small = compact_statusline(r#"{"session_id":"s","cost":{"total_cost_usd":0.5},"context_window":{"used_percentage":null}}"#).unwrap();
        assert_eq!(usage_from_report(&small), Some(Usage { cost_usd: Some(0.5), ..Usage::default() }));
        assert_eq!(compact_statusline("junk"), None);
        assert_eq!(usage_from_report(r#"{"hook_event_name":"Stop"}"#), None);
        // Out-of-range numbers are held to 0..=100.
        let odd = compact_statusline(r#"{"context_window":{"used_percentage":140}}"#).unwrap();
        assert_eq!(usage_from_report(&odd).unwrap().context_pct, Some(100));
    }

    #[test]
    fn a_tab_says_its_context_and_cost() {
        let both = Usage { context_pct: Some(42), cost_usd: Some(1.2698381), ..Usage::default() };
        assert_eq!(usage_line(&both).as_deref(), Some("ctx 42% · $1.27"));
        // Under a subscription the dollars are notional: left out.
        let limited = Usage { five_hour: Some(Limit { used_pct: 1, resets_at: None }), ..both.clone() };
        assert_eq!(usage_line(&limited).as_deref(), Some("ctx 42%"));
        // Billed by spend: the open sessions add up.
        let other = Usage { cost_usd: Some(11.13), ..Usage::default() };
        assert_eq!(spend_line([&both, &other, &Usage::default()]).as_deref(), Some("2 sessions, $12.40"));
        assert_eq!(spend_line([&other]).as_deref(), Some("1 session, $11.13"));
        assert_eq!(spend_line([&limited, &other]), None, "a plan with limits");
        assert_eq!(spend_line([&Usage::default()]), None);
        assert_eq!(usage_line(&Usage { context_pct: Some(7), ..Usage::default() }).as_deref(), Some("ctx 7%"));
        assert_eq!(usage_line(&Usage { cost_usd: Some(12.0), ..Usage::default() }).as_deref(), Some("$12.00"));
        assert_eq!(usage_line(&Usage::default()), None);
        assert!(context_is_high(80) && !context_is_high(79));
    }

    #[test]
    fn limits_become_meters() {
        let usage = Usage {
            five_hour: Some(Limit { used_pct: 70, resets_at: Some(100_000) }),
            seven_day: Some(Limit { used_pct: 2, resets_at: None }),
            ..Usage::default()
        };
        assert_eq!(
            plan_meters(&usage, 100_000 - 48 * 60),
            Some(vec![
                Meter { label: "5-hour", used_pct: 70, note: Some("resets in 48m".into()) },
                Meter { label: "Week", used_pct: 2, note: None },
            ])
        );
        // Past its reset the number is stale.
        assert_eq!(plan_meters(&usage, 200_000), Some(vec![Meter { label: "Week", used_pct: 2, note: None }]));
        assert_eq!(plan_meters(&Usage::default(), 0), None);
    }

    #[test]
    fn the_plan_line_says_how_much_and_until_when() {
        let usage = Usage {
            five_hour: Some(Limit { used_pct: 70, resets_at: Some(100_000) }),
            seven_day: Some(Limit { used_pct: 2, resets_at: Some(600_000) }),
            ..Usage::default()
        };
        assert_eq!(plan_line(&usage, 100_000 - 48 * 60).as_deref(), Some("5h 70%, resets in 48m · week 2%, resets in 5d"));
        assert_eq!(plan_line(&usage, 100_000 - 3 * 3600 - 60).as_deref(), Some("5h 70%, resets in 3h · week 2%, resets in 5d"));
        // Past its reset, the number is stale: say so by leaving it out.
        assert_eq!(plan_line(&usage, 200_000).as_deref(), Some("week 2%, resets in 4d"));
        let only = Usage { five_hour: Some(Limit { used_pct: 5, resets_at: None }), ..Usage::default() };
        assert_eq!(plan_line(&only, 0).as_deref(), Some("5h 5%"));
        assert_eq!(plan_line(&Usage::default(), 0), None);
    }
}
