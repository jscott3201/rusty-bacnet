//! The checker's bookkeeping, driven directly.

use std::cell::RefCell;
use std::rc::Rc;

use bacnet_mstp_codec::FrameType;
use bacnet_mstp_core::MstpCoreConfig;

use super::{Checker, Custody, Pass};
use crate::line::{Heard, Line};
use crate::model::{N_MIN_OCTETS, Params, Seen, T_NO_TOKEN, encode};
use crate::queues::QueueLog;

fn poll_from(source: u8) -> Seen {
    Seen {
        frame_type: FrameType::POLL_FOR_MASTER,
        destination: 1,
        source,
        data: Vec::new(),
    }
}

/// A Reply To Poll For Master deferred at its start waits again, and the
/// core may drop it at its limit with nothing on the line. A deadline
/// serviced past that limit lets it go, so the station is free to answer
/// the next poll, which it then owes.
#[test]
fn a_deferred_answer_dropped_at_its_limit_frees_the_station() {
    let mut config = MstpCoreConfig::STANDARD;
    config.station = 1;
    config.max_master = 15;
    let params = Params::new(&config);
    let mut storage = vec![0; 600];
    let line = Line::new(&mut storage, false, params.frame_abort);
    let mut checker = Checker::new(params, line, Rc::new(RefCell::new(QueueLog::default())));

    checker.heard(vec![Heard::Frame(poll_from(11))], 10_000);
    let answer = Seen {
        frame_type: FrameType::REPLY_TO_POLL_FOR_MASTER,
        destination: 11,
        source: 1,
        data: Vec::new(),
    };
    checker.handover(&encode(&answer), 15_000);
    assert!(checker.owed[0].handed);
    // A noise octet lands before the start, which the core refuses.
    checker.line.octet(0x00, 15_500, &mut Vec::new());
    checker.deferred(16_000);
    // Noise keeps the line busy past the answer's limit, about 18 ms after
    // the poll; then a deadline is serviced.
    checker.line.octet(0x00, 40_000, &mut Vec::new());
    checker.answers_due(50_000, None);
    assert!(checker.owed[0].released);

    checker.heard(vec![Heard::Frame(poll_from(12))], 60_000);
    let owed = checker.owed.last().expect("the second poll");
    assert_eq!(owed.from, 12);
    assert!(
        owed.required,
        "a free station owes the second poll an answer"
    );
}

/// An invalid frame on the line at `at`, as the checker hears it.
fn invalid_frame(checker: &mut Checker<'_>, at: u64) {
    let mut heard = Vec::new();
    checker.line.invalid(at, &mut heard);
    checker.heard(heard, at);
}

/// Station 0 of 0 and 1 retried its Token to 1 at 100 ms, and `before`
/// invalid frames followed, a millisecond apart. Its poll for a new
/// successor, to 1 (which is TS + 1 too), is handed over `silence` µs
/// after the last of them, and `after` more come before its start.
fn successor_search(before: u64, silence: u64, after: u64) {
    let mut config = MstpCoreConfig::STANDARD;
    config.station = 0;
    config.max_master = 1;
    let params = Params::new(&config);
    let mut storage = vec![0; 600];
    let line = Line::new(&mut storage, false, params.frame_abort);
    let mut checker = Checker::new(params, line, Rc::new(RefCell::new(QueueLog::default())));
    checker.line.last_activity = 100_000;
    checker.custody = Custody::Passed(Pass {
        to: 1,
        retried: true,
        base: 0,
    });
    checker.since = 100_000;
    let mut now = 100_000;
    for _ in 0..before {
        now += 1_000;
        invalid_frame(&mut checker, now);
    }
    now += silence;
    let poll = Seen {
        frame_type: FrameType::POLL_FOR_MASTER,
        destination: 1,
        source: 0,
        data: Vec::new(),
    };
    checker.handover(&encode(&poll), now);
    for _ in 0..after {
        invalid_frame(&mut checker, now);
    }
    checker.started(now + params.turnaround);
}

/// #2869: the poll may be the token the core generated once its successor
/// search was taken back, which only what followed its hand-over can stop.
#[test]
fn a_poll_that_may_be_generated_counts_events_from_its_hand_over() {
    successor_search(N_MIN_OCTETS - 1, T_NO_TOKEN, 2);
}

/// Without T_no_token of silence the poll can only be the successor search,
/// which more than Nmin_octets events since the retry end (SawTokenUser).
#[test]
#[should_panic(
    expected = "started a FindSuccessor poll after the line showed another station active"
)]
fn a_successor_search_stops_once_the_successor_uses_the_token() {
    let usage_timeout = Params::new(&MstpCoreConfig::STANDARD).usage_timeout;
    successor_search(N_MIN_OCTETS - 1, usage_timeout, 2);
}

/// A poll that may be generated still stops once more than Nmin_octets
/// events follow its hand-over (SawFrame).
#[test]
#[should_panic(
    expected = "started a FindSuccessor poll after the line showed another station active"
)]
fn a_poll_that_may_be_generated_stops_once_another_station_is_heard() {
    successor_search(0, T_NO_TOKEN, N_MIN_OCTETS + 1);
}
