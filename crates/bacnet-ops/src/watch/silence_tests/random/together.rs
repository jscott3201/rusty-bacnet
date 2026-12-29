//! The first reads of points that are only polled, several in a request, at
//! random (#3254): up to three devices, one of them behind a router, with
//! objects that never answer or don't exist, requests they drop or refuse for
//! their size, or lose, and watches added and dropped meanwhile. The judge
//! knows nothing of the hub: it reads what went on the link, and what the
//! leases say.
//!
//! | It holds each hub to this |
//! |---|
//! | A point that answers ends live, and is never called silent. One called so was asked twice alone, and left both unanswered. |
//! | Points that wait together go together, unless a request for several was lost and is still searched, or two were for no silent point. |
//! | The points of a lost request aren't asked for together again: each goes alone next. |
//! | What waits as a request is lost goes before its points do, and what waits as those were each asked once goes before the second ask of any. |
//! | After two requests lost in a row, none but their points is asked for until each was, once. |
//! | From the first lost one on, a request goes as often as the device needs: once. |
//! | A poll waits for one ask at most, and no ask that may be lost goes when it can't be over before the next poll is due. |
//! | No ask goes for a point dropped before. |

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use bacnet_types::enums::{AbortReason, RejectReason};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::request_settings::RequestSettings;

use super::super::super::Why;
use super::super::super::hub::Reads;
use super::super::super::test_lab::{Noted, RP, RPM};
use super::super::super::test_site::{NEAR, Site};
use super::super::size::{NAME, ROW};
use super::*;
use crate::limits::RequestLimits;

/// The seeds of the runs in CI.
const SEEDS: Range<u64> = 0..120;

/// No device's requests go out later than this for the hub's own work.
const SLACK: Duration = TICK;

/// How a device treats requests for more than it takes.
#[derive(Debug, Clone, Copy)]
enum Large {
    Taken,
    /// It drops one with more octets of service data than so many,
    Dropped(usize),
    /// or says that the answer is too large to send,
    Aborted(usize),
    /// or fails it as a whole, as if for one of its objects.
    Failed(usize),
    /// It refuses the service.
    Refused(RejectReason),
}

/// What it makes of the question which instance it is.
#[derive(Debug, Clone, Copy)]
enum Question {
    Answered,
    /// It fails the request that asks it.
    Failed(Failure),
    /// It drops that request.
    Ignored,
}

/// A device of a run, and the points watched there.
#[derive(Debug)]
struct Drawn {
    n: u8,
    /// When each point is watched after the run began, and dropped, if it is.
    points: BTreeMap<u32, (Duration, Option<Duration>)>,
    silent: BTreeSet<u32>,
    missing: BTreeSet<u32>,
    /// Those whose first ask alone it loses.
    shy: BTreeSet<u32>,
    /// How many percent of the requests for several points never read so far
    /// it loses, each always.
    loses: usize,
    large: Large,
    question: Question,
    late: Duration,
}

