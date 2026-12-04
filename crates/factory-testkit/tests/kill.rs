//! SIGKILL and SIGTERM for a process that a test started (19.4).

use std::os::unix::process::ExitStatusExt as _;

use factory_proc::Command;
use factory_testkit::kill::{sigkill, sigterm};

#[tokio::test]
async fn a_process_is_killed_by_sigkill() {
    let mut command = Command::new("/bin/sleep");
    command.arg("30");
    let mut process = command.spawn(tokio::io::sink()).await.unwrap();
    sigkill(process.id()).unwrap();
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), process.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.signal(), Some(9));
}

#[test]
fn a_pid_beyond_the_range_of_a_pid_is_an_error() {
    assert!(sigkill(u32::MAX).is_err());
}

#[tokio::test]
async fn a_process_is_ended_by_sigterm() {
    let mut command = Command::new("/bin/sleep");
    command.arg("30");
    let mut process = command.spawn(tokio::io::sink()).await.unwrap();
    sigterm(process.id()).unwrap();
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), process.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.signal(), Some(15));
    assert!(sigterm(u32::MAX).is_err());
}
