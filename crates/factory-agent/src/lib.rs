//! The AgentDriver trait, Claude driver and event normalisation (SPEC 19.1).
//!
//! `driver` holds the interface of 10.1 and the session that a driver
//! starts, whose lines `record` keeps and `event` reads (AG-6). `session`
//! prepares a session of Claude Code, and `stream` holds its one message and
//! what the agent form of `sf sandbox exec` reads of the stream (CLI-6).

pub mod driver;
pub mod event;
pub mod record;
pub mod session;
pub mod stream;
