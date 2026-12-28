//! Claims, bursts of announcements, lost requests and answers, waits, new
//! handles and writes in any order, on the handle tests' link (#3268): no
//! write goes to a device while a claim that came since its placement began
//! hasn't been asked. Judged by an observer on the link, which knows nothing
//! of the client but its settings ([`Observer`]). The seeds are fixed, so a
//! failure repeats.

use std::collections::BTreeMap;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_encoding::apdu::{Apdu, decode_apdu};
use bacnet_encoding::npdu::decode_npdu;
use bacnet_services::who_is::IAmRequest;
use bacnet_types::enums::{ConfirmedServiceChoice, UnconfirmedServiceChoice};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep};

use super::contest_tests::{Lab, SETTINGS, write};
use super::test_bus::{Logged, N, at, server};
use super::*;
use crate::client::RESOLVE_WAIT;

/// The seeds of the normal run. `CONTEST_SEEDS=0..5000` makes more by hand.
const SEEDS: Range<u64> = 0..60;

/// What a run does, one after the other.
const STEPS: usize = 40;

/// What the observer makes of a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Seen {
    /// The client asks who N is.
    WhoIs,
    /// This station claims N.
    Claim(u8),
    /// One of a hundred other devices announces itself.
    Other,
    /// The client asks this station which device it is, or that is sent
    /// again.
    Question(u8),
    /// This station's answer, which arrived: it is N.
    IsN(u8),
    /// The client writes to this station, for the first time: one sent again
    /// is the same write.
    Write(u8),
}

/// The link's frames, as they were sent.
struct Observer {
    seen: Vec<(Instant, Seen)>,
    /// How long the client waits for an answer before it asks again.
    timeout: Duration,
}

impl Observer {
    fn new(log: &[Logged], (timeout, _): (u64, u8)) -> Self {
        let mut writes = Vec::new();
        let seen = log.iter().filter_map(|frame| {
            // Only the client's own lost frames show what it did.
            if frame.lost && frame.from[3] != 1 {
                return None;
            }
            let apdu = decode_npdu(frame.npdu.clone()).ok()?.payload;
            let from = frame.from[3];
            let to = frame.to.as_ref().map(|to| to[3]);
            let what = match decode_apdu(apdu).ok()? {
                Apdu::UnconfirmedRequest(request) => match request.service_choice {
                    UnconfirmedServiceChoice::WHO_IS => Seen::WhoIs,
                    UnconfirmedServiceChoice::I_AM => {
                        let i_am = IAmRequest::decode(&request.service_request).unwrap();
                        match i_am.object_identifier.instance_number() == N {
                            true => Seen::Claim(from),
                            false => Seen::Other,
                        }
                    }
                    _ => return None,
                },
                Apdu::ConfirmedRequest(request) => match request.service_choice {
                    ConfirmedServiceChoice::READ_PROPERTY => Seen::Question(to?),
                    ConfirmedServiceChoice::WRITE_PROPERTY => {
                        let write = (to?, request.invoke_id);
                        let again = writes.contains(&write);
                        writes.push(write);
                        if again {
                            return None;
                        }
                        Seen::Write(to?)
                    }
                    _ => return None,
                },
                // The run's only reads ask who a station is, and stations 2
                // and 3 are N.
                Apdu::ComplexAck(_) if [2, 3].contains(&from) => Seen::IsN(from),
                _ => return None,
            };
            Some((frame.at, what))
        });
        Self {
            seen: seen.collect(),
            timeout: Duration::from_secs(timeout),
        }
    }

    /// Where `what` was seen, among the frames `within`.
    fn places(&self, what: Seen, within: Range<usize>) -> impl DoubleEndedIterator<Item = usize> {
        within.filter(move |place| self.seen[*place].1 == what)
    }

    /// The time of the frame at `place`.
    fn time(&self, place: usize) -> Instant {
        self.seen[place].0
    }

    /// The claims of any station `within`, by their place and station.
    fn claims(&self, within: Range<usize>) -> impl Iterator<Item = (usize, u8)> {
        within.filter_map(|place| match self.seen[place].1 {
            Seen::Claim(station) => Some((place, station)),
            _ => None,
        })
    }

