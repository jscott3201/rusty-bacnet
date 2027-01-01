//! The acknowledgement of a segmented answer's first segment (#3256). A
//! server sends that segment alone and waits for the window, whatever window
//! it proposed, so the client acknowledges it at once; after it the end of
//! each window, and the final segment.
//!
//! The peer is a server's segmented sender as Clauses 5.4.5.3 and 5.4.5.4
//! have it, apart from the fault or the habit a test gives it. Each test
//! checks what went over the wire: the segments in the order sent, each
//! acknowledgement, and how often the server's segment timer ran out. Paused
//! time throughout.

use std::sync::Arc;

use bacnet_encoding::apdu::{self, Apdu, ComplexAck, SegmentAck, encode_apdu};
use bacnet_encoding::npdu::decode_npdu;
use bacnet_types::enums::{AbortReason, ConfirmedServiceChoice};
use bacnet_types::error::{Error, RemoteError};
use bytes::{Bytes, BytesMut};
use tokio::time::{Duration, Instant, sleep, timeout};

use crate::client::routed_path_answered_tests::{DADR, Path, ROUTER};
use crate::client::routed_path_limit_tests::{DNET, inject_apdu, inject_octets};
use crate::client::{ClientConfig, Station};

const SERVICE: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;

/// The server's segment timer.
const TSEG: Duration = Duration::from_secs(2);

/// A slow server's pause: longer than the client's segment timeout, 6 s, and
/// shorter than the four of them it waits for the next segment.
const PAUSE: Duration = Duration::from_secs(10);

/// The request the segments answer.
#[derive(Clone, Copy, Debug)]
enum Asked {
    /// In one APDU, to a device on the client's link.
    InOne,
    /// In segments, to the same device.
    InSegments,
    /// The same, but the answer begins with the last of them still to be
    /// acknowledged, and nothing else acknowledges it.
    InSegmentsAnsweredEarly,
    /// In one APDU, to a device behind a router.
    BehindRouter,
}

const EVERY_ASKED: [Asked; 3] = [Asked::InOne, Asked::InSegments, Asked::BehindRouter];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    /// The client's first acknowledgement never arrives.
    FirstAckLost,
    /// It arrives once the server has sent its first segment again.
    FirstAckLate,
    /// The repeat of the first segment falls behind the second segment.
    RepeatOvertaken,
    /// The server sends its whole first window without waiting.
    Unasked,
    /// This segment never arrives the first time it is sent.
    Lost(usize),
    /// The server takes [`PAUSE`] before each window after its first
    /// segment.
    Slow,
}

/// How a server goes on when a negative acknowledgement tells it of a gap.
#[derive(Clone, Copy, Debug, PartialEq)]
enum AfterGap {
    /// A new window begins at the gap (Clause 5.4.5.4).
    NewWindow,
    /// It sends the rest of its old window, and waits at that window's end.
    RestOfWindow,
    /// It takes no notice, and sends the window again when its timer runs
    /// out.
    WindowByTimer,
}

/// A device whose answer is `count` segments.
#[derive(Clone, Copy, Debug)]
struct Server {
    count: usize,
    /// The window its first segment proposes, and what the others do.
    window: u8,
    later: u8,
    fault: Fault,
    after_gap: AfterGap,
}

fn server(count: usize, window: u8, fault: Fault) -> Server {
    Server {
        count,
        window,
        later: window,
        fault,
        after_gap: AfterGap::NewWindow,
    }
}

/// What went over the wire for one answer.
#[derive(Debug, PartialEq)]
struct Transfer {
    /// The segments, counted from 0, in the order sent.
    sent: Vec<usize>,
    /// The client's: negative or not, sequence number, window.
    acks: Vec<(bool, u8, u8)>,
    /// How often the server's timer ran out, and how long it all took.
    timeouts: u32,
    took: Duration,
    /// The client's Aborts of segments that came once it had the answer.
    late_aborts: usize,
}

/// The octets segment `n` carries.
fn part(n: usize) -> [u8; 2] {
    (n as u16).to_be_bytes()
}

