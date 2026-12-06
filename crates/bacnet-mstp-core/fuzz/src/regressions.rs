//! Inputs that once failed the target on a correct core, replayed by
//! `cargo test`, which `fuzz.sh check` runs: every file saved in
//! `regressions/mstp_core/`, as libFuzzer wrote it, and inputs written out
//! here as values.

use std::fs;
use std::path::Path;

use arbitrary::{Arbitrary, Unstructured};

use crate::input::{
    Address, Decision, FrameSpec, Input, Kind, Late, Path as Via, Policy, Setup, Step, Timing,
    TransmitEvent,
};
use crate::model::N_MIN_OCTETS;
use crate::run;

/// Each saved input runs clean.
#[test]
fn saved_inputs_run_clean() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("regressions/mstp_core");
    let mut replayed = 0;
    for entry in fs::read_dir(&directory).expect("the regressions directory") {
        let path = entry.expect("a directory entry").path();
        let bytes = fs::read(&path).expect("a saved input");
        let input = Input::arbitrary_take_rest(Unstructured::new(&bytes))
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        run(&input);
        replayed += 1;
    }
    assert!(replayed > 0, "no saved inputs in {}", directory.display());
}

/// A data request for station 0 from 10, its data.
fn request() -> FrameSpec {
    FrameSpec {
        kind: Kind::DataExpectingReply,
        to: Address::This,
        from: Address::Other(10),
        length: 3,
        pattern: 1,
    }
}

/// The same data request arrives twice before the adapter polls: the core
/// takes the first and discards the repeat while it is busy with it. The
/// request id it hands up is the first's, and abandoning it leaves nothing
/// owed, so a deadline serviced on a quiet line inside the reply window
/// (T_reply_delay 150 ms here, a partial frame's T_frame_abort) finds no
/// answer missing.
#[test]
fn an_abandoned_request_asked_twice_owes_nothing() {
    let input = Input {
        setup: Setup {
            station: 0,
            max_master: 1,
            max_info_frames: 0,
            baud: 0,
            extended: false,
            layout: 0,
            unicast_slots: 2,
            broadcast_slots: 1,
            short_rx: None,
            lazy: true,
            timing: Timing {
                reply_timeout: 0,
                usage_timeout: 0,
                frame_abort: 0,
                turnaround: 0,
                usage_delay: 0,
                reply_delay: 100,
                margin: 0,
            },
            policy: Policy {
                multiple_frame_ratio: 128,
                broadcast_unicast_ratio: 0,
                starvation_limit: 0,
                queue_max_age: 1_000,
            },
        },
        steps: vec![
            Step::Frame {
                frame: request(),
                path: Via::Validated { with_octets: false },
            },
            Step::Frame {
                frame: request(),
                path: Via::Validated { with_octets: false },
            },
            Step::Decide {
                pick: 0,
                decision: Decision::Abandoned,
                after: 0,
            },
            Step::Wait(140_000),
            Step::Cut {
                frame: FrameSpec {
                    kind: Kind::Token,
                    to: Address::Other(20),
                    from: Address::Other(10),
                    length: 0,
                    pattern: 0,
                },
                at: 0,
            },
            Step::Deadline {
                late: Late::OnTime,
                start_before_poll: false,
            },
        ],
    };
    run(&input);
}

/// Station 0 of 0 and 1 at 9600 baud, with the fixed queues.
fn small_station(lazy: bool) -> Setup {
    Setup {
        station: 0,
        max_master: 1,
        max_info_frames: 0,
        baud: 0,
        extended: false,
        layout: 1,
        unicast_slots: 2,
        broadcast_slots: 1,
        short_rx: None,
        lazy,
        timing: Timing {
            reply_timeout: 0,
            usage_timeout: 0,
            frame_abort: 0,
            turnaround: 0,
            usage_delay: 0,
            reply_delay: 0,
            margin: 0,
        },
        policy: Policy {
            multiple_frame_ratio: 128,
            broadcast_unicast_ratio: 0,
            starvation_limit: 0,
            queue_max_age: 1_000,
        },
    }
}

/// Every kind of call the target makes, stamped before the core's last
/// one, at three points: with a request waiting for its answer, with the
/// answer handed over, and once it is on the wire. The core takes each as
/// if stamped at its last time (#1684), and the checker holds it to that.
#[test]
fn calls_stamped_in_the_past_are_taken_at_the_latest_time() {
    for event in 0..10 {
        for lazy in [false, true] {
            let regress = Step::Regress { back: 700, event };
            let input = Input {
                setup: small_station(lazy),
                steps: vec![
                    Step::Frame {
                        frame: request(),
                        path: Via::Validated { with_octets: false },
                    },
                    Step::Wait(2_000),
                    Step::Regress { back: 700, event },
                    Step::Decide {
                        pick: 0,
                        decision: Decision::Data {
                            length: 3,
                            pattern: 9,
                        },
                        after: 10,
                    },
                    Step::Drain,
                    Step::Wait(500),
                    Step::Regress { back: 300, event },
                    Step::Start { after: 0 },
                    Step::Wait(100),
                    regress,
                    Step::Run { rounds: 12 },
                ],
            };
            run(&input);
        }
    }
}

/// A frame from station 1 for station 0, through a host assembler.
fn from_one(kind: Kind) -> Step {
    Step::Frame {
        frame: FrameSpec {
            kind,
            to: Address::This,
            from: Address::Other(1),
            length: 0,
            pattern: 0,
        },
        path: Via::Validated { with_octets: false },
    }
}

/// The deadline, serviced on time.
fn deadline() -> Step {
    Step::Deadline {
        late: Late::OnTime,
        start_before_poll: false,
    }
}