impl Drawn {
    fn draw(rng: &mut Rng, n: u8, one: Duration) -> Self {
        let most = [6, 24, 60][rng.below(3)];
        let count = 2 + rng.below(most);
        let count = u32::try_from(count).unwrap();
        let mut some = |most: usize, percent: usize| -> BTreeSet<u32> {
            if !rng.chance(percent) {
                return BTreeSet::new();
            }
            let front = rng.chance(40);
            let of = 1 + rng.below(most.min(count as usize));
            (0..of)
                .map(|n| if front { n } else { rng.below(count as usize) })
                .map(|n| 1 + u32::try_from(n).unwrap())
                .collect()
        };
        let silent = some(8, 65);
        let missing = &some(4, 25) - &silent;
        let shy = &some(6, 40) - &silent;
        // Most are watched at once, and the others one by one, or in bursts,
        // each at a look at the leases.
        let look = |at: Duration| TICK * u32::try_from(at.as_millis().div_ceil(250)).unwrap();
        let mut at = Duration::ZERO;
        let mut points = BTreeMap::new();
        let first = 1 + rng.below(count as usize);
        for input in 1..=count {
            if input as usize > first && rng.chance(60) {
                at += one * u32::try_from(rng.below(100)).unwrap() / 20;
            }
            let dropped = rng.chance(8).then(|| {
                let after = one * u32::try_from(rng.below(400)).unwrap() / 20;
                look(at + after) + TICK
            });
            points.insert(input, (look(at), dropped));
        }
        let large = match rng.below(20) {
            0..=2 => Large::Dropped(NAME + ROW * (1 + rng.below(9))),
            3 | 4 => Large::Aborted(NAME + ROW * (1 + rng.below(9))),
            5 => Large::Failed(NAME + ROW),
            6 => Large::Refused(RejectReason::UNRECOGNIZED_SERVICE),
            7 => Large::Refused(RejectReason::OTHER),
            _ => Large::Taken,
        };
        let question = match rng.below(10) {
            0 => Question::Ignored,
            1 => Question::Failed(Failure::UNKNOWN_OBJECT),
            2 => Question::Failed(Failure::BUSY),
            _ => Question::Answered,
        };
        Self {
            n,
            points,
            silent,
            missing,
            shy,
            loses: [0, 0, 30, 60][rng.below(4)],
            question,
            late: match rng.chance(25) && !matches!(large, Large::Refused(_)) {
                true => one / 3,
                false => Duration::ZERO,
            },
            large,
        }
    }

    /// Whether `input` is watched `at` then: added before, and not dropped.
    fn there(&self, input: u32, at: Duration) -> bool {
        let (added, dropped) = self.points[&input];
        added < at && dropped.is_none_or(|dropped| dropped > at)
    }

    /// Whether the device fails `request` as a whole.
    fn fails(&self, request: &Request) -> bool {
        let large = match self.large {
            Large::Taken | Large::Dropped(_) => false,
            Large::Aborted(above) | Large::Failed(above) => request.octets > above,
            Large::Refused(_) => true,
        };
        let question = request.question && matches!(self.question, Question::Failed(_));
        request.service == RPM && !request.lost && (large || question)
    }

    /// The device misbehaves so from here.
    fn set(&self, site: &Site, seed: u64) {
        let (silent, shy) = (self.silent.clone(), self.shy.clone());
        let (mut asked, mut read) = (BTreeSet::<u32>::new(), BTreeSet::<u32>::new());
        let (loses, n) = (self.loses, self.n);
        site.device(self.n, |device| {
            device.late = self.late;
            device.missing = self.missing.iter().copied().collect();
            device.loses.objects = silent.iter().map(|input| ai(*input)).collect();
            device.loses.reads_noted = Some(Vec::new());
            device.loses.wildcard = matches!(self.question, Question::Ignored);
            if let Question::Failed(failure) = self.question {
                device.unnamed.alone = Some(failure);
                device.unnamed.polls = Some(failure);
            }
            match self.large {
                Large::Taken => {}
                Large::Dropped(above) => device.loses.above = Some(above),
                Large::Aborted(above) => {
                    let failure = Failure::Abort(AbortReason::SEGMENTATION_NOT_SUPPORTED);
                    device.above = Some((above, failure));
                }
                Large::Failed(above) => device.above = Some((above, Failure::UNKNOWN_OBJECT)),
                Large::Refused(reason) => device.above = Some((0, Failure::Reject(reason))),
            }
            device.loses.by = Some(Box::new(move |ask: &Noted| {
                let inputs = inputs(ask);
                let new = |input: &&u32| !read.contains(*input);
                let is_new = inputs.iter().filter(new).count() > 0;
                let loses = match inputs[..] {
                    _ if ask.service == RP || !is_new => false,
                    // Its first ask alone, with every attempt.
                    [input] => shy.contains(&input),
                    // The same request, the same end.
                    _ => {
                        let sum = inputs.iter().fold(u64::from(n), |sum, input| {
                            sum.wrapping_mul(1_000_003).wrapping_add(u64::from(*input))
                        });
                        Rng::new(seed, sum).chance(loses)
                    }
                };
                match loses || ask.lost {
                    true => asked.extend(&inputs),
                    // One read by ReadProperty may be a probe.
                    false if ask.service == RPM => read.extend(&inputs),
                    false => read.extend(inputs.iter().filter(|input| asked.contains(*input))),
                }
                loses
            }));
        });
    }
}