impl Server {
    /// Segment `n` of the answer. The window goes in by hand: the encoder
    /// refuses the ones no server may propose.
    async fn send(&self, path: &Path, asked: Asked, invoke_id: u8, n: usize) {
        let segment = Apdu::ComplexAck(ComplexAck {
            segmented: true,
            more_follows: n + 1 < self.count,
            invoke_id,
            sequence_number: Some(n as u8),
            proposed_window_size: Some(1),
            service_choice: SERVICE,
            service_ack: Bytes::copy_from_slice(&part(n)),
        });
        let mut octets = BytesMut::new();
        encode_apdu(&mut octets, &segment).unwrap();
        octets[3] = if n == 0 { self.window } else { self.later };
        let source = matches!(asked, Asked::BehindRouter).then_some((DNET, &DADR[..]));
        inject_octets(&path.inbound, &ROUTER, source, octets.freeze()).await;
    }

    /// The answer's transfer, and what the request returned.
    async fn answers(self, asked: Asked) -> (Transfer, Result<Bytes, Error>) {
        let early = matches!(asked, Asked::InSegmentsAnsweredEarly);
        let in_segments = early || matches!(asked, Asked::InSegments);
        let config = ClientConfig {
            max_apdu_length: if in_segments { 50 } else { 1476 },
            ..ClientConfig::default()
        };
        let mut path = Path::new(config, None).await;
        let client = Arc::clone(&path.client);
        let task = tokio::spawn(async move {
            let data = vec![0x0C; if in_segments { 100 } else { 8 }];
            if matches!(asked, Asked::BehindRouter) {
                let to = Station::routed(&ROUTER, DNET, &DADR);
                client.confirmed_request(&to, SERVICE, &data).await
            } else {
                client.confirmed_request(&ROUTER, SERVICE, &data).await
            }
        });
        let mut request = path.next_frame().await;
        assert_eq!(request.segmented, in_segments);
        while request.segmented && !(early && !request.more_follows) {
            let ack = Apdu::SegmentAck(SegmentAck {
                negative_ack: false,
                sent_by_server: true,
                invoke_id: request.invoke_id,
                sequence_number: request.sequence_number.unwrap(),
                actual_window_size: 1,
            });
            inject_apdu(&path.inbound, &ROUTER, None, ack).await;
            if !request.more_follows {
                break;
            }
            request = path.next_frame().await;
        }

        let invoke_id = request.invoke_id;
        let begun = Instant::now();
        let mut done = Transfer {
            sent: Vec::new(),
            acks: Vec::new(),
            timeouts: 0,
            took: Duration::ZERO,
            late_aborts: 0,
        };
        // The first segment not acknowledged, and the window from it.
        let mut initial = 0;
        let mut window = match self.fault {
            Fault::Unasked => usize::from(self.window),
            _ => 1,
        };
        let mut fill = true;
        while initial < self.count {
            if std::mem::take(&mut fill) {
                if self.fault == Fault::Slow && initial > 0 {
                    sleep(PAUSE).await;
                }
                for n in initial..self.count.min(initial + window) {
                    if self.fault != Fault::Lost(n) || done.sent.contains(&n) {
                        self.send(&path, asked, invoke_id, n).await;
                    }
                    done.sent.push(n);
                    if self.fault == Fault::RepeatOvertaken && n == 1 {
                        self.send(&path, asked, invoke_id, 0).await;
                        done.sent.push(0);
                    }
                }
            }
            let Ok(frame) = timeout(TSEG, path.outbound.recv()).await else {
                done.timeouts += 1;
                assert!(done.timeouts < 4, "the server gives up: {done:?}");
                fill = true;
                continue;
            };
            let frame = frame.unwrap();
            assert_eq!(frame.destination.as_slice(), ROUTER);
            let npdu = decode_npdu(frame.npdu).unwrap();
            let to = npdu.destination.map(|to| (to.network, to.mac_address));
            match asked {
                Asked::BehindRouter => {
                    let (network, mac) = to.expect("for the device behind the router");
                    assert_eq!((network, mac.as_slice()), (DNET, &DADR[..]));
                }
                _ => assert_eq!(to, None),
            }
            let ack = match apdu::decode_apdu(npdu.payload).unwrap() {
                Apdu::SegmentAck(ack) => ack,
                Apdu::Abort(abort) => {
                    assert_eq!((abort.sent_by_server, abort.invoke_id), (false, invoke_id));
                    break;
                }
                other => panic!("expected a SegmentACK, got {other:?}"),
            };
            assert_eq!((ack.sent_by_server, ack.invoke_id), (false, invoke_id));
            done.acks.push((
                ack.negative_ack,
                ack.sequence_number,
                ack.actual_window_size,
            ));
            if done.acks.len() == 1 {
                match self.fault {
                    Fault::FirstAckLost => continue,
                    Fault::FirstAckLate => {
                        self.send(&path, asked, invoke_id, 0).await;
                        done.sent.push(0);
                    }
                    _ => {}
                }
            }
            if ack.negative_ack && self.after_gap == AfterGap::WindowByTimer {
                continue;
            }
            // One for a segment outside the window changes nothing. Any
            // other, negative or not, starts the next window after it, or
            // the rest of this one.
            let acknowledged = usize::from(ack.sequence_number.wrapping_sub(initial as u8));
            if acknowledged < window {
                initial += acknowledged + 1;
                let rest = window - (acknowledged + 1);
                window = match self.after_gap {
                    AfterGap::RestOfWindow if ack.negative_ack && rest > 0 => rest,
                    _ => usize::from(ack.actual_window_size),
                };
                fill = true;
            }
        }
        done.took = begun.elapsed();
        let result = task.await.unwrap();
        // What else the client says, however long the server listens.
        sleep(Duration::from_secs(60)).await;
        while let Ok(frame) = path.outbound.try_recv() {
            let npdu = decode_npdu(frame.npdu).unwrap();
            let more = apdu::decode_apdu(npdu.payload).unwrap();
            let Apdu::Abort(abort) = more else {
                panic!("{self:?}: one more, {more:?}")
            };
            assert_eq!(abort.abort_reason, AbortReason::INVALID_APDU_IN_THIS_STATE);
            done.late_aborts += 1;
        }
        path.stop().await;
        (done, result)
    }

