//! The three factory checks that `publish` reports on the head that it
//! pushed (5.5), each a write of the stage under its key of 8.5 (ORCH-7).
//!
//! - **Only on the tree that the gate ran on** (GH-9, VAL-2). A check is
//!   reported on the head of the row's last push, which is its candidate,
//!   and it reads the latest result of its gate for that candidate, whose
//!   tree must be the candidate's tree. Anything else is refused before a
//!   request is sent.
//! - **The conclusions of GH-8.** `factory/integrity` is `success` for a
//!   pass and `neutral` for a flag, with each flagged rule and its listing
//!   in the summary as the pull request body has them (VAL-3, GH-5c).
//!   `factory/verify` is `success` for a verify whose commands all passed,
//!   with the commands in the summary. `factory/review` is `skipped`: the
//!   stage `review` is not built before M2 (11.1). A result that is
//!   neither, which no run at `publish` has, is `failure`.
//! - **The text.** The `external_id` is the run id. The title is the
//!   host's; the summary is the host's text with the listing and the
//!   commands fenced, and both take the way of `factory-github`, so that a
//!   value of the literal-token scan in either stops the run with no check
//!   written (SEC-13, GH-5a).

use factory_core::engine::{FactoryCheck, Sha, Stage};
use factory_github::checks::CheckReport;
use factory_github::gateway::{Error as GitHubError, Scope};
use factory_github::text::Text;
use factory_store::{Candidate, RunRow};
use serde_json::{Value, json};

use super::implement::{Context, RunDir};
use super::publish::{FlagListing, hit, latest};
use super::{Written, deterministic, run_id_text};
use crate::failpoint;

/// The cap of the block of the verify commands, with its fence
/// *(tunable)*.
const COMMANDS_CAP: usize = 8 * 1024;

/// What a check reports: its conclusion, the title and the summary of its
/// output.
struct Output {
    conclusion: &'static str,
    title: &'static str,
    summary: Text,
}

/// Reports `check` on `head` for the run of `row`, under its key of 8.5.
///
/// # Errors
///
/// What failed on the host, a head that is not the candidate that the row
/// last pushed, or a failure of GitHub that is no Deterministic one (8.6):
/// the run then keeps the stage `publish`, which the next `sf run` starts
/// over.
pub(super) async fn report(
    context: &Context<'_>,
    row: &mut RunRow,
    check: FactoryCheck,
    head: &Sha,
    scope: Scope,
) -> Result<Written, String> {
    let candidate = row
        .candidate
        .clone()
        .ok_or("the run stands at `publish` with no candidate on its row (ORCH-6)")?;
    // GH-9: only on the head pushed, which is the candidate the gates ran on.
    if !on_pushed_candidate(row.pushed_head.as_ref(), &candidate.sha, head) {
        return Err(format!(
            "the check `{}` was asked for on {}, which is not the candidate that the run pushed \
             (GH-9)",
            check.name(),
            head.0
        ));
    }
    let stages = RunDir::new(context.config.data_dir.as_path(), row.id).stages();
    let output = match check {
        FactoryCheck::Integrity => {
            let (seq, result) = latest(&stages, "integrity", &candidate.sha)?;
            integrity(&result, seq, &candidate)?
        }
        FactoryCheck::Verify => {
            let (seq, result) = latest(&stages, "verify", &candidate.sha)?;
            verify(&result, seq, &candidate)?
        }
        FactoryCheck::Review => review(),
    };
    let external_id = run_id_text(row.id);
    let title = Text::new(output.title);
    let reported = context
        .app
        .report_check(
            scope,
            context.repository,
            &CheckReport {
                check,
                head,
                external_id: &external_id,
                conclusion: output.conclusion,
                title: &title,
                summary: &output.summary,
            },
        )
        .await;
    let reported = match reported {
        Ok(reported) => reported,
        Err(GitHubError::Credential { surface }) => return Ok(hit(row, surface)),
        Err(error) => {
            let what = format!("the report of the check `{}`", check.name());
            return deterministic(&what, Stage::Publish, &error);
        }
    };
    failpoint::hit(match check {
        FactoryCheck::Integrity => "report-check-integrity",
        FactoryCheck::Verify => "report-check-verify",
        FactoryCheck::Review => "report-check-review",
    });
    Ok(Written::succeeded(json!({
        "check": check.name(),
        "head": head.0,
        "check_run": reported.id,
        "created": reported.created,
        "conclusion": output.conclusion,
    })))
}

/// Whether `head` is the candidate `candidate`, and the head last pushed,
/// `pushed` (GH-9).
fn on_pushed_candidate(pushed: Option<&Sha>, candidate: &Sha, head: &Sha) -> bool {
    pushed == Some(head) && candidate == head
}

/// The tree of `result`, a result of a gate, where it is `candidate`'s
/// (GH-9, VAL-2).
fn same_tree(result: &Value, candidate: &Candidate, gate: &str) -> Result<(), String> {
    if result["tree"] == candidate.tree.0 {
        Ok(())
    } else {
        Err(format!(
            "the result of `{gate}` for the candidate {} names the tree {}, and not the \
             candidate's {}: no check is reported for a tree that the gate did not run on (GH-9)",
            candidate.sha.0, result["tree"], candidate.tree.0
        ))
    }
}

/// The words of the summary that name the candidate and the stage
/// execution `seq`.
fn on(candidate: &Candidate, seq: u64) -> String {
    format!(
        "the candidate `{}`, tree `{}`, in stage execution {seq}",
        candidate.sha.0, candidate.tree.0
    )
}