/// The Analog Inputs `ask` names.
fn inputs(ask: &Noted) -> Vec<u32> {
    let objects = ask.objects.iter().map(|(object, _)| object);
    let of = |object: &&ObjectIdentifier| **object == ai(object.instance_number());
    objects.filter(of).map(|o| o.instance_number()).collect()
}

/// A request of the hub's as the judge has it, its repeats included.
#[derive(Debug, Clone)]
struct Request {
    /// When it went after the run began, and was answered or given up.
    at: Duration,
    end: Duration,
    service: u8,
    octets: usize,
    /// It asked which instance the device is.
    question: bool,
    inputs: Vec<u32>,
    /// How often it went.
    frames: u32,
    lost: bool,
}

/// The requests of `noted` for any points, in order.
fn asked(noted: &[Noted], from: Instant, one: Duration, late: Duration) -> Vec<Request> {
    let mut requests: Vec<Request> = Vec::new();
    let mut last: Option<&Noted> = None;
    for ask in noted {
        let at = ask.at - from;
        let end = at + if ask.lost { one } else { late };
        let repeats = last.is_some_and(|last| {
            let same = (last.service, &last.objects) == (ask.service, &ask.objects);
            same && last.lost && ask.at - last.at == one
        });
        last = Some(ask);
        let inputs = inputs(ask);
        match requests.last_mut().filter(|_| repeats) {
            Some(first) => {
                (first.end, first.lost) = (end, ask.lost);
                first.frames += 1;
            }
            None => requests.push(Request {
                at,
                end,
                service: ask.service,
                octets: ask.octets,
                question: ask.objects.len() > inputs.len(),
                inputs,
                frames: 1,
                lost: ask.lost,
            }),
        }
    }
    requests
}

/// The points of a lost request, as the judge follows them.
#[derive(Debug, Default)]
struct Lost {
    /// Those not asked for alone yet, and those that were, in vain.
    first: BTreeSet<u32>,
    second: BTreeSet<u32>,
    /// The points that go before the next round.
    before: BTreeSet<u32>,
    /// Each point answered alone so far.
    answered: bool,
}

/// The rules for what went to one device.
struct Judge<'a> {
    drawn: &'a Drawn,
    what: &'a str,
    /// The points asked for since the device was silent last, or at all.
    asked: BTreeSet<u32>,
    /// Those that answered, and those left unanswered twice: their start is
    /// over.
    read: BTreeSet<u32>,
    silent: BTreeSet<u32>,
    /// Those asked for by ReadProperty: by a probe, or as they start, where
    /// the device takes no request for all that one of them reads.
    singly: BTreeSet<u32>,
    /// Those that answered it: they are asked with every attempt.
    answer: BTreeSet<u32>,
    /// The last request.
    last: Option<Request>,
    lost: Vec<Lost>,
    /// How many requests in a row were lost.
    in_a_row: usize,
    /// How many lost requests may have had only points that answered alone,
    /// polls and those for one point too: after two, the next may be smaller.
    misses: usize,
    /// The last request for several points was answered, or none was lost
    /// since the device was silent.
    together: bool,
    /// It refused the service: each ask for a point looks as a probe does
    /// from here, so no order is judged.
    refused: bool,
}

