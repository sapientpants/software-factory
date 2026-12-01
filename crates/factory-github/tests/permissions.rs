//! The App's permissions against the table of 5.7 (GH-11, GH-11b).

use factory_github::permissions::{Level, Permissions, TABLE, compare};

fn held(pairs: &[(&str, &str)]) -> Permissions {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn table() -> Vec<(&'static str, &'static str)> {
    TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect()
}

#[test]
fn the_seven_of_the_scratch_app_are_the_table() {
    // `docs/research/17-scratch-app.md`: what `GET /app` returned.
    let scratch = held(&[
        ("actions", "read"),
        ("checks", "write"),
        ("contents", "write"),
        ("issues", "write"),
        ("metadata", "read"),
        ("pull_requests", "write"),
        ("statuses", "read"),
    ]);
    let comparison = compare(&scratch);
    assert!(comparison.is_exact(), "{comparison}");
    assert_eq!(
        comparison.to_string(),
        "the permissions of 5.7 and no other"
    );
}

#[test]
fn a_permission_that_is_missing_and_one_that_is_beyond_are_each_named() {
    let mut pairs = table();
    pairs.retain(|(key, _)| *key != "checks");
    pairs.push(("workflows", "write"));
    let comparison = compare(&held(&pairs));
    assert_eq!(comparison.missing.len(), 1);
    assert_eq!(comparison.missing[0].key, "checks");
    assert_eq!(comparison.missing[0].wanted, Level::Write);
    assert_eq!(comparison.beyond.len(), 1);
    assert_eq!(comparison.beyond[0].key, "workflows");
    assert_eq!(
        comparison.to_string(),
        "`checks: write` is missing; `workflows: write` is beyond 5.7, and GH-11 forbids it"
    );
}

#[test]
fn a_lower_level_is_missing_and_a_higher_one_is_beyond() {
    let mut pairs = table();
    for pair in &mut pairs {
        match pair.0 {
            "contents" => pair.1 = "read",
            "actions" => pair.1 = "write",
            _ => {}
        }
    }
    pairs.push(("members", "read"));
    let comparison = compare(&held(&pairs));
    assert_eq!(
        comparison.to_string(),
        "`contents` is `read`, and 5.7 asks for `write`; \
         `actions` is `write`, beyond the `read` of 5.7; \
         `members: read` is beyond 5.7"
    );
}

#[test]
fn administration_is_beyond_and_forbidden_and_an_unknown_level_is_beyond() {
    let mut pairs = table();
    pairs.push(("administration", "read"));
    for pair in &mut pairs {
        if pair.0 == "metadata" {
            pair.1 = "owner";
        }
    }
    let comparison = compare(&held(&pairs));
    assert!(comparison.missing.is_empty());
    assert_eq!(
        comparison.to_string(),
        "`metadata` is `owner`, beyond the `read` of 5.7; \
         `administration: read` is beyond 5.7, and GH-11 forbids it"
    );
}

#[test]
fn the_levels_are_githubs_three() {
    for level in [Level::Read, Level::Write, Level::Admin] {
        assert_eq!(Level::parse(level.as_str()), Some(level));
    }
    assert_eq!(Level::parse("owner"), None);
    assert!(Level::Read < Level::Write && Level::Write < Level::Admin);
}

#[test]
fn nothing_held_misses_the_whole_table() {
    let comparison = compare(&Permissions::new());
    assert_eq!(comparison.missing.len(), TABLE.len());
    assert!(comparison.beyond.is_empty());
}
