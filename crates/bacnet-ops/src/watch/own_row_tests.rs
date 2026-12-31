//! The object's COV_Increment, which the hub asks for by itself to weigh its
//! checks and the reads of calls, stays out of what the application sees,
//! whatever the device makes of it; asked for by the application too, it has
//! its row (#3320).

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_services::rpm::ReadAccessResult;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::PropertyValue;
use tokio::time::Instant;

use super::check_tests::{increment, silently, watching};
use super::hub::{Lifetime, Phase, Reads, Sample, Samples, WatchOptions};
use super::test_lab::{LAB, Lab, ai, object};
use super::{Point, Via, Watch, WatchControl, Watched};
use crate::format::PropertyError;

const SECOND: Duration = Duration::from_secs(1);

/// How often the hubs here check, unless a test says otherwise.
const CHECK: Duration = Duration::from_secs(60);

const INCREMENT: PropertyIdentifier = PropertyIdentifier::COV_INCREMENT;

/// What [`Reads::value`] reads of an analog input.
const VALUE: [PropertyIdentifier; 4] = [
    PropertyIdentifier::PRESENT_VALUE,
    PropertyIdentifier::STATUS_FLAGS,
    PropertyIdentifier::UNITS,
    PropertyIdentifier::OBJECT_NAME,
];

/// A hub that polls every 10 s and checks as `check_every` says.
fn options(check_every: Option<Duration>, reads: Reads) -> WatchOptions {
    WatchOptions {
        lifetime: Lifetime::MAX,
        poll_every: 10 * SECOND,
        check_every,
        reads,
        ..WatchOptions::default()
    }
}

/// One point of a device that leaves each request for a COV_Increment
/// unanswered.
struct One {
    lab: Lab,
    lease: super::hub::Lease,
    samples: Samples,
    watch: Watch,
    control: WatchControl,
}

impl One {
    async fn start(options: WatchOptions, point: Point, has: impl FnOnce(&Lab)) -> Self {
        let lab = Lab::start(options).await;
        lab.silent(|silent| silent.every = Some(INCREMENT));
        has(&lab);
        let watch = lab.hub.stream([point.clone()]).unwrap();
        let lease = lab.hub.watch(point).unwrap();
        let samples = lease.samples();
        let control = watch.control();
        tokio::time::sleep(20 * SECOND).await;
        Self {
            lab,
            lease,
            samples,
            watch,
            control,
        }
    }

    /// The point's rows, and all that its samples since the last time had, are
    /// of `properties`.
    fn has_only(&mut self, properties: &[PropertyIdentifier], when: &str) {
        let rows = self.lease.snapshot().rows;
        let rows: Vec<_> = rows.iter().map(|(property, _)| *property).collect();
        assert_eq!(rows, properties, "{when}");
        while let Some(Sample { values, .. }) = self.samples.try_next() {
            for (property, _) in values.iter().flatten() {
                assert!(properties.contains(property), "{when}: {values:?}");
            }
        }
    }

    /// Two check reads go, or as many polls.
    async fn two_checks(&self) {
        let before = self.lease.snapshot();
        tokio::time::sleep(2 * CHECK + 10 * SECOND).await;
        let after = self.lease.snapshot();
        let read = |of: &super::hub::Snapshot| of.checks + of.polls;
        assert!(read(&after) >= read(&before) + 2, "{after:?}");
    }

    /// A call's read of the point, which came `within` that: too soon for any
    /// that the hub makes by itself, whose polls go 10 s apart.
    async fn call(&self, within: Duration) {
        // Clear of the hub's own polls.
        tokio::time::sleep(3 * SECOND).await;
        let before = self.lease.snapshot();
        assert_eq!(self.control.read_again(), Ok(1));
        tokio::time::sleep(within).await;
        let after = self.lease.snapshot();
        assert_eq!(
            after.checks + after.polls,
            before.checks + before.polls + 1,
            "the call's read: {after:?}"
        );
    }

