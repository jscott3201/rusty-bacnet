//! `RequestSettings`: its defaults, each refusal and each boundary.

use super::*;

const MS: Duration = Duration::from_millis(1);
const LONGEST: Duration = Duration::from_millis(u32::MAX as u64);

/// The setters are `const fn`, so a settings value can be a constant.
const QUICK: RequestSettings = RequestSettings::new()
    .with_apdu_timeout(Duration::from_millis(250))
    .with_apdu_retries(0)
    .with_segment_timeout(Duration::from_millis(100))
    .with_min_request_interval(Duration::from_millis(20));

fn message(settings: RequestSettings) -> String {
    match settings.validate() {
        Err(error @ Error::InvalidConfig(_)) => error.to_string(),
        other => panic!("expected a configuration refusal, got {other:?}"),
    }
}

#[test]
fn the_defaults_are_six_seconds_three_retries_and_no_pacing() {
    let settings = RequestSettings::new();
    assert_eq!(settings, RequestSettings::default());
    assert_eq!(settings.apdu_timeout(), Duration::from_secs(6));
    assert_eq!(settings.apdu_retries(), 3);
    assert_eq!(settings.segment_timeout(), Duration::from_secs(6));
    assert!(!settings.segment_timeout_is_set());
    assert_eq!(settings.min_request_interval(), Duration::ZERO);
    assert!(settings.validate().is_ok());
}

#[test]
fn a_constant_reads_back_what_it_was_given() {
    assert_eq!(QUICK.apdu_timeout(), Duration::from_millis(250));
    assert_eq!(QUICK.apdu_retries(), 0);
    assert_eq!(QUICK.segment_timeout(), Duration::from_millis(100));
    assert!(QUICK.segment_timeout_is_set());
    assert_eq!(QUICK.min_request_interval(), Duration::from_millis(20));
    assert!(QUICK.validate().is_ok());
}

#[test]
fn an_unset_segment_timeout_follows_the_apdu_timeout() {
    let settings = RequestSettings::new().with_apdu_timeout(Duration::from_secs(2));
    assert_eq!(settings.segment_timeout(), Duration::from_secs(2));
    let set = settings.with_segment_timeout(Duration::from_secs(9));
    assert_eq!(set.segment_timeout(), Duration::from_secs(9));
    assert_eq!(set.apdu_timeout(), Duration::from_secs(2));
}

#[test]
fn the_apdu_timeout_is_one_millisecond_to_the_largest_a_device_states() {
    let with = |timeout| RequestSettings::new().with_apdu_timeout(timeout);
    assert!(with(MS).validate().is_ok());
    assert!(with(LONGEST).validate().is_ok());
    assert!(
        message(with(Duration::ZERO)).ends_with("APDU timeout 0 ms: must be 1 ms to 4294967295 ms")
    );
    assert!(
        message(with(LONGEST + MS))
            .ends_with("APDU timeout 4294967296 ms: must be 1 ms to 4294967295 ms")
    );
    assert!(
        message(with(Duration::from_secs(u64::MAX))).ends_with(": must be 1 ms to 4294967295 ms")
    );
}

#[test]
fn a_set_segment_timeout_has_the_same_range() {
    let with = |timeout| RequestSettings::new().with_segment_timeout(timeout);
    assert!(with(MS).validate().is_ok());
    assert!(with(LONGEST).validate().is_ok());
    assert!(
        message(with(Duration::ZERO))
            .ends_with("APDU segment timeout 0 ms: must be 1 ms to 4294967295 ms")
    );
    assert!(
        message(with(LONGEST + MS))
            .ends_with("APDU segment timeout 4294967296 ms: must be 1 ms to 4294967295 ms")
    );
}

#[test]
fn part_of_a_millisecond_is_refused_not_rounded() {
    let odd = Duration::from_micros(1_500);
    assert!(
        message(RequestSettings::new().with_apdu_timeout(odd))
            .ends_with("APDU timeout: must be a whole number of milliseconds")
    );
    assert!(
        message(RequestSettings::new().with_segment_timeout(odd))
            .ends_with("APDU segment timeout: must be a whole number of milliseconds")
    );
    // Less than a millisecond is not zero, so it is the fraction that is
    // refused; and past the range too, where a count cut to whole
    // milliseconds would read as the limit.
    for part in [Duration::from_nanos(1), LONGEST + MS / 2, Duration::MAX] {
        assert_eq!(
            message(RequestSettings::new().with_apdu_timeout(part)),
            "APDU timeout: must be a whole number of milliseconds"
        );
    }
}

#[test]
fn a_segment_timeout_can_be_taken_back() {
    let unset = QUICK.without_segment_timeout();
    assert!(!unset.segment_timeout_is_set());
    assert_eq!(unset.segment_timeout(), QUICK.apdu_timeout());
    assert_eq!(
        unset,
        QUICK.with_segment_timeout(MS).without_segment_timeout()
    );
    assert_eq!(
        unset.with_segment_timeout(Duration::from_millis(100)),
        QUICK
    );
}

#[test]
fn the_pacing_interval_is_at_most_an_hour() {
    let with = |interval| RequestSettings::new().with_min_request_interval(interval);
    assert_eq!(
        RequestSettings::MAX_MIN_REQUEST_INTERVAL,
        Duration::from_secs(3600)
    );
    assert!(with(Duration::ZERO).validate().is_ok());
    assert!(with(Duration::from_secs(3600)).validate().is_ok());
    // Pacing is not a property a Device states, so it may be any fraction.
    assert!(with(Duration::from_micros(1_500)).validate().is_ok());
    assert!(
        message(with(Duration::from_millis(3_600_001)))
            .ends_with("minimum request interval 3600001 ms: must be at most 3600000 ms")
    );
    // Half a millisecond past the hour is refused without a count: cut to
    // whole milliseconds it would be the limit.
    assert_eq!(
        message(with(Duration::from_secs(3600) + MS / 2)),
        "minimum request interval: must be at most 3600000 ms"
    );
}

#[test]
fn the_apdu_timeout_is_checked_before_the_segment_timeout_and_the_pacing() {
    let settings = RequestSettings::new()
        .with_apdu_timeout(Duration::ZERO)
        .with_segment_timeout(Duration::ZERO)
        .with_min_request_interval(Duration::from_secs(3601));
    assert!(message(settings).contains("APDU timeout 0 ms"));
    let settings = settings.with_apdu_timeout(MS);
    assert!(message(settings).contains("APDU segment timeout 0 ms"));
    let settings = settings.with_segment_timeout(MS);
    assert!(message(settings).contains("minimum request interval"));
}
