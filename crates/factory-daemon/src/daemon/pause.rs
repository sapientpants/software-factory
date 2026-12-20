//! The step of each tick that validates the policy of each repository
//! (8.3, 16.3), and the pause of a repository's dispatch that an invalid
//! one makes.
//!
//! On each tick the head of the default branch of each repository of
//! `[[repository]]` (16.4) is read, and where it is not the head that the
//! last tick read, the policy at that commit is read as the claim reads it
//! (INV-10, D-62): [`App::policy_at`], with the `AGENTS.md` that its
//! validity rests on (AG-2b). An invalid policy pauses the repository: no
//! issue of it is claimed, and the log names the repository, the commit and
//! what makes the policy invalid, once for each head. Its runs go on, each
//! under the policy commit that its claim recorded (8.2), and every other
//! repository is dispatched as before. The first tick that finds a valid
//! policy at the head lifts the pause, with no command, and logs it.
//!
//! The same step audits the workflows at that head (VAL-6a): the files of
//! `.github/workflows` at the commit, read as the policy is and never from
//! a work branch ([`App::workflows_at`]), with the blobs that
//! `[[repository]] acknowledged_workflows` names (16.4). A finding pauses
//! the repository as an invalid policy does, and the log names the
//! repository, the commit, each workflow with a finding and the condition
//! that it fails (15.1), once for each head. The first head whose audit
//! passes lifts that pause. The daemon audits each head that a tick reads,
//! the first at its start, and a head that a claim found its policy invalid
//! at is audited by the next tick.
//!
//! A pause belongs to one repository and carries its reason, a [`Pause`],
//! so that the invalid policy and the workflow audit pause the dispatch
//! beside each other, and each is lifted alone. A read that fails, of the
//! policy or of a workflow, leaves the repository as the last read left it,
//! and is logged once for as long as it fails in the same way.

use std::collections::{BTreeSet, HashMap};

use factory_core::config::OperatorConfig;
use factory_core::engine::Sha;
use factory_core::policy;
use factory_core::workflow_audit::{self, Finding};
use factory_github::app::{App, Repository};
use factory_github::commit::PolicyFault;

/// Why the dispatch of a repository pauses.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Pause {
    /// The policy at the head of the default branch is invalid (16.3).
    Policy {
        /// The head.
        commit: Sha,
        /// What makes the policy invalid.
        fault: PolicyFault,
    },
    /// The workflow audit of the head of the default branch has findings
    /// (VAL-6a).
    Workflows {
        /// The head.
        commit: Sha,
        /// Each workflow with a finding and the condition that it fails.
        findings: Vec<Finding>,
    },
}

impl Pause {
    /// The line that the daemon logs when the pause of `repository` starts.
    fn line(&self, repository: &str) -> String {
        match self {
            Self::Policy { commit, fault } => format!(
                "sf daemon: the policy of {repository} at {} is invalid: {fault}. No issue of \
                 {repository} is claimed until a valid policy stands at the head of its default \
                 branch; its runs go on under the policy commit of their claims, and every other \
                 repository is dispatched (16.3, 8.3)",
                commit.0,
            ),
            Self::Workflows { commit, findings } => format!(
                "sf daemon: the workflow audit of {repository} at {} finds {} condition{} failed: {}. No \
                 issue of {repository} is claimed until the audit of the head of its default \
                 branch passes; its runs go on, and every other repository is dispatched \
                 (VAL-6a, 16.3, 8.3)",
                commit.0,
                findings.len(),
                if findings.len() == 1 { "" } else { "s" },
                findings
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            ),
        }
    }

    /// Its reason, of which a repository has one pause at a time.
    fn kind(&self) -> Kind {
        match self {
            Self::Policy { .. } => Kind::Policy,
            Self::Workflows { .. } => Kind::Workflows,
        }
    }
}

/// The reason of a [`Pause`], without what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Policy,
    Workflows,
}

impl Kind {
    /// What a pause for this reason waits for, as the log names it.
    fn waits_for(self) -> &'static str {
        match self {
            Self::Policy => "a valid policy at the head (16.3)",
            Self::Workflows => "a head whose workflow audit passes (VAL-6a)",
        }
    }
}

/// The head of a default branch that a tick read, with the limits of a
/// valid policy at it, and whether a tick audited its workflows.
#[derive(Debug)]
struct Head {
    commit: Sha,
    limits: Option<policy::Limits>,
    audited: bool,
}