impl Judge<'_> {
    /// The points never asked for that wait `at` then.
    fn waiting(&self, at: Duration) -> BTreeSet<u32> {
        let points = self.drawn.points.keys().copied();
        let over = |input: &u32| self.read.contains(input) || self.silent.contains(input);
        let waits = |input: &u32| {
            self.drawn.there(*input, at) && !self.asked.contains(input) && !over(input)
        };
        points.filter(waits).collect()
    }

    /// The device was silent for the hub: it knows nothing of the points.
    fn forgets(&mut self) {
        self.asked.clear();
        self.lost.clear();
        self.together = true;
        self.in_a_row = 0;
    }

    /// The points dropped `at` then are out.
    fn drops(&mut self, at: Duration) {
        let drawn = self.drawn;
        for n in 0..self.lost.len() {
            let there = |input: &u32| drawn.there(*input, at);
            let had = !self.lost[n].first.is_empty();
            let points = |lost: &Lost| lost.first.len() + lost.second.len();
            let before = points(&self.lost[n]);
            self.lost[n].first.retain(there);
            self.lost[n].second.retain(there);
            self.lost[n].answered &= points(&self.lost[n]) == before;
            if had && self.lost[n].first.is_empty() {
                // No later than this, and perhaps before.
                self.lost[n].before.clear();
            }
        }
        self.settled();
    }

    /// The first round of those lost may be over.
    fn settled(&mut self) {
        if self.lost.iter().all(|lost| lost.first.is_empty()) {
            self.in_a_row = 0;
        }
        let misses = &mut self.misses;
        self.lost.retain(|lost| {
            let over = lost.first.is_empty() && lost.second.is_empty();
            *misses += usize::from(over && lost.answered);
            !over
        });
    }

    /// Whether `request` is the probe after the last, lost as well, or the
    /// one before a second ask, which then doesn't go, nor anything else at
    /// once, up to `next`: the device is silent for the hub.
    fn finds_silence(&self, request: &Request, next: Option<&Request>) -> bool {
        let searched = |input: &u32| {
            let mut lost = self.lost.iter();
            lost.any(|lost| lost.first.contains(input) || lost.second.contains(input))
        };
        let goes_on =
            next.is_none_or(|next| next.at.abs_diff(request.end) < Duration::from_millis(1));
        let before = !goes_on && request.inputs.iter().all(searched);
        if request.service == RP && request.lost && before {
            return true;
        }
        let after = |last: &Request| {
            let at_once = request.at.abs_diff(last.end) < Duration::from_millis(1);
            last.lost && at_once
        };
        request.service == RP && request.lost && self.last.as_ref().is_some_and(after)
    }

    fn next(&mut self, request: Request, next: Option<&Request>) {
        match self.finds_silence(&request, next) {
            true => self.forgets(),
            false if self.refused || request.inputs.is_empty() => {}
            false => self.request(&request),
        }
        self.last = Some(request);
    }

    /// `input` started by itself, by `request`, and no other that could go
    /// with it waited. Nothing kept them apart: the device fails none for its
    /// size, nor may the hub think so, the last for several was answered, and
    /// no search is on.
    fn goes_with_others(&self, input: u32, request: &Request) {
        let plain = matches!(self.drawn.large, Large::Taken);
        let plain = plain && self.lost.is_empty() && self.together && self.misses < 2;
        if !plain || self.asked.contains(&input) {
            return;
        }
        let mut waiting = self.waiting(request.at);
        waiting.remove(&input);
        waiting.retain(|input| !self.singly.contains(input));
        let what = self.what;
        assert!(
            waiting.is_empty(),
            "{what}: {input} without {waiting:?}: {request:?}"
        );
    }

    /// `input` had its first ask alone, by `request`.
    fn asked_first(&mut self, input: u32, request: &Request) {
        let waiting = self.waiting(request.end);
        for lost in &mut self.lost {
            if lost.first.remove(&input) && lost.first.is_empty() {
                lost.before = waiting.clone();
            }
        }
    }

    fn request(&mut self, request: &Request) {
        let (what, inputs) = (self.what, &request.inputs);
        self.drops(request.at);
        if inputs.iter().any(|input| self.read.contains(input)) {
            // A poll, for all that those answered.
            let polled = |input: &u32| self.read.contains(input) || self.singly.contains(input);
            let polled = inputs.iter().all(polled);
            assert!(polled, "{what}: with points read before: {request:?}");
            self.misses += usize::from(request.lost && inputs.len() > 1);
            return;
        }
        // By ReadProperty, two may be for one property each.
        let answer = inputs.iter().all(|input| self.answer.contains(input));
        if !self.lost.is_empty() && request.lost && request.service == RPM && !answer {
            assert_eq!(request.frames, 1, "{what}: {request:?}, a search is on");
        }
        if request.service == RPM {
            // What a start asks again, its answer a failure.
            let one_job = matches!(self.drawn.large, Large::Aborted(_) | Large::Failed(_))
                || matches!(self.drawn.question, Question::Failed(_));
            for input in inputs {
                let dropped = self.drawn.points[input].1;
                let gone = dropped.is_some_and(|dropped| dropped + SLACK < request.at);
                assert!(!gone || one_job, "{what}: {input} was dropped: {request:?}");
            }
        }
        if request.service == RP {
            self.singly.extend(inputs);
            if !request.lost {
                self.answer.extend(inputs);
            }
        }
        if self.drawn.fails(request) {
            self.asked.extend(inputs);
            self.refused = matches!(self.drawn.large, Large::Refused(_));
            // Its start is over with that, or goes on by ReadProperty.
            if let [input] = inputs[..] {
                self.read.insert(input);
                self.asked_first(input, request);
                self.settled();
            } else {
                self.in_a_row = 0;
            }
            return;
        }
        let in_first = |lost: &Lost| inputs.iter().any(|input| lost.first.contains(input));
        let in_second = |lost: &Lost| inputs.iter().any(|input| lost.second.contains(input));
        let first = self.lost.iter().position(in_first);
        let second = self.lost.iter().position(in_second);
        let left = |lost: &Lost| -> Vec<u32> {
            let asked = |input: &u32| self.asked.contains(input) || self.singly.contains(input);
            let left = lost
                .before
                .iter()
                .filter(|input| self.drawn.there(**input, request.at) && !asked(input));
            left.copied().collect()
        };
        match (request.service, first, second) {
            (RPM, Some(n), _) => {
                assert_eq!(inputs.len(), 1, "{what}: together again: {request:?}");
                if self.in_a_row < 2 {
                    let left = left(&self.lost[n]);
                    assert!(left.is_empty(), "{what}: before {left:?}: {request:?}");
                }
                self.asked_first(inputs[0], request);
                if request.lost {
                    self.lost[n].second.insert(inputs[0]);
                }
            }
            (RPM, None, Some(_)) => panic!("{what}: the same way again: {request:?}"),
            // A probe may be for one of them too.
            (_, _, Some(n)) if request.lost => {
                let first = self.lost[n].first.iter();
                let first: Vec<_> = first
                    .filter(|input| !self.singly.contains(*input))
                    .collect();
                assert!(first.is_empty(), "{what}: before {first:?}: {request:?}");
                let left = left(&self.lost[n]);
                assert!(left.is_empty(), "{what}: before {left:?}: {request:?}");
                self.lost[n].second.remove(&inputs[0]);
                self.lost[n].answered = false;
                self.silent.insert(inputs[0]);
            }
            (_, _, Some(_)) => {}
            // The second try of a point that started by itself, or a probe.
            (RP, None, None) => {
                if self.asked.contains(&inputs[0]) {
                    match request.lost {
                        true => self.silent.insert(inputs[0]),
                        false => self.read.insert(inputs[0]),
                    };
                }
                return;
            }
            (RP, Some(n), None) => {
                // No probe, as nothing was lost: its first ask, singly.
                if self.last.as_ref().is_some_and(|last| !last.lost) {
                    self.asked_first(inputs[0], request);
                    if request.lost {
                        self.lost[n].second.insert(inputs[0]);
                    }
                    self.settled();
                }
                return;
            }
            _ => {
                if let ([input], RPM) = (&inputs[..], request.service) {
                    self.goes_with_others(*input, request);
                }
                let searched_first =
                    self.in_a_row > 1 && inputs.iter().any(|input| !self.asked.contains(input));
                assert!(!searched_first, "{what}: before the two lost: {request:?}");
                if request.service == RPM && inputs.len() > 1 {
                    self.together = !request.lost;
                    self.in_a_row = if request.lost { self.in_a_row + 1 } else { 0 };
                    if request.lost {
                        self.asked.extend(inputs);
                        let first = inputs.iter().copied();
                        let there = first.filter(|input| self.drawn.there(*input, request.end));
                        let first: BTreeSet<u32> = there.collect();
                        self.lost.push(Lost {
                            answered: first.len() == inputs.len(),
                            first,
                            second: BTreeSet::new(),
                            before: self.waiting(request.end),
                        });
                    }
                }
            }
        }
        if request.service == RPM {
            self.asked.extend(inputs);
        }
        if !request.lost {
            self.read.extend(inputs);
            for lost in &mut self.lost {
                let asked = lost.second.len();
                lost.second.retain(|input| !inputs.contains(input));
                // Its first ask alone is a miss too.
                self.misses += asked - lost.second.len();
            }
        }
        self.settled();
    }
}

