//! The GitHub trait, octocrab adapter, gateway and GraphQL documents (SPEC 19.1).
//!
//! M1a begins it with App authentication (GH-12) and the part of the gateway
//! of 5.8 that M1a builds: the serial queue for mutations (GH-13), the
//! retries (GH-14) and the pinned API version (GH-17), with the class that
//! every mutation carries for the priorities between runs and the budget
//! (GH-15, GH-16). M2 ranks the mutations that wait by that class,
//! supersedes a waiting write to a comment or a check run (GH-13), and keeps
//! the requests that create content within the budget of each installation
//! (GH-16).
//! The reads that the claim makes of a repository and of an issue follow
//! (8.2), with the policy at a default-branch commit (INV-10), and the one
//! way that every written text takes, with the search of the literal-token
//! scan and the encoder (SEC-13, GH-5a). The writes of the claim follow (8.2,
//! steps 3 to 5), and those of the pull request at publish (8.5, 9.4), with
//! the status comment that the claim creates and later writes edit (5.4),
//! the read of the check runs of a head that the `ci` wait makes (VAL-8),
//! and the factory's own checks that `publish` reports (5.5). The writes of
//! `done` close the issue and delete the work branch (12.3), and `publish`
//! files the follow-up issues of a run (6.5, 8.5). The daemon keeps the
//! dashboard issue of each repository and nudges a pull request there
//! (15.5, PR-3). `sf rebuild`
//! reads the work branches, the ancestry of a commit and the factory checks
//! of a run (8.4).

pub mod app;
pub mod blockers;
pub mod checks;
pub mod comment;
pub mod commit;
pub mod dashboard;
pub mod done;
pub mod filed;
pub mod gateway;
pub mod issue;
pub mod key;
pub mod permissions;
pub mod probe;
pub mod pulls;
pub mod queue;
pub mod reads;
pub mod rebuild;
pub mod status;
pub mod text;
pub mod timer;
pub mod writes;
