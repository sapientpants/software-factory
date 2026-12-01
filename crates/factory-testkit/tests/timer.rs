//! The fake timer of the gateway: its clocks move by its waits and by
//! [`FakeTimer::advance`] alone, and it records each wait.

use std::time::Duration;

use factory_github::timer::Timer as _;
use factory_testkit::timer::FakeTimer;

#[tokio::test]
async fn a_wait_is_recorded_and_moves_both_clocks_at_once() {
    let timer = FakeTimer::new(0.25);
    let (now, wall) = (timer.now(), timer.wall());
    timer.sleep(Duration::from_secs(30)).await;
    timer.sleep(Duration::from_millis(5)).await;
    assert_eq!(
        timer.sleeps(),
        [Duration::from_secs(30), Duration::from_millis(5)]
    );
    let moved = Duration::from_millis(30_005);
    assert_eq!(timer.now(), now + moved);
    assert_eq!(timer.wall(), wall + moved);
}

#[test]
fn an_advance_moves_both_clocks_and_is_no_wait() {
    let timer = FakeTimer::new(0.25);
    let (now, wall) = (timer.now(), timer.wall());
    timer.advance(Duration::from_secs(7));
    assert!(timer.sleeps().is_empty());
    assert_eq!(timer.now(), now + Duration::from_secs(7));
    assert_eq!(timer.wall(), wall + Duration::from_secs(7));
}

#[test]
fn the_jitter_is_the_one_it_was_given() {
    assert!((FakeTimer::new(0.25).jitter() - 0.25).abs() < f64::EPSILON);
    assert!((FakeTimer::new(0.75).jitter() - 0.75).abs() < f64::EPSILON);
}
