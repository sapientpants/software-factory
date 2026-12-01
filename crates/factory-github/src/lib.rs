//! The GitHub trait, octocrab adapter, gateway and GraphQL documents (SPEC 19.1).
//!
//! M1a begins it with App authentication (GH-12) and the part of the gateway
//! of 5.8 that M1a builds: the serial queue for mutations (GH-13), the
//! retries (GH-14) and the pinned API version (GH-17). The reads that the
//! claim makes of a repository and of an issue follow (8.2).

pub mod app;
pub mod gateway;
pub mod issue;
pub mod key;
pub mod permissions;
pub mod reads;
pub mod timer;
