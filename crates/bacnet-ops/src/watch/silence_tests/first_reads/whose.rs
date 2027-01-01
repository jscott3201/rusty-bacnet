//! Which device answered the first reads: each point says of it what it says
//! after a start of its own.

use super::super::super::name_refusal_tests::KINDS;
use super::super::super::test_cases::by_case;
use super::super::super::test_lab::LAB;
use super::*;
use crate::device::test_bus::failure::Failure;

/// AI `input` of the lab device's address, and of `instance` wherever that
/// is.
fn pinned(input: u32, requests: Requests) -> Point {
    object_at(&requests.2.address(), ai(input))
}

fn following(input: u32, instance: u32, requests: Requests) -> Point {
    Point {
        device: Binding::Follows {
            instance,
            network: Some(requests.2.address().network()).filter(|n| *n > 0),
        },
        ..pinned(input, requests)
    }
}

/// What the device names itself, and how it fails the question which it is:
/// alone, in a request for more, or that row alone.
#[derive(Debug, Clone, Copy, Default)]
struct Names {
    itself: Option<u32>,
    alone: Option<Failure>,
    with_others: Option<Failure>,
    row: Option<Failure>,
}

/// The device at an address answers the question which it is as `names` says.
/// Points that follow it, one that follows another instance the table has at
/// that address, and pinned ones, in one request: each says what it says
/// after a start of its own, at once and after some polls.
async fn each_says_the_same(names: Names, requests: Requests) {
    let set = async |case: &Case| {
        *case.lab.quirks.named.lock().unwrap() = names.itself;
        case.lab.unnamed(|unnamed| {
            unnamed.alone = names.alone;
            unnamed.polls = names.with_others;
            unnamed.row = match names.row {
                Some(Failure::Error(class, code)) => Some((class, code)),
                _ => None,
            };
        });
    };
    let (follows, at) = (
        |input, instance| following(input, instance, requests),
        |input| pinned(input, requests),
    );
    let mut watched = vec![
        vec![at(1), at(2)],
        vec![follows(1, LAB), follows(2, LAB)],
        vec![at(1), follows(2, LAB), at(3), follows(3, LAB)],
    ];
    if requests.2.address().is_local() {
        watched.push(vec![follows(1, LAB), follows(2, LAB + 1), at(3)]);
        watched.push(vec![follows(1, LAB + 1), follows(2, LAB)]);
    }
    for points in watched {
        for (every, then) in [(SELDOM, Duration::ZERO), (EVERY, 8 * EVERY)] {
            let run = together_and_alone((requests, then), two(every), &set, &points);
            let [together, alone] = run.await;
            assert_eq!(together, alone, "{names:?}, {requests:?}, {points:?}");
        }
    }
}

/// The device is one of two instances the table has at its address, or
/// another than both: a point that follows one that isn't there has no value.
#[tokio::test(start_paused = true)]
async fn each_point_is_of_the_device_that_answered() {
    for requests in REQUESTS {
        for itself in [None, Some(LAB + 1), Some(LAB + 2)] {
            let names = Names {
                itself,
                ..Names::default()
            };
            each_says_the_same(names, requests).await;
        }
    }
}

/// Where the device fails the question: in each request, in one for more
/// than that, or that row alone and asked by itself.
#[derive(Debug, Clone, Copy)]
enum Fails {
    Each,
    WithOthers,
    Row,
}

impl Fails {
    /// `None` if `failure` can't be had there: only an error can be of one
    /// row.
    fn names(self, failure: Failure) -> Option<Names> {
        let failure = Some(failure);
        let none = Names::default();
        match (self, failure) {
            (Fails::Each, _) => Some(Names {
                alone: failure,
                with_others: failure,
                ..none
            }),
            (Fails::WithOthers, _) => Some(Names {
                with_others: failure,
                ..none
            }),
            (Fails::Row, Some(Failure::Error(..))) => Some(Names {
                alone: failure,
                row: failure,
                ..none
            }),
            (Fails::Row, _) => None,
        }
    }
}

const FAILS: [(Fails, Requests); 6] = [
    (Fails::Each, REQUESTS[1]),
    (Fails::WithOthers, REQUESTS[1]),
    (Fails::Row, REQUESTS[1]),
    (Fails::Each, REQUESTS[4]),
    (Fails::WithOthers, REQUESTS[4]),
    (Fails::Row, REQUESTS[4]),
];

/// The device fails the question, however it does and wherever it is asked.
async fn each_point_is_as_the_device_took_the_question((fails, requests): (Fails, Requests)) {
    let kinds = KINDS
        .iter()
        .filter_map(|(failure, _)| fails.names(*failure));
    let kinds: Vec<Names> = kinds.collect();
    assert!(!kinds.is_empty());
    for names in kinds {
        each_says_the_same(names, requests).await;
    }
}

by_case!(
    each_point_is_as_the_device_took_the_question in FAILS:
    each_request, with_others, its_row,
    each_request_routed, with_others_routed, its_row_routed,
);