/// `factory/integrity` from `result`, the integrity check of `candidate` in
/// the stage execution `seq` (GH-8, VAL-3).
fn integrity(result: &Value, seq: u64, candidate: &Candidate) -> Result<Output, String> {
    same_tree(result, candidate, "integrity")?;
    let on = on(candidate, seq);
    Ok(match result["outcome"].as_str() {
        Some("succeeded") => Output {
            conclusion: "success",
            title: "Passed",
            summary: Text::new(format!("The integrity check passed on {on}.\n")),
        },
        Some("flagged") => {
            let text = Text::new(format!(
                "The integrity check flagged {on}, and a human decides the merge (VAL-3).\n"
            ));
            Output {
                conclusion: "neutral",
                title: "Flagged",
                summary: FlagListing::listed(text, &FlagListing::of(result)),
            }
        }
        other => Output {
            conclusion: "failure",
            title: "Failed",
            summary: Text::new(format!(
                "The integrity check ended as `{}` on {on}.\n",
                other.unwrap_or("unknown")
            )),
        },
    })
}

/// `factory/verify` from `result`, the verify of `candidate` in the stage
/// execution `seq` (GH-8, VAL-2).
fn verify(result: &Value, seq: u64, candidate: &Candidate) -> Result<Output, String> {
    same_tree(result, candidate, "verify")?;
    let on = on(candidate, seq);
    let commands: Vec<&str> = result["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|command| command["command"].as_str())
        .collect();
    let (conclusion, title, said) = if result["outcome"] == "succeeded" {
        (
            "success",
            "Passed",
            format!("Every verify command passed on an export of {on}"),
        )
    } else {
        (
            "failure",
            "Failed",
            format!(
                "The verify ended as `{}` on an export of {on}",
                result["outcome"].as_str().unwrap_or("unknown")
            ),
        )
    };
    let summary = if commands.is_empty() {
        Text::new(format!("{said}.\n"))
    } else {
        Text::new(format!("{said}. The commands:\n\n")).fenced(commands.join("\n"), COMMANDS_CAP)
    };
    Ok(Output {
        conclusion,
        title,
        summary,
    })
}

/// `factory/review`, which is `skipped` until M2 builds the stage (GH-8,
/// 11.1).
fn review() -> Output {
    Output {
        conclusion: "skipped",
        title: "Skipped",
        summary: Text::new(
            "The stage `review` is not built yet: the reviewer agent arrives in M2 (11.1), so no \
             reviewer ran on this head.\n",
        ),
    }
}

#[cfg(test)]
mod tests {
    use factory_core::engine::Sha;
    use factory_store::Candidate;
    use serde_json::json;

    use factory_github::text::Text;

    use super::{COMMANDS_CAP, integrity, on_pushed_candidate, review, verify};

    fn candidate() -> Candidate {
        Candidate {
            sha: Sha("c".repeat(40)),
            tree: Sha("t".repeat(40)),
        }
    }

    #[test]
    fn the_conclusions_are_those_of_gh_8() {
        let tree = "t".repeat(40);
        let passed = json!({ "tree": tree, "outcome": "succeeded", "rules": [] });
        let flagged = json!({
            "tree": tree,
            "outcome": "flagged",
            "rules": [{
                "rule": "protected path",
                "outcome": "flag",
                "listing": { "summary": ["AGENTS.md (1)"], "paths": ["AGENTS.md (AGENTS.md)"], "left_out": 0 },
            }],
        });
        let verified = json!({
            "tree": tree,
            "outcome": "succeeded",
            "commands": [{ "command": "make test" }],
        });
        let cases = [
            (integrity(&passed, 3, &candidate()).unwrap(), "success"),
            (integrity(&flagged, 3, &candidate()).unwrap(), "neutral"),
            (verify(&verified, 4, &candidate()).unwrap(), "success"),
            (review(), "skipped"),
        ];
        for (output, conclusion) in cases {
            assert_eq!(output.conclusion, conclusion);
        }
    }

    #[test]
    fn a_check_is_reported_only_on_the_candidate_that_was_pushed() {
        let (a, b) = (Sha("a".repeat(40)), Sha("b".repeat(40)));
        assert!(on_pushed_candidate(Some(&a), &a, &a));
        assert!(!on_pushed_candidate(None, &a, &a));
        assert!(!on_pushed_candidate(Some(&b), &a, &a));
        assert!(!on_pushed_candidate(Some(&a), &b, &a));
        assert!(!on_pushed_candidate(Some(&b), &b, &a));
    }

    #[test]
    fn the_commands_are_fenced_under_their_cap() {
        let long = format!("true {}", "x".repeat(2_000));
        let result = json!({
            "tree": "t".repeat(40),
            "outcome": "succeeded",
            "commands": [{ "command": "make test" }, { "command": long }],
        });
        let output = verify(&result, 4, &candidate()).unwrap();
        let on = format!(
            "the candidate `{}`, tree `{}`, in stage execution 4",
            "c".repeat(40),
            "t".repeat(40)
        );
        assert_eq!(
            output.summary,
            Text::new(format!(
                "Every verify command passed on an export of {on}. The commands:\n\n"
            ))
            .fenced(format!("make test\n{long}"), COMMANDS_CAP)
        );
        assert_eq!(COMMANDS_CAP, 8_192);
    }

    #[test]
    fn a_result_of_another_tree_reports_no_check() {
        let other = json!({ "tree": "u".repeat(40), "outcome": "succeeded", "commands": [] });
        assert!(integrity(&other, 3, &candidate()).is_err());
        assert!(verify(&other, 4, &candidate()).is_err());
    }
}
