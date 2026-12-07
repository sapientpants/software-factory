//! The required checks of a repository and when they are satisfied (VAL-8),
//! and the failing step of a red one (VAL-9), by example.

use factory_core::ci::{
    CheckState, FailingStep, JobStep, Seen, conclusion, failing_step, of_repository, red, required,
    states,
};
use factory_core::config::{OperatorConfig, RequiredCheck};
use factory_core::engine::CiConclusion;

const ACTIONS: u64 = 15_368;
const OTHER: u64 = 99;

fn check(name: &str, app_id: u64) -> RequiredCheck {
    RequiredCheck {
        name: name.to_owned(),
        app_id,
    }
}

fn seen(id: u64, name: &str, app_id: u64, status: &str, conclusion: Option<&str>) -> Seen {
    Seen {
        id,
        name: name.to_owned(),
        app_id: Some(app_id),
        status: status.to_owned(),
        conclusion: conclusion.map(str::to_owned),
    }
}

#[test]
fn policy_extends_the_operator_list_and_shortens_nothing() {
    let operator = [check("test", ACTIONS), check("lint", ACTIONS)];
    let policy = [
        check("lint", ACTIONS),
        check("e2e", ACTIONS),
        check("lint", OTHER),
    ];
    assert_eq!(
        required(&operator, &policy),
        [
            check("test", ACTIONS),
            check("lint", ACTIONS),
            check("e2e", ACTIONS),
            check("lint", OTHER)
        ]
    );
}

#[test]
fn each_required_check_takes_the_newest_run_of_its_name_from_its_app() {
    let required = [check("test", ACTIONS), check("lint", ACTIONS)];
    let seen = [
        seen(1, "test", ACTIONS, "completed", Some("failure")),
        // A re-run of the job: the newer run counts.
        seen(5, "test", ACTIONS, "completed", Some("success")),
        // The same name from another App counts for nothing.
        seen(9, "lint", OTHER, "completed", Some("success")),
    ];
    assert_eq!(
        states(&required, &seen),
        [
            (
                check("test", ACTIONS),
                CheckState::Satisfied("success".to_owned())
            ),
            (check("lint", ACTIONS), CheckState::Missing),
        ]
    );
}

#[test]
fn success_neutral_and_skipped_satisfy_and_any_other_conclusion_is_red() {
    for (conclusion, state) in [
        ("success", CheckState::Satisfied("success".to_owned())),
        ("neutral", CheckState::Satisfied("neutral".to_owned())),
        ("skipped", CheckState::Satisfied("skipped".to_owned())),
        ("failure", CheckState::Red("failure".to_owned())),
        ("cancelled", CheckState::Red("cancelled".to_owned())),
        ("timed_out", CheckState::Red("timed_out".to_owned())),
        (
            "action_required",
            CheckState::Red("action_required".to_owned()),
        ),
        ("stale", CheckState::Red("stale".to_owned())),
    ] {
        let seen = [seen(1, "test", ACTIONS, "completed", Some(conclusion))];
        assert_eq!(
            states(&[check("test", ACTIONS)], &seen),
            [(check("test", ACTIONS), state)],
            "{conclusion}"
        );
    }
    let seen = [seen(1, "test", ACTIONS, "in_progress", None)];
    assert_eq!(
        states(&[check("test", ACTIONS)], &seen),
        [(
            check("test", ACTIONS),
            CheckState::Pending("in_progress".to_owned())
        )]
    );
}

#[test]
fn the_wait_ends_green_red_or_missing() {
    let satisfied = CheckState::Satisfied("success".to_owned());
    let red = CheckState::Red("failure".to_owned());
    let pending = CheckState::Pending("queued".to_owned());
    let of = |list: &[CheckState]| -> Vec<(RequiredCheck, CheckState)> {
        list.iter()
            .map(|state| (check("test", ACTIONS), state.clone()))
            .collect()
    };
    // Every check satisfied; an empty list too, which `sf run` refuses
    // before it waits.
    assert_eq!(conclusion(&of(&[]), false), Some(CiConclusion::Green));
    assert_eq!(
        conclusion(&of(&[satisfied.clone(), satisfied.clone()]), false),
        Some(CiConclusion::Green)
    );
    // A red check ends the wait at once, with others still to come.
    assert_eq!(
        conclusion(&of(&[pending.clone(), red, CheckState::Missing]), false),
        Some(CiConclusion::Red)
    );
    // Not concluded: the wait goes on, and at its end the check is missing,
    // whether GitHub has none or one that has not concluded.
    for open in [pending, CheckState::Missing] {
        let list = of(&[satisfied.clone(), open]);
        assert_eq!(conclusion(&list, false), None);
        assert_eq!(conclusion(&list, true), Some(CiConclusion::Missing));
    }
}

#[test]
fn the_list_of_a_repository_is_its_own_entry_s_with_the_policy_s() {
    let config = OperatorConfig::parse(
        b"schema_version = 1\ndata_dir = \"/srv/sf/data\"\n\
          [sandbox]\nlevel = \"process\"\n\
          [[repository]]\nname = \"o/other\"\n\
          required_checks = [{ name = \"other\", app_id = 99 }]\n\
          [[repository]]\nname = \"o/r\"\n\
          required_checks = [{ name = \"test\", app_id = 15368 }]\n",
    )
    .unwrap();
    let policy = [check("e2e", ACTIONS)];
    assert_eq!(
        of_repository(&config, "o/r", &policy),
        [check("test", ACTIONS), check("e2e", ACTIONS)]
    );
    // A repository that the configuration does not name has the policy's.
    assert_eq!(of_repository(&config, "o/none", &policy), policy);
}