    /// [`answers`](Self::answers), with the answer whole.
    async fn answers_whole(self, asked: Asked) -> Transfer {
        let (done, result) = self.answers(asked).await;
        let whole: Vec<u8> = (0..self.count).flat_map(part).collect();
        assert_eq!(result.unwrap(), whole, "{asked:?} {self:?}");
        done
    }

    /// The transfer with no repeat and no wait: each segment once, and an
    /// acknowledgement of the first, of each `window`-th after it, and of
    /// the final one.
    fn clean(&self, window: u8) -> Transfer {
        let step = usize::from(window);
        Transfer {
            sent: (0..self.count).collect(),
            acks: (0..self.count)
                .filter(|n| n % step == 0 || n + 1 == self.count)
                .map(|n| (false, n as u8, window))
                .collect(),
            timeouts: 0,
            took: Duration::ZERO,
            late_aborts: 0,
        }
    }
}

/// The issue's case: a server that waits for its first segment's
/// acknowledgement gets it, so its timer never runs and no segment goes
/// twice. A window of one goes as it always did.
#[tokio::test(start_paused = true)]
async fn a_server_that_sends_its_first_segment_alone_never_waits() {
    for asked in EVERY_ASKED {
        for window in [1, 2, 4, 16] {
            for count in [2, 4, 40] {
                let server = server(count, window, Fault::None);
                let done = server.answers_whole(asked).await;
                assert_eq!(done, server.clean(window), "{asked:?} {server:?}");
                if (window, count) == (4, 40) {
                    assert_eq!(done.acks.len(), 11);
                }
            }
        }
    }
}

/// A server that has taken the last segment of a request may answer at once
/// and leave that segment unacknowledged (Clause 5.4.4.2). The answer then
/// goes as after any other request, and however long it takes, the client
/// doesn't send that segment again.
#[tokio::test(start_paused = true)]
async fn an_answer_may_begin_before_the_last_request_segment_is_acknowledged() {
    for window in [1, 2, 4, 16] {
        for count in [1, 2, 4, 40] {
            for fault in [Fault::None, Fault::Slow] {
                let server = server(count, window, fault);
                let mut expected = server.clean(window);
                if fault == Fault::Slow {
                    expected.took = PAUSE * (expected.acks.len() as u32 - 1);
                }
                let done = server.answers_whole(Asked::InSegmentsAnsweredEarly).await;
                assert_eq!(done, expected, "{server:?}");
            }
        }
    }
}