    async fn stop(self) {
        drop((self.lease, self.samples, self.watch, self.control));
        self.lab.stop().await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_increment_that_only_the_checks_want_has_no_row() {
    let options = options(Some(CHECK), Reads::value());
    let mut one = One::start(options, object(ai(1)), |_| {}).await;
    one.has_only(&VALUE, "started");
    one.two_checks().await;
    one.has_only(&VALUE, "checked twice");
    one.call(SECOND).await;
    one.has_only(&VALUE, "read again");
    assert_eq!(one.lease.snapshot().state, Phase::Live);
    one.stop().await;
}

/// Nor where a call is all that asks for it.
#[tokio::test(start_paused = true)]
async fn an_unanswered_increment_that_only_a_call_wants_has_no_row() {
    let options = options(None, Reads::value());
    let mut one = One::start(options, object(ai(1)), |_| {}).await;
    for time in ["first call", "second call"] {
        // The first loses requests for the increment, and this hub reads nothing
        // by itself.
        one.call(CHECK).await;
        one.has_only(&VALUE, time);
    }
    one.stop().await;
}

/// Nor for a point that is only polled, whose start asked for it all the same.
#[tokio::test(start_paused = true)]
async fn a_polled_point_has_no_row_of_the_hubs_own() {
    let options = options(Some(CHECK), Reads::value());
    let refuses = |lab: &Lab| lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
    let mut one = One::start(options, object(ai(1)), refuses).await;
    one.has_only(&VALUE, "started");
    one.two_checks().await;
    let polled = one.lease.snapshot();
    assert_eq!((polled.checks, polled.polls > 2), (0, true));
    one.has_only(&VALUE, "polled");
    one.call(SECOND).await;
    one.has_only(&VALUE, "read again");
    one.stop().await;
}

/// Nor for one read again after its device was silent.
#[tokio::test(start_paused = true)]
async fn a_point_cut_off_comes_back_without_the_hubs_own_row() {
    let options = options(Some(CHECK), Reads::value());
    let mut one = One::start(options, object(ai(1)), |_| {}).await;
    one.lab.quirks.muted.store(true, Ordering::Relaxed);
    tokio::time::sleep(3 * CHECK).await;
    assert_eq!(one.lease.snapshot().state, Phase::Unreachable);
    one.lab.quirks.muted.store(false, Ordering::Relaxed);
    tokio::time::sleep(10 * CHECK).await;
    assert_eq!(one.lease.snapshot().state, Phase::Live);
    one.has_only(&VALUE, "back");
    one.stop().await;
}

/// An application that asks for the increment too sees that it has no value, be
/// it asked for in the polls or by the first read alone.
#[tokio::test(start_paused = true)]
async fn an_unanswered_increment_that_the_application_reads_has_its_row() {
    let mut first = Reads::value();
    first.first.push(INCREMENT);
    for reads in [Reads::points(), first] {
        let case = format!("{reads:?}");
        let options = options(Some(CHECK), reads);
        let mut one = One::start(options, object(ai(1)), |_| {}).await;
        let empty = (INCREMENT, Err(PropertyError::NoValue));
        let has_row = |one: &One, when: &str| {
            let snapshot = one.lease.snapshot();
            let row = snapshot.rows.iter().find(|(p, _)| *p == INCREMENT);
            assert_eq!(row, Some(&empty), "{when}, {case}: {snapshot:?}");
        };
        has_row(&one, "started");
        one.two_checks().await;
        has_row(&one, "checked twice");
        // The start's sample, and one of each check.
        let samples = std::iter::from_fn(|| one.samples.try_next());
        let samples: Vec<_> = samples
            .filter(|sample| sample.via != Via::Notification)
            .collect();
        assert!(samples.len() >= 3, "{case}: {samples:?}");
        for Sample { values, .. } in &samples {
            let has = values.as_ref().is_ok_and(|rows| rows.contains(&empty));
            assert!(has, "{case}: {values:?}");
        }
        one.call(SECOND).await;
        has_row(&one, "read again");
        one.stop().await;
    }
}

/// Nor is the name, which the application has from the first read, taken for one
/// of the hub's own: each later check or poll says that it has no value.
#[tokio::test(start_paused = true)]
async fn an_unanswered_name_has_its_row_in_later_samples() {
    let name = PropertyIdentifier::OBJECT_NAME;
    for (refused, via) in [(false, Via::Check), (true, Via::Poll)] {
        let nameless = |lab: &Lab| {
            lab.silent(|silent| silent.every = Some(name));
            lab.quirks.refuse_cov.store(refused, Ordering::Relaxed);
        };
        let options = options(Some(CHECK), Reads::value());
        let mut one = One::start(options, object(ai(1)), nameless).await;
        one.two_checks().await;
        let samples = std::iter::from_fn(|| one.samples.try_next());
        let samples: Vec<_> = samples.filter(|sample| sample.via == via).collect();
        assert!(samples.len() >= 2, "{via:?}: {samples:?}");
        let empty = (name, Err(PropertyError::NoValue));
        for Sample { values, .. } in &samples {
            let has = values.as_ref().is_ok_and(|rows| rows.contains(&empty));
            assert!(has, "{via:?}: {values:?}");
        }
        one.stop().await;
    }
}

/// A point that watches the increment itself has its value from each read.
#[tokio::test(start_paused = true)]
async fn a_point_that_watches_the_increment_keeps_its_row() {
    let watched = Point {
        watched: Watched::Property {
            property: INCREMENT,
            index: None,
        },
        ..object(ai(1))
    };
    let answers = |lab: &Lab| lab.silent(|silent| silent.every = None);
    let mut one = One::start(options(Some(CHECK), Reads::value()), watched, answers).await;
    let rows = [INCREMENT, VALUE[1], VALUE[2], VALUE[3]];
    one.has_only(&rows, "started");
    one.two_checks().await;
    one.has_only(&rows, "checked twice");
    one.call(SECOND).await;
    one.has_only(&rows, "read again");
    let snapshot = one.lease.snapshot();
    assert!(snapshot.rows[0].1.is_ok(), "{snapshot:?}");
    one.stop().await;
}

/// Leaves the increment out of an answer.
fn left_out(results: &mut Vec<ReadAccessResult>) {
    for result in results {
        let list = &mut result.list_of_results;
        list.retain(|of| of.property_identifier != INCREMENT);
    }
}

/// A call's read asks for the increment as the point is suspect, its check not
/// due. A notification without the value that comes before the answer ends the
/// suspicion, and the read counts as the check that was due then: the increment
/// it has is the hub's own all the same.
#[tokio::test(start_paused = true)]
async fn a_read_for_a_call_that_becomes_the_check_due_shows_no_increment() {
    let every = 10 * SECOND;
    let lab = Lab::start(options(Some(every), Reads::value())).await;
    increment(&lab, 1.0).await;
    *lab.quirks.alter_rpm.lock().unwrap() = Some(left_out);
    let watch = lab.hub.stream([object(ai(1))]).unwrap();
    let control = watch.control();
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    tokio::time::sleep(5 * SECOND).await;
    *lab.quirks.alter_rpm.lock().unwrap() = None;
    *lab.quirks.rpm_takes.lock().unwrap() = Duration::from_millis(900);
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    watching(&lease, |snapshot| snapshot.checks == 1).await;
    assert!(lease.shared.suspect());
    // The next check is due 900 ms before the read that confirms this one.
    tokio::time::sleep(every - Duration::from_millis(600)).await;
    let (from, checks) = (Instant::now(), lease.snapshot().checks);
    lab.note_reads();
    control.read_again().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(lab.reads(from).len(), 1, "the call's read is out");
    let flags = (PropertyIdentifier::STATUS_FLAGS, vec![0x82, 0x04, 0x00]);
    lab.notify_values(lease.shared.process, LAB, ai(1), vec![flags]);
    tokio::time::sleep(SECOND).await;
    assert_eq!(lab.reads(from).len(), 1);
    assert!(!lease.shared.suspect());
    assert_eq!(lease.snapshot().checks, checks + 1);
    let rows = lease.snapshot().rows;
    let rows: Vec<_> = rows.iter().map(|(property, _)| *property).collect();
    assert_eq!(rows, VALUE);
    drop((watch, control, lease));
    lab.stop().await;
}