/// An invalid frame reported `after` µs from now.
fn invalid(after: u16) -> Step {
    Step::InvalidFrame { after }
}

/// #2869. Station 0 of 0 and 1 passes the token to 1, which never uses it:
/// the retry goes out, three invalid frames follow it, and then the poll
/// for a new successor, to 1 again, which the adapter never starts. The
/// core's transmit watchdog takes it back and the core goes to IDLE; after
/// T_no_token it generates a token with a poll to TS + 1, the same frame,
/// which these steps leave handed over. The line alone can't tell it from
/// the successor search.
fn generated_like_a_successor_search() -> Vec<Step> {
    vec![
        // The token, then a poll to 1 (NS unknown), which 1 answers.
        from_one(Kind::Token),
        Step::Run { rounds: 2 },
        from_one(Kind::ReplyToPollForMaster),
        // The Token to 1, and its retry after T_usage_timeout.
        Step::Run { rounds: 2 },
        Step::Run { rounds: 2 },
        invalid(1_000),
        invalid(1_000),
        invalid(1_000),
        // The poll for a new successor, then the watchdog, then IDLE's
        // T_no_token and the generated token's poll.
        deadline(),
        deadline(),
        deadline(),
    ]
}

/// #2869: two invalid frames come before the generated poll's start: more
/// than Nmin_octets events since the retry, but only two since NO_TOKEN
/// began, so no other station showed itself (SawFrame, Clause 9.5.6.7) and
/// the poll goes out.
#[test]
fn a_generated_poll_like_a_successor_search_counts_its_own_events() {
    let mut steps = generated_like_a_successor_search();
    steps.extend([
        invalid(0),
        invalid(0),
        Step::Start { after: 5_000 },
        Step::Run { rounds: 4 },
    ]);
    run(&Input {
        setup: small_station(false),
        steps,
    });
}

/// #2869, its review: an invalid frame defers the generated poll's start,
/// and the core hands the same poll over again 30 ms later. That much
/// silence makes it a successor search again as far as the line shows, but
/// not a token generation, so only the first hand-over shows that it may
/// be one. One more invalid frame, the fifth since the retry and the second
/// since NO_TOKEN began, and the poll goes out.
#[test]
fn a_generated_poll_handed_over_again_keeps_its_first_reading() {
    let mut steps = generated_like_a_successor_search();
    steps.extend([
        invalid(0),
        Step::Start { after: 0 },
        Step::Deadline {
            late: Late::Millis(30),
            start_before_poll: false,
        },
        invalid(0),
        Step::Start { after: 5_000 },
        Step::Run { rounds: 4 },
    ]);
    run(&Input {
        setup: small_station(false),
        steps,
    });
}

/// #2869, its review: why a poll handed over again counts from its first
/// hand-over only when it can't be a generation itself. Station 0 generates
/// a token at 500 ms; an invalid frame defers the poll's start, and the
/// deadline comes 600 ms late, past the poll's limit. The core drops it,
/// goes to IDLE and at once generates the same poll again, counting events
/// from NO_TOKEN afresh, so four invalid frames (five since the first
/// hand-over) still let it go out.
#[test]
fn a_poll_generated_again_after_its_drop_counts_from_its_new_hand_over() {
    let mut steps = vec![deadline(), invalid(0), Step::Start { after: 0 }];
    steps.push(Step::Deadline {
        late: Late::Millis(600),
        start_before_poll: false,
    });
    steps.extend((0..N_MIN_OCTETS).map(|_| invalid(0)));
    steps.extend([Step::Start { after: 5_000 }, Step::Run { rounds: 4 }]);
    run(&Input {
        setup: small_station(false),
        steps,
    });
}

/// #2869, its review: the same for a poll the line shows as a successor
/// search too. The generated poll of `generated_like_a_successor_search`
/// is deferred by the fourth invalid frame since the retry, dropped at its
/// limit and generated again; the line shows the new hand-over as a
/// successor search that may be a generation, and the first one's reading
/// is there too. Four invalid frames follow: the first of them is the fifth
/// since the retry, and they make five since the first hand-over but only
/// four since the new one, so the poll goes out.
#[test]
fn a_successor_search_generated_again_counts_from_its_new_hand_over() {
    let mut steps = generated_like_a_successor_search();
    steps.extend([
        invalid(0),
        Step::Start { after: 0 },
        Step::Deadline {
            late: Late::Millis(600),
            start_before_poll: false,
        },
    ]);
    steps.extend((0..N_MIN_OCTETS).map(|_| invalid(0)));
    steps.extend([Step::Start { after: 5_000 }, Step::Run { rounds: 4 }]);
    run(&Input {
        setup: small_station(false),
        steps,
    });
}

/// Transmit events for an id the adapter doesn't hold, with no frame of the
/// station's about, with its answer handed over, and with it on the wire:
/// each is refused as stale and changes nothing, its counters included.
#[test]
fn transmit_events_for_ids_nobody_holds_change_nothing() {
    let bogus = || {
        [
            TransmitEvent::Start,
            TransmitEvent::Complete,
            TransmitEvent::Abort,
        ]
        .map(|event| Step::Bogus { event, id: 5 })
    };
    let mut steps = Vec::new();
    steps.extend(bogus());
    steps.push(Step::Frame {
        frame: request(),
        path: Via::Validated { with_octets: false },
    });
    steps.push(Step::Decide {
        pick: 0,
        decision: Decision::Postponed,
        after: 10,
    });
    steps.push(Step::Drain);
    steps.extend(bogus());
    steps.push(Step::Start { after: 0 });
    steps.extend(bogus());
    steps.push(Step::Run { rounds: 4 });
    run(&Input {
        setup: small_station(false),
        steps,
    });
}