/// What the ticks of one daemon keep of the heads and the policies of the
/// repositories, and the pauses that they make.
#[derive(Debug, Default)]
pub(super) struct Heads {
    /// The head that the last read found, by the repository's name.
    heads: HashMap<String, Head>,
    /// The pauses of each repository, each for a reason of its own.
    pauses: HashMap<String, Vec<Pause>>,
    /// The line last logged of a failed read of each repository.
    failed: HashMap<String, String>,
}

impl Heads {
    /// The step of 8.3 that validates the policy (16.3) and audits the
    /// workflows (VAL-6a): for each repository of `config`, the head of its
    /// default branch, and the policy and the workflows at it where no tick
    /// has audited that head yet, each pause that they start or lift logged
    /// with `log`.
    pub(super) async fn validate(
        &mut self,
        app: &App,
        config: &OperatorConfig,
        log: &dyn Fn(&str),
    ) {
        for entry in &config.repositories {
            let Some(repository) = Repository::parse(&entry.name) else {
                continue;
            };
            let name = repository.to_string();
            let head = match app.default_head(&repository).await {
                Ok(head) => head,
                Err(error) => {
                    self.unreadable(
                        &name,
                        &format!("the head of its default branch: {error}"),
                        log,
                    );
                    continue;
                }
            };
            if self
                .heads
                .get(&name)
                .is_some_and(|known| known.commit == head && known.audited)
            {
                self.failed.remove(&name);
                continue;
            }
            let at = match app.policy_at(&repository, &head).await {
                Ok(at) => at,
                Err(error) => {
                    self.unreadable(&name, &format!("the policy at {}: {error}", head.0), log);
                    continue;
                }
            };
            let files = match app.workflows_at(&repository, &head).await {
                Ok(files) => files,
                Err(error) => {
                    self.unreadable(&name, &format!("the workflows at {}: {error}", head.0), log);
                    continue;
                }
            };
            self.failed.remove(&name);
            let acknowledged: BTreeSet<String> = entry
                .acknowledged_workflows
                .iter()
                .map(|blob| blob.as_str().to_owned())
                .collect();
            let findings = workflow_audit::audit(&files, &acknowledged);
            let policy = at.read.map(|governing| governing.policy.limits);
            self.take_in(&name, at.commit, policy, findings, log);
        }
    }

    /// Takes in what a tick read at `commit`, the head of the default branch
    /// of `repository`: the limits of its policy or what makes it invalid,
    /// and the findings of its workflow audit. Each pause that they start
    /// is logged, and so is each that they lift, with what the repository
    /// waits for still.
    fn take_in(
        &mut self,
        repository: &str,
        commit: Sha,
        policy: Result<policy::Limits, PolicyFault>,
        findings: Vec<Finding>,
        log: &dyn Fn(&str),
    ) {
        let mut lifted = Vec::new();
        if findings.is_empty() {
            if self.lift(repository, Kind::Workflows) {
                lifted.push(format!(
                    "the workflow audit of {repository} at {} passes",
                    commit.0
                ));
            }
        } else {
            let pause = Pause::Workflows {
                commit: commit.clone(),
                findings,
            };
            log(&pause.line(repository));
            self.set(repository, pause);
        }
        match policy {
            Ok(limits) => {
                if self.lift(repository, Kind::Policy) {
                    lifted.push(format!(
                        "the policy of {repository} at {} is valid",
                        commit.0
                    ));
                }
                self.heads.insert(
                    repository.to_owned(),
                    Head {
                        commit,
                        limits: Some(limits),
                        audited: true,
                    },
                );
            }
            Err(fault) => {
                self.invalid(repository, commit, fault, log);
                if let Some(head) = self.heads.get_mut(repository) {
                    head.audited = true;
                }
            }
        }
        for what in lifted {
            log(&self.lifted_line(repository, &what));
        }
    }

    /// The line that says `what` lifted a pause of `repository`, and whether
    /// its dispatch goes on or what it waits for still.
    fn lifted_line(&self, repository: &str, what: &str) -> String {
        let held: Vec<&str> = self
            .pauses
            .get(repository)
            .map(|pauses| {
                pauses
                    .iter()
                    .map(|pause| pause.kind().waits_for())
                    .collect()
            })
            .unwrap_or_default();
        if held.is_empty() {
            format!("sf daemon: {what}, and the dispatch of {repository} goes on (16.3, VAL-6a)")
        } else {
            format!(
                "sf daemon: {what}, and the dispatch of {repository} stays paused until {}",
                held.join(" and ")
            )
        }
    }