/// A segment lost in the first full window: the answer comes whole, and one
/// segment less than the window goes twice besides the lost one. The server
/// waits for its timer only when it lost the window's first segment, whose
/// negative acknowledgement repeats one it has had, or the last, after
/// which nothing comes to show the gap.
///
/// Of the repeats, as many as came before the gap go because the client
/// acknowledges that many segments early after it. It does so on purpose:
/// the test below has the servers that need it (#3257).
#[tokio::test(start_paused = true)]
async fn a_segment_lost_in_the_first_window_costs_a_window_of_repeats() {
    for window in [2, 4, 16] {
        let full = usize::from(window);
        for lost in 1..=full {
            let server = server(40, window, Fault::Lost(lost));
            let mut expected = server.clean(window);
            // One for each segment that came after the gap.
            let gap = (true, lost as u8 - 1, window);
            expected
                .acks
                .splice(1..1, std::iter::repeat_n(gap, full - lost));
            // From where the server begins again.
            let again = if lost == 1 || lost == full {
                expected.timeouts = 1;
                expected.took = TSEG;
                1
            } else {
                lost
            };
            expected
                .sent
                .splice(full + 1..full + 1, again..again + full);
            assert_eq!(expected.sent.len(), 40 + full);

            let done = server.answers_whole(Asked::InOne).await;
            assert_eq!(done, expected, "{server:?}");
        }
    }
}

/// Any segment after the first is lost, and the answer comes whole, however
/// the server goes on after the gap. It waits for its timer once at most:
/// when it heeds no negative acknowledgement, and when it lost the first
/// segment of a window or the last, as above.
///
/// The client's early acknowledgement (#3257) is what the servers that keep
/// to their old window wait for. If the client counted a whole window from
/// the gap, one that sends the rest of the old one would wait for its timer
/// more often or give up, and one that repeats the old one would give up.
#[tokio::test(start_paused = true)]
async fn an_answer_with_a_lost_segment_comes_whole_however_the_server_goes_on() {
    for after_gap in [
        AfterGap::NewWindow,
        AfterGap::RestOfWindow,
        AfterGap::WindowByTimer,
    ] {
        for window in [2, 4, 16] {
            for lost in 1..40 {
                let server = Server {
                    after_gap,
                    ..server(40, window, Fault::Lost(lost))
                };
                let full = usize::from(window);
                let first = lost - (lost - 1) % full;
                let last = 39.min(first + full - 1);
                let by_timer =
                    after_gap == AfterGap::WindowByTimer || lost == first || lost == last;

                let done = server.answers_whole(Asked::InOne).await;
                let expected = (u32::from(by_timer), TSEG * u32::from(by_timer));
                assert_eq!((done.timeouts, done.took), expected, "{server:?} {done:?}");
                if after_gap != AfterGap::NewWindow {
                    // Nothing goes twice that the old window didn't have.
                    let again = if by_timer { first } else { lost };
                    let mut sent = server.clean(window).sent;
                    sent.splice(last + 1..last + 1, again..=last);
                    assert_eq!(done.sent, sent, "{server:?}");
                }
            }
        }
    }
}

/// Its one segment is the first and the final one: one acknowledgement.
#[tokio::test(start_paused = true)]
async fn an_answer_of_one_segment_gets_one_acknowledgement() {
    for window in [1, 4] {
        let server = server(1, window, Fault::None);
        let done = server.answers_whole(Asked::InOne).await;
        assert_eq!(done.acks, [(false, 0, window)]);
        assert_eq!(done, server.clean(window));
    }
}

