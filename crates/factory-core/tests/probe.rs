//! The capability probe's features, and when a probe is due (4.3).

use std::collections::BTreeSet;

use factory_core::engine::Timestamp;
use factory_core::probe::{Feature, INTERVAL, Probe, due};

const DAY: u64 = 24 * 60 * 60 * 1000;

#[test]
fn the_features_are_those_of_4_3_in_its_order_each_with_its_key() {
    let named: Vec<String> = Feature::ALL.iter().map(ToString::to_string).collect();
    assert_eq!(
        named,
        [
            "rulesets",
            "native merge queue",
            "issue types",
            "issue fields",
            "sub-issues",
            "issue dependencies",
        ]
    );
    let keys: Vec<&str> = Feature::ALL.iter().map(|feature| feature.key()).collect();
    assert_eq!(
        keys,
        [
            "rulesets",
            "merge_queue",
            "issue_types",
            "issue_fields",
            "sub_issues",
            "issue_dependencies",
        ]
    );
    for feature in Feature::ALL {
        assert_eq!(Feature::from_key(feature.key()), Some(feature));
    }
    assert_eq!(Feature::from_key("projects"), None);
}

#[test]
fn a_probe_is_due_where_there_is_none_and_where_the_last_is_a_day_old() {
    assert_eq!(INTERVAL.as_secs(), 24 * 60 * 60);
    let at = Timestamp(1_000_000);
    assert!(due(None, at));
    assert!(!due(Some(at), at));
    assert!(!due(Some(at), Timestamp(at.0 + DAY - 1)));
    assert!(due(Some(at), Timestamp(at.0 + DAY)));
    assert!(due(Some(at), Timestamp(at.0 + 2 * DAY)));
    // A clock that went back is no day later.
    assert!(!due(Some(at), Timestamp(at.0 - 1)));
    let probe = Probe {
        at,
        missing: Vec::new(),
        found: BTreeSet::new(),
    };
    assert!(!probe.due(Timestamp(at.0 + DAY - 1)));
    assert!(probe.due(Timestamp(at.0 + DAY)));
}

#[test]
fn the_features_are_reported_found_and_then_not_found() {
    let mut probe = Probe {
        at: Timestamp(0),
        missing: Vec::new(),
        found: [Feature::IssueDependencies, Feature::Rulesets].into(),
    };
    assert_eq!(
        probe.features(),
        "found: rulesets, issue dependencies; not found: native merge queue, issue types, \
         issue fields, sub-issues"
    );
    probe.found = Feature::ALL.into();
    assert_eq!(
        probe.features(),
        "found: rulesets, native merge queue, issue types, issue fields, sub-issues, issue \
         dependencies; not found: none"
    );
    probe.found.clear();
    assert!(
        probe
            .features()
            .starts_with("found: none; not found: rulesets, ")
    );
}
