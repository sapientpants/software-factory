//! The GitHub trait, octocrab adapter, gateway and GraphQL documents (SPEC 19.1).
//!
//! M1a begins it with App authentication (GH-12) and the part of the gateway
//! of 5.8 that M1a builds: the serial queue for mutations (GH-13), the
//! retries (GH-14) and the pinned API version (GH-17).

pub mod app;
pub mod gateway;
pub mod key;
pub mod permissions;
pub mod timer;
