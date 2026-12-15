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
//! A pause belongs to one repository and carries its reason, a [`Pause`],
//! so that another reason, as the workflow audit of VAL-6a, pauses the
//! dispatch beside it in the same way, and each is lifted alone. A read
//! that fails leaves the repository as the last read left it, and is
//! logged once for as long as it fails in the same way.

use std::collections::HashMap;

use factory_core::config::OperatorConfig;
use factory_core::engine::Sha;
use factory_core::policy;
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
        }
    }

    /// Its reason, of which a repository has one pause at a time.
    fn kind(&self) -> Kind {
        match self {
            Self::Policy { .. } => Kind::Policy,
        }
    }
}

/// The reason of a [`Pause`], without what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Policy,
}

/// The head of a default branch that a tick read, with the limits of a
/// valid policy at it.
#[derive(Debug)]
struct Head {
    commit: Sha,
    limits: Option<policy::Limits>,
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
    /// The step of 8.3 that validates the policy (16.3): for each
    /// repository of `config`, the head of its default branch, and the
    /// policy at it where the head changed, each pause that it starts or
    /// lifts logged with `log`.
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
                .is_some_and(|known| known.commit == head)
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
            self.failed.remove(&name);
            match at.read {
                Ok(governing) => self.valid(&name, at.commit, governing.policy.limits, log),
                Err(fault) => self.invalid(&name, at.commit, fault, log),
            }
        }
    }

    /// Why the dispatch of `repository` pauses, the first reason where it
    /// has several, or `None` where it does not.
    pub(super) fn paused(&self, repository: &str) -> Option<&Pause> {
        self.pauses
            .get(repository)
            .and_then(|pauses| pauses.first())
    }

    /// The `[limits]` of the valid policy that the last read found at the
    /// head of the default branch of `repository`, where it found one.
    pub(super) fn limits(&self, repository: &str) -> Option<&policy::Limits> {
        self.heads
            .get(repository)
            .and_then(|head| head.limits.as_ref())
    }

    fn valid(&mut self, repository: &str, commit: Sha, limits: policy::Limits, log: &dyn Fn(&str)) {
        if self.lift(repository, Kind::Policy) {
            log(&format!(
                "sf daemon: the policy of {repository} at {} is valid, and the dispatch of \
                 {repository} goes on (16.3)",
                commit.0,
            ));
        }
        self.heads.insert(
            repository.to_owned(),
            Head {
                commit,
                limits: Some(limits),
            },
        );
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
        self.heads.insert(
            repository.to_owned(),
            Head {
                commit: commit.clone(),
                limits: None,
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
            "sf daemon: the policy of {repository} is not validated on this tick, and its \
             dispatch stays as the last read left it (16.3): {what}"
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

        heads.invalid(REPOSITORY, sha("c2"), PolicyFault::Missing, &log_line);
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
        heads.valid(REPOSITORY, sha("c3"), limits.clone(), &log_line);
        assert_eq!(
            log.take(),
            [format!(
                "sf daemon: the policy of {REPOSITORY} at c3 is valid, and the dispatch of \
                 {REPOSITORY} goes on (16.3)"
            )]
        );
        assert_eq!(heads.paused(REPOSITORY), None);
        assert_eq!(heads.limits(REPOSITORY), Some(&limits));

        // A valid head of a repository that was not paused ends nothing.
        heads.valid(REPOSITORY, sha("c4"), limits, &log_line);
        assert!(log.take().is_empty());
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
                "sf daemon: the policy of {REPOSITORY} is not validated on this tick"
            )) && lines[0].ends_with(": a"),
            "{lines:?}"
        );
        assert!(lines[1].ends_with(": b"), "{lines:?}");
    }
}
