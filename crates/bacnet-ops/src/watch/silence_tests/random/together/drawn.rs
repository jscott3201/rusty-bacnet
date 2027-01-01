//! What a run draws of its devices, and what the devices note of the hub's
//! requests, as the judge reads them.

use std::collections::{BTreeMap, BTreeSet};

use bacnet_types::enums::{AbortReason, RejectReason};
use bacnet_types::primitives::ObjectIdentifier;

use super::super::super::super::test_lab::{Noted, RP, RPM};
use super::super::super::super::test_site::Site;
use super::super::super::size::{NAME, ROW};
use super::*;

/// How a device treats requests for more than it takes.
#[derive(Debug, Clone, Copy)]
pub(super) enum Large {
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
pub(super) enum Question {
    Answered,
    /// It fails the request that asks it.
    Failed(Failure),
    /// It drops that request.
    Ignored,
}

/// A device of a run, and the points watched there.
#[derive(Debug)]
pub(super) struct Drawn {
    pub(super) n: u8,
    /// When each point is watched after the run began, and dropped, if it is.
    pub(super) points: BTreeMap<u32, (Duration, Option<Duration>)>,
    pub(super) silent: BTreeSet<u32>,
    pub(super) missing: BTreeSet<u32>,
    /// Those watched for one property, which is read by ReadProperty alone if
    /// nothing goes with it.
    pub(super) single: BTreeSet<u32>,
    /// Those whose first ask alone it loses.
    pub(super) shy: BTreeSet<u32>,
    /// How many percent of the requests for several points never read so far
    /// it loses, each always.
    pub(super) loses: usize,
    pub(super) large: Large,
    pub(super) question: Question,
    /// Each answer comes this late: after a third of a timeout, say, or one
    /// and a half.
    pub(super) late: Duration,
}

impl Drawn {
    pub(super) fn draw(rng: &mut Rng, n: u8, (one, retries): (Duration, u8)) -> Self {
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
            // Every one, however small.
            8 => Large::Dropped(0),
            _ => Large::Taken,
        };
        let question = match rng.below(10) {
            0 => Question::Ignored,
            1 => Question::Failed(Failure::UNKNOWN_OBJECT),
            2 => Question::Failed(Failure::BUSY),
            _ => Question::Answered,
        };
        let single = match rng.below(10) {
            0..=2 => points.keys().copied().collect(),
            3 => points.keys().copied().filter(|_| rng.chance(50)).collect(),
            _ => BTreeSet::new(),
        };
        let answers = !matches!(large, Large::Refused(_));
        let late = match rng.below(20) {
            0..=4 if answers => one / 3,
            // More points would take its polls hours to read.
            5..=7 if answers && retries > 0 && count < 13 => one * 3 / 2,
            _ => Duration::ZERO,
        };
        Self {
            n,
            points,
            single,
            silent,
            missing,
            shy,
            loses: [0, 0, 30, 60][rng.below(4)],
            question,
            late,
            large,
        }
    }

    /// Whether each answer takes more than a timeout.
    pub(super) fn is_slow(&self, one: Duration) -> bool {
        self.late > one
    }

    /// Whether `input` is watched `at` then: added before, and not dropped.
    pub(super) fn there(&self, input: u32, at: Duration) -> bool {
        let (added, dropped) = self.points[&input];
        added < at && dropped.is_none_or(|dropped| dropped > at)
    }

    /// Whether the device fails `request` as a whole.
    pub(super) fn fails(&self, request: &Request) -> bool {
        let large = match self.large {
            Large::Taken | Large::Dropped(_) => false,
            Large::Aborted(above) | Large::Failed(above) => request.octets > above,
            Large::Refused(_) => true,
        };
        let question = request.question && matches!(self.question, Question::Failed(_));
        request.service == RPM && !request.lost && (large || question)
    }

    /// The device misbehaves so from here.
    pub(super) fn set(&self, site: &Site, seed: u64) {
        let (silent, shy) = (self.silent.clone(), self.shy.clone());
        let (mut asked, mut read) = (BTreeSet::<u32>::new(), BTreeSet::<u32>::new());
        let (loses, n) = (self.loses, self.n);
        let (mut waits, mut last_lost) = (shy.clone(), false);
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
                    // By ReadProperty too, but no probe, which would find it
                    // silent.
                    [input] if ask.service == RP => {
                        !last_lost && asked.contains(&input) && is_new && waits.remove(&input)
                    }
                    _ if ask.service == RP || !is_new => false,
                    // Its first ask alone, with every attempt.
                    [input] => {
                        waits.remove(&input);
                        shy.contains(&input)
                    }
                    // The same request, the same end.
                    _ => {
                        let sum = inputs.iter().fold(u64::from(n), |sum, input| {
                            sum.wrapping_mul(1_000_003).wrapping_add(u64::from(*input))
                        });
                        Rng::new(seed, sum).chance(loses)
                    }
                };
                last_lost = loses || ask.lost;
                match last_lost {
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
pub(super) fn inputs(ask: &Noted) -> Vec<u32> {
    let objects = ask.objects.iter().map(|(object, _)| object);
    let of = |object: &&ObjectIdentifier| **object == ai(object.instance_number());
    objects.filter(of).map(|o| o.instance_number()).collect()
}

/// A request of the hub's as the judge has it, its repeats included.
#[derive(Debug, Clone)]
pub(super) struct Request {
    /// When it went after the run began, and was answered or given up.
    pub(super) at: Duration,
    pub(super) end: Duration,
    pub(super) service: u8,
    pub(super) octets: usize,
    /// How many properties, of the points.
    pub(super) properties: usize,
    /// It asked which instance the device is.
    pub(super) question: bool,
    pub(super) inputs: Vec<u32>,
    /// How often it went.
    pub(super) frames: u32,
    pub(super) lost: bool,
}

impl Request {
    /// Whether `next` went as this one was given up, as a probe does.
    pub(super) fn is_probed_by(&self, next: &Request) -> bool {
        self.lost && next.at.abs_diff(self.end) < Duration::from_millis(1)
    }
}

/// The requests of `noted` for any points, in order.
pub(super) fn asked(noted: &[Noted], from: Instant, one: Duration, late: Duration) -> Vec<Request> {
    let mut requests: Vec<Request> = Vec::new();
    let mut last: Option<&Noted> = None;
    for ask in noted {
        let at = ask.at - from;
        let end = at + if ask.lost { one } else { late };
        let repeats = last.is_some_and(|last| {
            let same = (last.service, &last.objects) == (ask.service, &ask.objects);
            same && (last.lost || late > one) && ask.at - last.at == one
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
                properties: ask.objects.iter().map(|(_, asked)| asked).sum::<usize>()
                    - (ask.objects.len() - inputs.len()),
                question: ask.objects.len() > inputs.len(),
                inputs,
                frames: 1,
                lost: ask.lost,
            }),
        }
    }
    if late > one {
        // Its answer came as it was given up already, or after the repeat.
        for request in &mut requests {
            let tried = one * request.frames;
            request.lost |= late > tried;
            request.end = request.at + if request.lost { tried } else { late };
        }
    }
    requests
}
