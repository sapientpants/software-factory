//! SIGKILL for a process that a test started, as the row "One foreground run
//! (M1)" of 19.4 kills `sf run`: no handler runs, and nothing is flushed.

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

/// Sends SIGKILL to the process `pid`.
///
/// # Errors
///
/// Where the signal cannot be sent.
pub fn sigkill(pid: u32) -> std::io::Result<()> {
    let pid = i32::try_from(pid).map_err(std::io::Error::other)?;
    kill(Pid::from_raw(pid), Signal::SIGKILL).map_err(std::io::Error::from)
}
