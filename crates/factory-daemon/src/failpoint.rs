//! Failpoints, behind the feature `failpoints` of this crate (19.2), for the
//! tests of the rows "One foreground run (M1)" and "Process crash" of 19.4,
//! which kill `sf run` or `sf daemon` with SIGKILL after an external write or
//! at the boundary between two stages, `stage-<from>-<to>`.
//!
//! A failpoint is a name. Where the process was started with
//! [`VARIABLE`] set to that name, it writes `failpoint <name>` as a line to
//! stdout when it comes to the point, and then waits for the SIGKILL that
//! the test sends it: it makes no further step, writes nothing to the store
//! and sends nothing to GitHub. A build without the feature has no such
//! wait.

/// The variable that names the failpoint to stop at.
pub const VARIABLE: &str = "SF_FAILPOINT";

/// Stops the process at the failpoint `name`, where [`VARIABLE`] names it,
/// and otherwise does nothing.
pub fn hit(name: &str) {
    #[cfg(feature = "failpoints")]
    if std::env::var(VARIABLE).is_ok_and(|value| value == name) {
        use std::io::Write as _;
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "failpoint {name}");
        let _ = stdout.flush();
        loop {
            std::thread::park();
        }
    }
    #[cfg(not(feature = "failpoints"))]
    let _ = name;
}
