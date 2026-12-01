//! What a session used (SPEC ORCH-4): the sums of BUD-4, the remainder of
//! BUD-10 and what BUD-8 and BUD-9 make of a `rate_limit_event`.

use factory_core::implementer::Limit;
use factory_core::usage::{RateLimit, SpendKind, Usage, UsageBatch, UsageRecord};

fn usage([input, output, read, write, micro_usd]: [u64; 5]) -> Usage {
    Usage {
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: read,
        cache_write_tokens: write,
        micro_usd,
    }
}

fn rate_limit(status: &str, credits: Option<&str>, credits_in_use: bool) -> RateLimit {
    RateLimit {
        status: Some(status.to_owned()),
        window: None,
        resets_at: None,
        windows: Vec::new(),
        credits: credits.map(str::to_owned),
        credits_in_use,
    }
}

#[test]
fn usage_is_added_and_taken_away_kind_by_kind_and_never_below_zero() {
    let some = usage([1, 2, 3, 4, 5]);
    let more = usage([10, 20, 30, 40, 50]);

    assert_eq!(some.plus(more), usage([11, 22, 33, 44, 55]));
    assert_eq!(more.less(some), usage([9, 18, 27, 36, 45]));
    assert_eq!(some.less(usage([0, 3, 0, 5, 0])), usage([1, 0, 3, 0, 5]));
}

#[test]
fn only_credits_that_are_refused_and_not_in_use_draw_no_warning() {
    for (credits, in_use, refused) in [
        (Some("rejected"), false, true),
        (Some("rejected"), true, false),
        (Some("allowed"), false, false),
        (None, false, false),
    ] {
        let shown = rate_limit("allowed", credits, in_use);
        assert_eq!(shown.credits_refused(), refused, "{shown:?}");
    }
}

#[test]
fn a_rejected_window_and_credits_in_use_are_limits_and_the_credits_come_first() {
    for (status, in_use, reached) in [
        ("allowed", false, None),
        ("allowed_warning", false, None),
        ("rejected", false, Some(Limit::PlanWindow)),
        ("allowed", true, Some(Limit::UsageCredits)),
        ("rejected", true, Some(Limit::UsageCredits)),
    ] {
        let shown = rate_limit(status, Some("rejected"), in_use);
        assert_eq!(shown.reached(), reached, "{shown:?}");
    }
}

#[test]
fn a_batch_is_empty_where_it_holds_neither_a_record_nor_a_rate_limit() {
    let record = UsageRecord {
        model: "m".to_owned(),
        kind: SpendKind::Call,
        usage: Usage::default(),
    };
    let records = UsageBatch {
        records: vec![record],
        rate_limits: Vec::new(),
    };
    let rate_limits = UsageBatch {
        records: Vec::new(),
        rate_limits: vec![rate_limit("allowed", None, false)],
    };

    assert!(UsageBatch::default().is_empty());
    assert!(!records.is_empty());
    assert!(!rate_limits.is_empty());
}