/// What a look at a device's leases saw.
struct Look {
    at: Duration,
    /// When the oldest value among the live points was read.
    oldest: Option<Duration>,
}

/// No value got older than an interval, one ask, and what the answers in that
/// time took: `requests` are all the device had.
fn none_late(
    (drawn, what): (&Drawn, &str),
    (requests, looks): (&[Request], &[Look]),
    (one, every): (Duration, Duration),
) {
    // Those it drops cost the polls some too, until the size is learnt.
    if matches!(drawn.large, Large::Dropped(_)) {
        return;
    }
    // The timeouts each cost the values beside the one ask. A point that
    // starts by itself is asked again at once, but for a probe; and a poll may
    // be lost with the question, and a probe with it.
    let mut read: BTreeSet<u32> = BTreeSet::new();
    let mut searched: BTreeSet<u32> = BTreeSet::new();
    let cost: Vec<Duration> = (0..requests.len())
        .map(|at| {
            let before = requests[..at].iter().rev().take(2).find(|r| r.lost);
            let same = before.is_some_and(|before| before.inputs == requests[at].inputs);
            let ask = &requests[at];
            let polls = ask.service == RPM && ask.inputs.iter().any(|input| read.contains(input));
            if !ask.lost {
                read.extend(&ask.inputs);
            }
            if ask.lost && ask.inputs.len() > 1 {
                searched.extend(&ask.inputs);
            }
            let alone = !ask.inputs.iter().any(|input| searched.contains(input));
            let lost = u32::from(ask.lost && (same || alone)) + 2 * u32::from(ask.lost && polls);
            // A poll that is due goes before the next ask of a search.
            let waits = ask.service == RPM && !polls && !alone;
            one * (ask.frames - 1 + lost) + if waits { Duration::ZERO } else { drawn.late }
        })
        .collect();
    for look in looks {
        let Some(oldest) = look.oldest else {
            continue;
        };
        let since = requests.iter().zip(&cost);
        let since = since.filter(|(ask, _)| ask.end >= oldest && ask.at < look.at);
        let takes = since.map(|(_, cost)| *cost);
        let most = every + one + takes.sum::<Duration>() + 3 * drawn.late + 2 * SLACK;
        let (at, age) = (look.at, look.at - oldest);
        assert!(
            age <= most,
            "{what}: {age:?} old after {at:?}, for {most:?}"
        );
    }
}

