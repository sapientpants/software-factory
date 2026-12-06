//! The required checks of a repository and when they are satisfied (VAL-8),
//! by example.

use factory_core::ci::{CheckState, Seen, conclusion, of_repository, required, states};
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