    /// The resolutions, each from its Who-Is until the next one's.
    fn resolutions(&self) -> Vec<Range<usize>> {
        let end = self.seen.len();
        let from: Vec<usize> = self.places(Seen::WhoIs, 0..end).collect();
        let until = from.iter().copied().skip(1).chain([end]);
        from.iter()
            .copied()
            .zip(until)
            .map(|(from, until)| from..until)
            .collect()
    }

    /// Each write that went out against the rule: another station claimed N
    /// in the window of a placement before it, and hadn't been asked since
    /// that began, or said last that it is N. The window lasts the resolve
    /// wait after the last question to the station written to, at least. A
    /// claim in the instant of the write may have come after it.
    fn wrong_writes(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        let resolutions = self.resolutions();
        for (write, (sent, seen)) in self.seen.iter().enumerate() {
            let Seen::Write(to) = *seen else { continue };
            for one in resolutions.iter().filter(|one| one.start < write) {
                let asked = self.places(Seen::Question(to), one.clone()).next_back();
                let window = self.time(asked.unwrap_or(one.start)) + RESOLVE_WAIT;
                for (claim, other) in self.claims(one.start..write) {
                    let claimed = self.time(claim);
                    if other == to || claimed >= window.min(*sent) {
                        continue;
                    }
                    let question = self.places(Seen::Question(other), one.start..write);
                    let is_n = |asked| self.places(Seen::IsN(other), asked..write).next();
                    let what = match question.last() {
                        None => "was never asked",
                        Some(asked) if is_n(asked).is_some() => "said that it is N",
                        Some(_) => continue,
                    };
                    wrong.push(format!(
                        "write to {to} at {:?}: {other} claimed N at {:?} and {what}",
                        self.after(*sent),
                        self.after(claimed),
                    ));
                }
            }
        }
        wrong
    }

    /// Each Who-Is without a cause since the one before it: that found one
    /// device alone, whose place nothing contests. A burst in its window
    /// does, as a claim may have gone under in it, and a claim nobody asked
    /// does, in the window or, with a burst at any time that may have hidden
    /// an earlier one of that station, after it.
    fn needless_questions(&self) -> Vec<String> {
        let mut needless = Vec::new();
        let mut resolutions = self.resolutions();
        resolutions.pop();
        for one in resolutions {
            let seen = |what| self.places(what, one.clone()).next().is_some();
            let is_question = |place: &usize| matches!(self.seen[*place].1, Seen::Question(_));
            let last = one.clone().rfind(is_question).unwrap_or(one.start);
            let window = self.time(last) + self.timeout + RESOLVE_WAIT;
            let in_window = |place: usize| self.time(place) <= window;
            let burst = self.places(Seen::Other, one.clone()).next();
            let unasked = self.claims(one.clone()).any(|(claim, by)| {
                !seen(Seen::Question(by)) && (in_window(claim) || burst.is_some())
            });
            let contested = unasked || burst.is_some_and(in_window);
            // One that said at any time that it is N may be remembered.
            let named = [2, 3].map(|n| self.places(Seen::IsN(n), 0..one.end).next().is_some());
            let alone = match named {
                [true, false] => Some(2),
                [false, true] => Some(3),
                _ => None,
            };
            let placed = alone.is_some_and(|n| seen(Seen::IsN(n)) || !seen(Seen::Question(n)));
            if placed && !contested {
                needless.push(format!("Who-Is at {:?}", self.after(self.time(one.end))));
            }
        }
        needless
    }

    fn after(&self, at: Instant) -> Duration {
        at - self.seen[0].0
    }

    fn writes(&self) -> usize {
        let writes = self.seen.iter();
        writes
            .filter(|(_, seen)| matches!(seen, Seen::Write(_)))
            .count()
    }
}

/// Numbers from a seed, each below what is asked for.
struct Dice(u64);

impl Dice {
    fn below(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }

    fn station(&mut self, first: u8, count: u64) -> u8 {
        first + u8::try_from(self.below(count)).unwrap()
    }