/// Once an ask of a search was lost, the next goes only if it can be over
/// before the next poll is due.
fn asks_fit((drawn, what): (&Drawn, &str), requests: &[Request], every: Duration) {
    let (mut read, mut searched) = (BTreeSet::<u32>::new(), BTreeSet::<u32>::new());
    // How often each was asked for alone in vain: twice, it is known.
    let mut alone: BTreeMap<u32, u32> = BTreeMap::new();
    // When the last poll went, and whether the start before was lost since.
    let (mut polled, mut lost, mut last): (_, _, Option<&Request>) = (None, false, None);
    for ask in requests {
        let polls = ask.service == RPM && ask.inputs.iter().any(|input| read.contains(input));
        let probe = ask.service == RP && last.is_some_and(|last| last.lost && ask.at == last.end);
        last = Some(ask);
        // An answer by ReadProperty may be a silent device's, to a probe.
        let starts = ask.service == RPM || ask.inputs.iter().all(|i| searched.contains(i));
        if starts && !(ask.lost || probe) {
            read.extend(&ask.inputs);
        }
        if probe || ask.inputs.is_empty() {
            // One lost: the device is silent, and polled anew once it is back.
            polled = polled.filter(|_| !(probe && ask.lost));
            continue;
        }
        if polls {
            (polled, lost) = (Some(ask.at), false);
            continue;
        }
        let known = |input: &u32| alone.get(input).is_some_and(|times| *times > 1);
        let search = ask.inputs.iter().all(|i| searched.contains(i) && !known(i));
        let polls_any = read.iter().any(|input| drawn.there(*input, ask.at + SLACK));
        let search = search && polls_any;
        if let ([input], true) = (&ask.inputs[..], ask.lost) {
            *alone.entry(*input).or_default() += 1;
        }
        if let (Some(polled), true, true, true) = (polled, lost, search, ask.lost) {
            let due = polled + every;
            // The answer to the question before it may take its time.
            let fits = ask.at >= due || ask.end <= due + drawn.late + SLACK;
            assert!(fits, "{what}: due at {due:?}: {ask:?}");
        }
        if ask.lost && ask.inputs.len() > 1 {
            searched.extend(&ask.inputs);
        }
        lost = ask.lost;
    }
}