#[test]
fn the_red_check_is_the_first_of_the_list_whose_newest_run_is_red() {
    let required = [check("lint", ACTIONS), check("test", ACTIONS)];
    let runs = [
        seen(1, "lint", ACTIONS, "completed", Some("failure")),
        // A re-run that passed replaces the red run of `lint`.
        seen(2, "lint", ACTIONS, "completed", Some("success")),
        seen(3, "test", OTHER, "completed", Some("failure")),
        seen(4, "test", ACTIONS, "completed", Some("timed_out")),
        seen(5, "test", ACTIONS, "in_progress", None),
    ];
    // The newest `test` has not concluded: nothing is red.
    assert_eq!(red(&required, &runs), None);
    let (found, run) = red(&required, &runs[..4]).expect("a red check");
    assert_eq!(found, check("test", ACTIONS));
    assert_eq!(run.id, 4);
    let both = [
        seen(1, "test", ACTIONS, "completed", Some("failure")),
        seen(2, "lint", ACTIONS, "completed", Some("cancelled")),
    ];
    assert_eq!(red(&required, &both).map(|(_, run)| run.id), Some(2));
}

fn step(name: &str, conclusion: &str, from: &str, to: &str) -> JobStep {
    JobStep {
        name: name.to_owned(),
        conclusion: Some(conclusion.to_owned()),
        started_at: Some(format!("2026-12-07T10:00:{from}Z")),
        completed_at: Some(format!("2026-12-07T10:00:{to}Z")),
    }
}

/// A job log as GitHub Actions writes one: each line after its time.
const LOG: &str = "\
2026-12-07T10:00:01.1000000Z Current runner version: '2.330.0'
2026-12-07T10:00:02.2000000Z ##[group]Run actions/checkout@0123
2026-12-07T10:00:03.3000000Z Fetching the repository
2026-12-07T10:00:05.0000000Z ##[group]Run make test
2026-12-07T10:00:05.1000000Z make test
2026-12-07T10:00:06.0000000Z test tests::adds ... FAILED
2026-12-07T10:00:07.0000000Z error: test failed
2026-12-07T10:00:07.5000000Z ##[error]Process completed with exit code 101.
2026-12-07T10:00:07.9000000Z Post job cleanup.
2026-12-07T10:00:08.0000000Z Cleaning up orphan processes
";

#[test]
fn the_failing_step_is_its_lines_by_time_to_its_last_error() {
    let steps = [
        step("Set up job", "success", "01", "01"),
        step("Checkout", "success", "02", "04"),
        step("Test", "failure", "05", "07"),
        step("Post Checkout", "success", "07", "08"),
    ];
    assert_eq!(
        failing_step(&steps, LOG),
        FailingStep {
            step: Some("Test".to_owned()),
            output: "##[group]Run make test\nmake test\ntest tests::adds ... FAILED\n\
                     error: test failed\n##[error]Process completed with exit code 101.\n"
                .to_owned(),
            exit_code: Some(101),
        }
    );
}

#[test]
fn without_a_failed_step_or_its_lines_the_whole_log_is_taken() {
    let whole = |exit_code| FailingStep {
        step: None,
        output: LOG
            .lines()
            .take(8)
            .map(|line| format!("{}\n", line.split_once(' ').unwrap().1))
            .collect(),
        exit_code,
    };
    // No step failed.
    assert_eq!(
        failing_step(&[step("Test", "success", "05", "07")], LOG),
        whole(Some(101))
    );
    // A step that is cancelled fails, where none concluded with `failure`.
    let cancelled = failing_step(&[step("Test", "cancelled", "05", "07")], LOG);
    assert_eq!(cancelled.step.as_deref(), Some("Test"));
    // A failed step with no line in its time takes the whole log.
    let elsewhere = failing_step(&[step("Test", "failure", "30", "40")], LOG);
    assert_eq!(elsewhere.output, whole(Some(101)).output);
    assert_eq!(elsewhere.step.as_deref(), Some("Test"));
    // Lines without a time, and no error line: every line, as it is.
    let plain = failing_step(&[], "one word\r\ntwo\n");
    assert_eq!(plain.output, "one word\ntwo\n");
    assert_eq!(plain.exit_code, None);
    assert_eq!(failing_step(&[], "").output, "");
}

#[test]
fn a_time_is_one_of_utc_to_the_second_or_no_time() {
    // A time that is not of UTC, or not of the form, is part of the line.
    // A line that is a time alone is an empty line of its step.
    let log = "2026-12-07T10:00:05+01:00 local\n2026-12-07T10:00:05.1Z utc\n\
               2026-12-07T10:00:05.2Z\nx2026 y\n";
    let taken = failing_step(&[step("Test", "failure", "05", "05")], log);
    assert_eq!(taken.output, "utc\n\n");
}