    /// Why the dispatch of `repository` pauses, the first reason where it
    /// has several, or `None` where it does not.
    fn paused(&self, repository: &str) -> Option<&Pause> {
        self.pauses
            .get(repository)
            .and_then(|pauses| pauses.first())
    }

    /// Why the dispatch of `repository` pauses, a line for each reason, as
    /// its dashboard shows them (15.5, 16.3): an invalid policy with what
    /// makes it so, and a workflow audit with each finding.
    pub(super) fn reasons(&self, repository: &str) -> Vec<String> {
        self.pauses
            .get(repository)
            .into_iter()
            .flatten()
            .map(|pause| match pause {
                Pause::Policy { commit, fault } => {
                    format!("the policy at {} is invalid: {fault} (16.3)", commit.0)
                }
                Pause::Workflows { commit, findings } => format!(
                    "the workflow audit at {} finds: {} (VAL-6a)",
                    commit.0,
                    findings
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            })
            .collect()
    }

    /// Whether no issue of `repository` is claimed: its dispatch pauses, or
    /// no tick has yet read its policy and audited its workflows, as after
    /// a read that failed at the daemon's start. The audit fails closed, so
    /// a repository is dispatched from its first audited head (VAL-6a).
    pub(super) fn holds(&self, repository: &str) -> bool {
        self.paused(repository).is_some()
            || !self.heads.get(repository).is_some_and(|head| head.audited)
    }

    /// The `[limits]` of the valid policy that the last read found at the
    /// head of the default branch of `repository`, where it found one.
    pub(super) fn limits(&self, repository: &str) -> Option<&policy::Limits> {
        self.heads
            .get(repository)
            .and_then(|head| head.limits.as_ref())
    }

    /// Takes in that the policy of `repository` at `commit` is invalid with
    /// `fault`, as a tick or the claim of one of its issues read it (8.2,
    /// 16.3): the repository pauses from now, which is logged once for each
    /// head.
    pub(super) fn invalid(
        &mut self,
        repository: &str,
        commit: Sha,
        fault: PolicyFault,
        log: &dyn Fn(&str),
    ) {
        if self
            .heads
            .get(repository)
            .is_some_and(|known| known.commit == commit && known.limits.is_none())
        {
            return;
        }
        // A head that a claim read first is audited by the next tick; one
        // that a tick audited keeps it.
        let audited = self
            .heads
            .get(repository)
            .is_some_and(|known| known.commit == commit && known.audited);
        self.heads.insert(
            repository.to_owned(),
            Head {
                commit: commit.clone(),
                limits: None,
                audited,
            },
        );
        let pause = Pause::Policy { commit, fault };
        log(&pause.line(repository));
        self.set(repository, pause);
    }

    /// Sets `pause` on `repository`, in the place of one for the same
    /// reason.
    fn set(&mut self, repository: &str, pause: Pause) {
        let pauses = self.pauses.entry(repository.to_owned()).or_default();
        pauses.retain(|held| held.kind() != pause.kind());
        pauses.push(pause);
    }

    /// Lifts the pause of `repository` for the reason of `kind`: whether it
    /// had one.
    fn lift(&mut self, repository: &str, kind: Kind) -> bool {
        let Some(pauses) = self.pauses.get_mut(repository) else {
            return false;
        };
        let lifted = pauses.iter().any(|held| held.kind() == kind);
        pauses.retain(|held| held.kind() != kind);
        if pauses.is_empty() {
            self.pauses.remove(repository);
        }
        lifted
    }

    /// Logs that the read of `repository` failed with `what`, once for as
    /// long as it fails in the same way.
    fn unreadable(&mut self, repository: &str, what: &str, log: &dyn Fn(&str)) {
        let line = format!(
            "sf daemon: the policy of {repository} is not validated and its workflows are not \
             audited on this tick, and its dispatch stays as the last read left it (16.3, \
             VAL-6a): {what}"
        );
        if self.failed.get(repository) != Some(&line) {
            log(&line);
            self.failed.insert(repository.to_owned(), line);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use factory_core::workflow_audit::Condition;

    use super::*;

    const REPOSITORY: &str = "sapientpants/sf-scratch";

    fn sha(text: &str) -> Sha {
        Sha(text.to_owned())
    }

    /// A log that keeps its lines.
    #[derive(Default)]
    struct Log(RefCell<Vec<String>>);

    impl Log {
        fn line(&self, line: &str) {
            self.0.borrow_mut().push(line.to_owned());
        }

        fn take(&self) -> Vec<String> {
            self.0.take()
        }
    }

    /// A finding of the workflow `path`.
    fn finding(path: &str, condition: Condition) -> Finding {
        Finding {
            path: path.to_owned(),
            condition,
        }
    }

    /// 16.3: an invalid policy pauses the repository and is logged once for
    /// each head; a later invalid head takes the place of the earlier, and a
    /// valid one ends the pause, with its limits held from then.
    #[test]
    fn an_invalid_head_pauses_once_and_a_valid_one_ends_it() {
        let log = Log::default();
        let log_line = |line: &str| log.line(line);
        let mut heads = Heads::default();
        heads.invalid(REPOSITORY, sha("c1"), PolicyFault::Missing, &log_line);
        heads.invalid(REPOSITORY, sha("c1"), PolicyFault::Missing, &log_line);
        let lines = log.take();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(&format!("the policy of {REPOSITORY} at c1 is invalid")));
        assert_eq!(heads.limits(REPOSITORY), None);

        heads.take_in(
            REPOSITORY,
            sha("c2"),
            Err(PolicyFault::Missing),
            Vec::new(),
            &log_line,
        );
        assert_eq!(log.take().len(), 1);
        assert_eq!(
            heads.paused(REPOSITORY),
            Some(&Pause::Policy {
                commit: sha("c2"),
                fault: PolicyFault::Missing
            })
        );
        assert_eq!(heads.paused("sapientpants/sf-second"), None);

        let limits = policy::Limits::default();
        heads.take_in(
            REPOSITORY,
            sha("c3"),
            Ok(limits.clone()),
            Vec::new(),
            &log_line,
        );
        assert_eq!(
            log.take(),
            [format!(
                "sf daemon: the policy of {REPOSITORY} at c3 is valid, and the dispatch of \
                 {REPOSITORY} goes on (16.3, VAL-6a)"
            )]
        );
        assert_eq!(heads.paused(REPOSITORY), None);
        assert_eq!(heads.limits(REPOSITORY), Some(&limits));

        // A valid head of a repository that was not paused ends nothing.
        heads.take_in(REPOSITORY, sha("c4"), Ok(limits), Vec::new(), &log_line);
        assert!(log.take().is_empty());
    }

    /// VAL-6a, 15.1: a head whose workflow audit has findings pauses the
    /// repository, and the line names the repository, the commit, each
    /// workflow with a finding and the condition that it fails. The pause
    /// stands beside that of an invalid policy, each lifted alone, and the
    /// first head whose audit passes lifts it.
    #[test]
    fn a_finding_pauses_beside_an_invalid_policy_and_each_ends_alone() {
        let log = Log::default();
        let log_line = |line: &str| log.line(line);
        let mut heads = Heads::default();
        let limits = policy::Limits::default();
        let findings = vec![
            finding(".github/workflows/triage.yml", Condition::NotAcknowledged),
            finding(
                ".github/workflows/ci.yml",
                Condition::SecretsInherit("build".to_owned()),
            ),
        ];
        heads.take_in(
            REPOSITORY,
            sha("c1"),
            Ok(limits.clone()),
            findings.clone(),
            &log_line,
        );
        let lines = log.take();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(
            lines[0],
            format!(
                "sf daemon: the workflow audit of {REPOSITORY} at c1 finds 2 conditions failed: {}; {}. \
                 No issue of {REPOSITORY} is claimed until the audit of the head of its default \
                 branch passes; its runs go on, and every other repository is dispatched \
                 (VAL-6a, 16.3, 8.3)",
                findings[0], findings[1],
            )
        );
        assert!(lines[0].contains("`.github/workflows/triage.yml`: it is a base-context workflow"));
        assert!(lines[0].contains("`.github/workflows/ci.yml`: it runs in the context of a factory ref and job `build` uses `secrets: inherit`"));
        assert_eq!(
            heads.paused(REPOSITORY),
            Some(&Pause::Workflows {
                commit: sha("c1"),
                findings: findings.clone()
            })
        );
        // The limits of the valid policy hold all the same.
        assert_eq!(heads.limits(REPOSITORY), Some(&limits));

        // The next head has both.
        heads.take_in(
            REPOSITORY,
            sha("c2"),
            Err(PolicyFault::Missing),
            findings[..1].to_vec(),
            &log_line,
        );
        let lines = log.take();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains(
            "the workflow audit of sapientpants/sf-scratch at c2 finds 1 condition failed"
        ));
        assert!(lines[1].contains("the policy of sapientpants/sf-scratch at c2 is invalid"));

        // The audit passes and the policy is still invalid: the repository
        // stays paused, and the line says for what.
        heads.take_in(
            REPOSITORY,
            sha("c3"),
            Err(PolicyFault::Missing),
            Vec::new(),
            &log_line,
        );
        let lines = log.take();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(
            lines[1],
            format!(
                "sf daemon: the workflow audit of {REPOSITORY} at c3 passes, and the dispatch of \
                 {REPOSITORY} stays paused until a valid policy at the head (16.3)"
            )
        );
        assert!(matches!(
            heads.paused(REPOSITORY),
            Some(Pause::Policy { .. })
        ));

        // A valid policy whose head has a finding again: the policy's pause
        // ends, and the audit's holds.
        heads.take_in(
            REPOSITORY,
            sha("c4"),
            Ok(limits.clone()),
            findings[1..].to_vec(),
            &log_line,
        );
        let lines = log.take();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(
            lines[1],
            format!(
                "sf daemon: the policy of {REPOSITORY} at c4 is valid, and the dispatch of \
                 {REPOSITORY} stays paused until a head whose workflow audit passes (VAL-6a)"
            )
        );

        heads.take_in(REPOSITORY, sha("c5"), Ok(limits), Vec::new(), &log_line);
        assert_eq!(
            log.take(),
            [format!(
                "sf daemon: the workflow audit of {REPOSITORY} at c5 passes, and the dispatch of \
                 {REPOSITORY} goes on (16.3, VAL-6a)"
            )]
        );
        assert_eq!(heads.paused(REPOSITORY), None);
    }

    /// VAL-6a: a head at which a claim found the policy invalid is not yet
    /// audited, so the next tick audits it, and a head that a tick audited
    /// stays so when a claim finds the same.
    #[test]
    fn a_head_that_a_claim_read_first_is_audited_by_the_next_tick() {
        let log = Log::default();
        let log_line = |line: &str| log.line(line);
        let mut heads = Heads::default();
        heads.invalid(REPOSITORY, sha("c1"), PolicyFault::Missing, &log_line);
        assert!(!heads.heads[REPOSITORY].audited);
        heads.take_in(
            REPOSITORY,
            sha("c1"),
            Err(PolicyFault::Missing),
            Vec::new(),
            &log_line,
        );
        assert!(heads.heads[REPOSITORY].audited);
        // The pause of the policy is logged once for the head.
        assert_eq!(log.take().len(), 1);
        heads.invalid(REPOSITORY, sha("c1"), PolicyFault::Missing, &log_line);
        assert!(heads.heads[REPOSITORY].audited);
        heads.invalid(REPOSITORY, sha("c2"), PolicyFault::Missing, &log_line);
        assert!(!heads.heads[REPOSITORY].audited);
    }

    /// VAL-6a: a repository of which no tick has audited a head, as where
    /// every read failed since the daemon's start, is held, and so is one
    /// that a pause holds; the first audited head that passes lets it go.
    #[test]
    fn a_repository_is_held_until_a_tick_audits_its_head() {
        let log = Log::default();
        let log_line = |line: &str| log.line(line);
        let mut heads = Heads::default();
        heads.unreadable(REPOSITORY, "a", &log_line);
        assert!(heads.holds(REPOSITORY));
        heads.take_in(
            REPOSITORY,
            sha("c1"),
            Ok(policy::Limits::default()),
            vec![finding(
                ".github/workflows/ci.yml",
                Condition::NoTopLevelPermissions,
            )],
            &log_line,
        );
        assert!(heads.holds(REPOSITORY));
        heads.take_in(
            REPOSITORY,
            sha("c2"),
            Ok(policy::Limits::default()),
            Vec::new(),
            &log_line,
        );
        assert!(!heads.holds(REPOSITORY));
        // A read that fails later leaves it as the last read left it.
        heads.unreadable(REPOSITORY, "b", &log_line);
        assert!(!heads.holds(REPOSITORY));
    }

    /// A read that fails is logged once for as long as it fails in the same
    /// way, and again where it fails in another.
    #[test]
    fn a_failed_read_is_logged_once_for_each_failure() {
        let log = Log::default();
        let log_line = |line: &str| log.line(line);
        let mut heads = Heads::default();
        heads.unreadable(REPOSITORY, "a", &log_line);
        heads.unreadable(REPOSITORY, "a", &log_line);
        heads.unreadable(REPOSITORY, "b", &log_line);
        let lines = log.take();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].starts_with(&format!(
                "sf daemon: the policy of {REPOSITORY} is not validated and its workflows are \
                 not audited on this tick"
            )) && lines[0].ends_with(": a"),
            "{lines:?}"
        );
        assert!(lines[1].ends_with(": b"), "{lines:?}");
    }
}