/// The client holds 256 segments, a sequence number each, and refuses one
/// more, whose number is the first segment's again.
#[tokio::test(start_paused = true)]
async fn the_longest_answer_comes_whole_and_a_longer_one_ends() {
    for window in [2, 4, 16, 127] {
        let longest = server(256, window, Fault::None);
        let done = longest.answers_whole(Asked::InOne).await;
        assert_eq!(done, longest.clean(window), "{longest:?}");

        let longer = server(257, window, Fault::None);
        let (done, result) = longer.answers(Asked::InOne).await;
        assert!(
            matches!(
                result,
                Err(Error::Remote(RemoteError::Abort {
                    reason: AbortReason::BUFFER_OVERFLOW
                }))
            ),
            "{result:?}"
        );
        assert_eq!((done.timeouts, done.took), (0, Duration::ZERO));
        // An acknowledgement of all but the last, which drew the Abort.
        let mut acks = longer.clean(window).acks;
        acks.pop();
        assert_eq!(done.acks, acks, "{longer:?}");
    }
}

/// The server repeats its first segment once, and the client's negative
/// acknowledgement of that repeat states the window again.
#[tokio::test(start_paused = true)]
async fn a_lost_first_acknowledgement_costs_one_repeat() {
    for (proposed, window) in [(0, 1), (1, 1), (2, 2), (4, 4), (16, 16), (200, 127)] {
        let server = server(40, proposed, Fault::FirstAckLost);
        let mut expected = server.clean(window);
        expected.sent.insert(0, 0);
        expected.acks.insert(1, (true, 0, window));
        expected.timeouts = 1;
        expected.took = TSEG;
        let done = server.answers_whole(Asked::InOne).await;
        assert_eq!(done, expected, "{server:?}");
    }
}

/// A server that has gone on is not thrown back by its own late repeat of
/// the first segment: the repeat draws an acknowledgement outside the
/// server's window, or none.
#[tokio::test(start_paused = true)]
async fn a_late_repeat_of_the_first_segment_throws_no_server_back() {
    for window in [1, 2, 4, 16] {
        let late = server(40, window, Fault::FirstAckLate);
        let mut expected = late.clean(window);
        expected.sent.insert(1, 0);
        expected.acks.insert(1, (true, 0, window));
        let done = late.answers_whole(Asked::InOne).await;
        assert_eq!(done, expected, "{late:?}");

        let overtaken = server(40, window, Fault::RepeatOvertaken);
        let mut expected = overtaken.clean(window);
        expected.sent.insert(2, 0);
        if window == 1 {
            // The second segment ended a window, so the repeat is no
            // duplicate within one.
            expected.acks.insert(2, (true, 1, 1));
        }
        let done = overtaken.answers_whole(Asked::InOne).await;
        assert_eq!(done, expected, "{overtaken:?}");
    }
}

/// A server that sends its whole first window without waiting, and takes any
/// acknowledgement in it, sends the rest of that window again and waits for
/// nothing. When that is the rest of the answer, the client has it by then,
/// and says so with an Abort of each repeat.
#[tokio::test(start_paused = true)]
async fn a_server_that_sends_its_first_window_unasked_never_waits() {
    for asked in EVERY_ASKED {
        for window in [2, 4, 16] {
            for count in [2, 4, 40] {
                let server = server(count, window, Fault::Unasked);
                let first_window = count.min(usize::from(window));
                let mut expected = server.clean(window);
                expected.sent.splice(1..1, 1..first_window);
                if first_window == count {
                    expected.late_aborts = count - 1;
                }
                let done = server.answers_whole(asked).await;
                assert_eq!(done, expected, "{asked:?} {server:?}");
            }
        }
    }
}

/// The window in the acknowledgement is one an acknowledgement may state,
/// whatever the first segment proposes, and holds for the whole answer: a
/// later segment's proposal isn't read.
#[tokio::test(start_paused = true)]
async fn the_window_is_held_between_1_and_127() {
    for (proposed, window) in [
        (0, 1),
        (1, 1),
        (127, 127),
        (128, 127),
        (200, 127),
        (255, 127),
    ] {
        let server = server(200, proposed, Fault::None);
        let done = server.answers_whole(Asked::InOne).await;
        assert_eq!(done, server.clean(window), "{server:?}");
    }
    for later in [0, 2, 200] {
        let server = Server {
            later,
            ..server(40, 4, Fault::None)
        };
        let done = server.answers_whole(Asked::InOne).await;
        assert_eq!(done, server.clean(4), "{server:?}");
    }
}