async fn run((seed, _): Run) {
    // Not the runs the same seeds make elsewhere.
    let mut rng = Rng::new(seed, 0x3254_0000_0000);
    let (timeout, retries, _) = REQUESTS[rng.below(LOCAL)];
    let one = Duration::from_secs(timeout);
    let every = EVERY * [1, 1, 30][rng.below(3)];
    let wide = rng.chance(20);
    let options = WatchOptions {
        subscribe: false,
        poll_every: every,
        reads: match wide {
            true => Reads::points(),
            false => Reads {
                first: Vec::new(),
                name: false,
                ..Reads::value()
            },
        },
        ..WatchOptions::default()
    };
    let requests = RequestSettings::new()
        .with_apdu_timeout(one)
        .with_apdu_retries(retries);
    let numbers = &[1, NEAR, NEAR + 1][rng.below(3)..];
    let site = Site::start_with(numbers, options, requests, RequestLimits::new(0)).await;
    let devices: Vec<Drawn> = numbers
        .iter()
        .map(|n| Drawn::draw(&mut rng, *n, one))
        .collect();
    let what = format!("seed {seed}: {timeout} s, {retries} retries, every {every:?}");
    println!("{what}, {devices:?}");
    for device in &devices {
        device.set(&site, seed);
    }
    let from = Instant::now();
    let mut leases: Vec<BTreeMap<u32, Lease>> = devices.iter().map(|_| BTreeMap::new()).collect();
    let mut looks: Vec<Vec<Look>> = devices.iter().map(|_| Vec::new()).collect();
    // When each point was first called silent.
    let mut called: Vec<BTreeMap<u32, Duration>> =
        devices.iter().map(|_| BTreeMap::new()).collect();
    let mut calm = Duration::ZERO;
    while calm < 3 * MINUTE {
        let now = from.elapsed();
        // A device whose polls take minutes has one ask between two.
        assert!(now < 180 * MINUTE, "{what}: not over");
        let mut settled = true;
        for (at, device) in devices.iter().enumerate() {
            let what = format!("{what}: device {}", device.n);
            for (input, (added, dropped)) in &device.points {
                settled &= *added <= now;
                let there = leases[at].contains_key(input);
                if !there && *added <= now && dropped.is_none_or(|dropped| dropped > now) {
                    leases[at].insert(*input, site.lease(device.n, *input));
                } else if there && dropped.is_some_and(|dropped| dropped <= now) {
                    leases[at].remove(input);
                }
            }
            let mut look = Look {
                at: now,
                oldest: None,
            };
            for (input, lease) in &leases[at] {
                let snapshot = lease.snapshot();
                let is_silent = device.silent.contains(input);
                match (snapshot.state, &snapshot.why) {
                    (Phase::Unreachable, Some(Why::Unanswered)) => {
                        assert!(is_silent, "{what}: {input} answers: {snapshot:?}");
                        called[at].entry(*input).or_insert(now);
                    }
                    (Phase::Unreachable, _) => settled &= is_silent,
                    (Phase::Starting, _) => settled = false,
                    (Phase::Live, _) => {
                        assert!(!is_silent, "{what}: {input} is silent: {snapshot:?}");
                        let updated = snapshot.updated.map(|updated| updated - from);
                        look.oldest = [look.oldest, updated].into_iter().flatten().min();
                    }
                    _ => {}
                }
            }
            looks[at].push(look);
        }
        calm = if settled { calm + TICK } else { Duration::ZERO };
        tokio::time::sleep(TICK).await;
    }
    for (at, device) in devices.iter().enumerate() {
        let what = format!("{what}: device {}", device.n);
        let noted = {
            let devices = site.devices.lock().unwrap();
            devices.by[&device.n].loses.reads_noted.clone().unwrap()
        };
        let requests = asked(&noted, from, one, device.late);
        let mut judge = Judge {
            drawn: device,
            what: &what,
            asked: BTreeSet::new(),
            read: BTreeSet::new(),
            silent: BTreeSet::new(),
            singly: BTreeSet::new(),
            answer: BTreeSet::new(),
            last: None,
            lost: Vec::new(),
            in_a_row: 0,
            misses: 0,
            together: true,
            refused: false,
        };
        for (n, request) in requests.iter().enumerate() {
            judge.next(request.clone(), requests.get(n + 1));
        }
        for (input, when) in &called[at] {
            let alone = |request: &&Request| request.inputs == [*input] && request.lost;
            let before = requests
                .iter()
                .filter(alone)
                .filter(|request| request.at < *when);
            assert!(before.count() > 1, "{what}: {input} wasn't asked twice");
        }
        asks_fit((device, &what), &requests, every);
        none_late((device, &what), (&requests, &looks[at]), (one, every));
    }
    drop(leases);
    settle().await;
    site.stop().await;
}

/// Each fourth run from the one of number `quarter`: in one test, all of them
/// take a minute on a slow machine.
fn first_reads_go_together(quarter: usize) {
    passes(runs(&[], SEEDS, 0).skip(quarter).step_by(4), run);
}

#[test]
fn first_reads_go_together_by_the_rules_1() {
    first_reads_go_together(0);
}

#[test]
fn first_reads_go_together_by_the_rules_2() {
    first_reads_go_together(1);
}

#[test]
fn first_reads_go_together_by_the_rules_3() {
    first_reads_go_together(2);
}

#[test]
fn first_reads_go_together_by_the_rules_4() {
    first_reads_go_together(3);
}