    /// None, a moment, less than a window, or one or more of them.
    fn wait(&mut self) -> Duration {
        let up_to = [1, 50, 700, 3_500, 3_500, 30_000][self.below(6) as usize];
        Duration::from_millis(self.below(up_to))
    }
}

/// How each write ended: whether it went out.
type Ended = BTreeMap<bool, usize>;

/// One run: what went out, against what it says went out.
async fn run(seed: u64) -> Ended {
    let mut dice = Dice((seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let settings = SETTINGS[dice.below(2) as usize];
    let mut lab = Lab::new(settings).await;
    // Station 4 claims N at times and is another device; nobody is at 5.
    lab.servers
        .push(server(lab.bus.port(4), N + 1, "other").await);
    lab.bus.keep_log();
    let first = lab.placed().await;
    let handles = Arc::new(Mutex::new(vec![first]));
    let mut writes = JoinSet::new();
    let mut others = JoinSet::new();
    for _ in 0..STEPS {
        let (bus, client) = (&lab.bus, lab.client.clone());
        match dice.below(12) {
            0..=2 => bus.i_am(dice.station(2, 4), N),
            3 => lab.burst(),
            4 => bus.silence(dice.station(2, 3)),
            5 => bus.unsilence(dice.station(2, 3)),
            // To the client itself: an answer.
            6 => bus.lose(dice.station(1, 4), 1),
            7 => {
                let handles = Arc::clone(&handles);
                others.spawn(async move {
                    if let Ok(device) = client.device(N).await {
                        handles.lock().unwrap().push(device);
                    }
                });
            }
            // Another request has a station's turn for a while.
            8 => {
                let (station, wait) = (dice.station(2, 2), dice.wait());
                others.spawn(async move {
                    let _busy = client.limits().turn(&at(station)).await.unwrap();
                    sleep(wait).await;
                });
            }
            _ => {
                let device = {
                    let handles = handles.lock().unwrap();
                    handles[dice.below(handles.len() as u64) as usize].clone()
                };
                writes.spawn(async move { write(&device).await });
            }
        }
        sleep(dice.wait()).await;
    }
    let mut ended = Ended::new();
    while let Some(write) = writes.join_next().await {
        let unsent = matches!(
            write.unwrap(),
            Err(OpsError::Ambiguous { .. }
                | OpsError::NotConfirmed { .. }
                | OpsError::UnknownDevice { .. })
        );
        *ended.entry(!unsent).or_default() += 1;
    }
    while let Some(other) = others.join_next().await {
        other.unwrap();
    }
    let observer = Observer::new(&lab.bus.log(), settings);
    if std::env::var_os("CONTEST_LOG").is_some() {
        for (at, seen) in &observer.seen {
            println!("{:?} {seen:?}", observer.after(*at));
        }
    }
    assert_eq!(observer.wrong_writes(), [""; 0], "seed {seed}");
    assert_eq!(observer.needless_questions(), [""; 0], "seed {seed}");
    let went = ended.get(&true).copied().unwrap_or(0);
    assert_eq!(observer.writes(), went, "seed {seed}: what the writes say");
    lab.stop().await;
    ended
}

/// Over all runs, writes go out and writes are held back, or this would show
/// nothing.
#[test]
fn no_write_passes_a_claim_nobody_asked() {
    let seeds = std::env::var("CONTEST_SEEDS").map_or(SEEDS, |range| {
        let range = range.split_once("..").expect("a range, as 0..200");
        let seed = |text: &str| text.parse().expect("a seed");
        seed(range.0)..seed(range.1)
    });
    let mut all = Ended::new();
    let mut failed = Vec::new();
    for seed in seeds {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        match catch_unwind(AssertUnwindSafe(|| runtime.block_on(run(seed)))) {
            Ok(ended) => {
                for (sent, count) in ended {
                    *all.entry(sent).or_default() += count;
                }
            }
            Err(_) => failed.push(seed),
        }
    }
    assert!(failed.is_empty(), "the seeds {failed:?}");
    println!("writes by whether they went out: {all:?}");
    assert!(all.len() == 2, "{all:?}");
}
