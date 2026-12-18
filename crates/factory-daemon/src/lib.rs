//! Supervisor, scheduler, reconciler, effect executors and control API (SPEC 19.1).

pub mod advisory;
pub mod asks;
pub mod contract;
pub mod control;
pub mod credential;
pub mod daemon;
pub mod doctor;
pub mod failpoint;
pub mod host;
pub mod logging;
pub mod rebuild;
pub mod run;
pub mod sandbox_exec;
pub mod sandbox_init;
pub mod session;
pub mod status;
pub mod stop;
pub mod supervise;
pub mod switch;

/// The processes of `factory-proc`, for `factory-cli` and its tests, which
/// depend on this crate alone (19.1).
pub use factory_proc as process;
