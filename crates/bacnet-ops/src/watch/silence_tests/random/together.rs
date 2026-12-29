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
//! | A device that answered no ReadPropertyMultiple yet is asked first, in a search, for the point that answered the probe, and, that lost, for one property of it. If two such requests for it alone are lost, none goes for an hour. |
//! | The size the client goes by is only smaller if two requests lost say so, the later as large, for points that all answer and with none so large answered between them; or if that device answers none. |
//! | Where the probe was the question, a point may have its second ask at once, three times. |
//! | From the first lost one on, a request goes as often as the device needs: once. |
//! | A poll waits for one ask at most, and no ask that may be lost goes when it can't be over before the next poll is due. |
//! | No ask goes for a point dropped before. |

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::request_settings::RequestSettings;

use super::super::super::hub::Reads;
use super::super::super::test_lab::{RP, RPM};
use super::super::super::test_site::{NEAR, Site, point, station};
use super::super::super::{Watched, Why};
use super::*;
use crate::limits::RequestLimits;

mod drawn;
mod limit;

use drawn::{Drawn, Large, Question, Request, asked};
use limit::{size_is_right, size_is_said};

/// The seeds of the runs in CI.
const SEEDS: Range<u64> = 0..120;

/// Those of the first 12,000 that found a loss counted for the size by
/// mistake (three), a last step that held up a poll, and one that went
/// although the device had answered a row of a lost poll.
const FOUND: [Run; 5] = [(142, 0), (277, 0), (562, 0), (207, 0), (9797, 0)];

/// No device's requests go out later than this for the hub's own work.
const SLACK: Duration = TICK;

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
    /// It refused the service, or the hub found that it never answers it: each
    /// ask for a point looks as a probe does from here, so no order is judged.
    refused: bool,
    /// It answered a ReadPropertyMultiple.
    takes: bool,
    /// The point it last answered by ReadProperty; `None` if it was asked
    /// which instance it is since.
    heard: Option<u32>,
    /// The point to ask for one property by ReadPropertyMultiple, next.
    owed: Option<u32>,
    /// The point whose first ask was lost last, the probe after it to come.
    probing: Option<u32>,
    /// The one with its second ask before its turn, as that probe was the
    /// question, and how many had one.
    early: (Option<u32>, usize),
    /// How many ReadPropertyMultiple requests for a point alone it lost, as
    /// long as it answered none.
    vain: BTreeMap<u32, usize>,
    /// When it left that one property unanswered.
    unserved: Option<Duration>,
    /// The points of the last poll, if it was lost: each is asked for alone.
    poll: BTreeSet<u32>,
    /// It is silent for the hub, and only probed.
    gone: bool,
    /// The probe after a lost poll found it silent, which goes to a point
    /// that may be silent if the poll had the question.
    polled: bool,
    /// How often its requests have to go.
    needed: u32,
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
        self.gone = true;
        self.in_a_row = 0;
        (self.owed, self.probing, self.early) = (None, None, (None, 0));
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

    /// Whether the last request asked for a point read before.
    fn after_poll(&self) -> bool {
        let read = |last: &Request| last.inputs.iter().any(|input| self.read.contains(input));
        self.last.as_ref().is_some_and(read)
    }

    /// Whether `request` is the probe after the last, lost as well, or the
    /// one before a second ask, which then doesn't go, nor anything else at
    /// once, up to `next`: the device is silent for the hub.
    fn finds_silence(&self, request: &Request, next: Option<&Request>) -> bool {
        let waiting = self.waiting(request.at);
        let searched = |input: &u32| {
            let mut lost = self.lost.iter();
            lost.any(|lost| lost.first.contains(input) || lost.second.contains(input))
                || waiting.contains(input)
        };
        let goes_on =
            next.is_none_or(|next| next.at.abs_diff(request.end) < Duration::from_millis(1));
        let before = !goes_on && request.inputs.iter().all(searched);
        if request.service == RP && request.lost && before {
            return true;
        }
        let after = |last: &Request| last.is_probed_by(request);
        // The question it ignores was before those two, and a third goes.
        let ignored = matches!(self.drawn.question, Question::Ignored);
        let ignored = ignored
            && self
                .last
                .as_ref()
                .is_some_and(|last| last.inputs.is_empty());
        let answered = next.is_some_and(|next| next.service == RP && !next.lost);
        let third = ignored && goes_on && answered;
        // The point never answered, and may be what is silent: the question
        // goes too, but after a poll.
        let never = |input: &u32| !self.answer.contains(input) && !self.read.contains(input);
        let never = !request.inputs.is_empty() && request.inputs.iter().all(never);
        let asks = next.is_some_and(|next| next.service == RP && next.inputs.is_empty());
        let third = third || never && !self.after_poll() && goes_on && asks;
        let after = self.last.as_ref().is_some_and(after);
        request.service == RP && request.lost && after && !third
    }

    fn next(&mut self, request: Request, next: Option<&Request>) {
        self.counts_vain(&request);
        match self.finds_silence(&request, next) {
            true => {
                self.polled |= self.after_poll();
                self.forgets();
            }
            false if self.refused => self.stays_unserved(&request),
            false if request.inputs.is_empty() => {}
            false if self.asks_service(&request) => {}
            false => self.request(&request),
        }
        if request.service == RP && !request.lost {
            self.heard = request.inputs.first().copied();
            if let Some(input) = self.probing.take() {
                let there = |heard: &u32| self.drawn.there(*heard, request.end);
                let early = !self.takes && !self.heard.is_some_and(|heard| there(&heard));
                self.early.0 = early.then_some(input);
            }
        }
        self.takes |= request.service == RPM && !request.lost;
        self.gone &= request.lost;
        self.last = Some(request);
    }

    /// Count `request`, if it is a ReadPropertyMultiple for one point alone,
    /// lost on a device that answered none.
    fn counts_vain(&mut self, request: &Request) {
        if let (RPM, true, false, [input]) = (
            request.service,
            request.lost,
            self.takes,
            &request.inputs[..],
        ) {
            *self.vain.entry(*input).or_default() += 1;
        }
    }

    /// Whether `request` is the one for one property by ReadPropertyMultiple:
    /// for a point that answers ReadProperty, on a device that answered none
    /// of those yet. It goes where it is owed, next.
    fn asks_service(&mut self, request: &Request) -> bool {
        let what = self.what;
        let [input] = request.inputs[..] else {
            return false;
        };
        // No poll, nor a row of one asked by itself.
        let row = self.poll.contains(&input) && self.drawn.single.contains(&input);
        let polls = request.question || row;
        if request.service != RPM || request.properties > 1 || polls {
            return false;
        }
        if self.takes {
            let all = self.drawn.single.contains(&input) || self.drawn.missing.contains(&input);
            assert!(all, "{what}: it takes the service: {request:?}");
            return false;
        }
        assert!(self.answer.contains(&input), "{what}: {request:?}");
        self.owed = None;
        if request.lost && self.vain.get(&input).is_none_or(|lost| *lost < 2) {
            // Too few to tell: once more.
            self.owed = Some(input);
        } else if request.lost {
            self.unserved = Some(request.end);
            self.refused = true;
            self.lost.clear();
        }
        true
    }

    /// It left one property unanswered: it is asked for no more in one
    /// request, for an hour.
    fn stays_unserved(&self, request: &Request) {
        let (what, unserved) = (self.what, self.unserved);
        let tested = |at: Duration| request.at + SLACK >= at + 60 * MINUTE;
        let goes = request.service == RP || unserved.is_none_or(tested);
        assert!(goes, "{what}: unserved since {unserved:?}: {request:?}");
    }

    /// On a device that answered no ReadPropertyMultiple yet, a search begins
    /// with the point that answered the probe, and `request` is of one: a
    /// point that isn't searched joins it.
    fn begins(&mut self, request: &Request) {
        let Some(heard) = self.heard.filter(|_| !self.takes) else {
            return;
        };
        let what = self.what;
        let searched = self.lost.iter().any(|lost| lost.first.contains(&heard));
        let joins = self.in_a_row > 1 && self.waiting(request.at).contains(&heard);
        if searched || joins {
            assert_eq!(request.inputs, [heard], "{what}: {request:?}");
        }
        if joins && !searched {
            let last = self.lost.last_mut().expect("two are searched");
            last.first.insert(heard);
        }
        if request.inputs == [heard] && request.lost {
            self.owed = Some(heard);
        }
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
            let refuses = matches!(self.drawn.large, Large::Refused(_));
            self.refused |= refuses && self.drawn.fails(request);
            if request.lost {
                self.poll.extend(inputs);
            }
            return;
        }
        if request.service == RPM {
            self.poll.clear();
            let owed = self.owed.take();
            let owed = owed.filter(|owed| self.drawn.there(*owed, request.at));
            assert_eq!(owed, None, "{what}: before one property: {request:?}");
            let searched = |lost: &Lost| inputs.iter().any(|input| lost.first.contains(input));
            if self.in_a_row > 1 || self.lost.iter().any(searched) {
                self.begins(request);
            }
        }
        // By ReadProperty, two may be for one property each.
        let answer = inputs.iter().all(|input| self.answer.contains(input));
        if !self.lost.is_empty() && request.lost && request.service == RPM && !answer {
            let most = self.needed;
            assert!(
                request.frames <= most,
                "{what}: {request:?}, a search is on"
            );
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
                    self.probing = Some(inputs[0]);
                }
            }
            (RPM, None, Some(_)) => panic!("{what}: the same way again: {request:?}"),
            // A probe may be for one of them too.
            (_, _, Some(n)) if request.lost => {
                let first = self.lost[n].first.iter();
                let first: Vec<_> = first
                    .filter(|input| !self.singly.contains(*input))
                    .collect();
                let left = left(&self.lost[n]);
                let (early, times) = self.early;
                if early != Some(inputs[0]) || times > 2 {
                    assert!(first.is_empty(), "{what}: before {first:?}: {request:?}");
                    assert!(left.is_empty(), "{what}: before {left:?}: {request:?}");
                }
                self.early = (None, times + 1);
                self.lost[n].second.remove(&inputs[0]);
                self.lost[n].answered = false;
                self.silent.insert(inputs[0]);
            }
            (_, _, Some(_)) => {}
            // The second try of a point that started by itself, or a probe.
            (RP, None, None) => {
                let last = self.last.as_ref();
                let probe = self.gone || last.is_some_and(|last| last.is_probed_by(request));
                if !probe && !request.lost && self.drawn.single.contains(&inputs[0]) {
                    // All it reads.
                    self.read.insert(inputs[0]);
                } else if self.asked.contains(&inputs[0]) {
                    if request.lost {
                        self.silent.insert(inputs[0]);
                    } else if self.read.insert(inputs[0]) {
                        self.misses += 1;
                    }
                }
                return;
            }
            (RP, Some(n), None) => {
                // No probe, as nothing was lost: its first ask, singly. After
                // the question alone it may be either.
                let last = self.last.as_ref();
                if last.is_some_and(|last| !last.lost || last.inputs.is_empty()) {
                    self.asked_first(inputs[0], request);
                    if request.lost {
                        self.lost[n].second.insert(inputs[0]);
                        self.probing = Some(inputs[0]);
                    } else if self.drawn.single.contains(&inputs[0]) {
                        self.read.insert(inputs[0]);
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
    // Those it drops cost the polls some too, until the size is learnt, and
    // one poll of a slow device may take longer than the interval.
    if matches!(drawn.large, Large::Dropped(_)) || drawn.is_slow(one) {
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
            if probe && ask.lost {
                polled = None;
                read.clear();
            }
            continue;
        }
        if ask.lost && ask.service == RPM && ask.properties == 1 {
            // It answers none of those: the search is over.
            searched.clear();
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
        .map(|n| Drawn::draw(&mut rng, *n, (one, retries)))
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
    // And each that isn't, for a device that answers nothing.
    let mut gone: Vec<BTreeMap<u32, Duration>> = called.clone();
    let mut calm = Duration::ZERO;
    while calm < 3 * MINUTE {
        let now = from.elapsed();
        // A device whose polls take minutes has one ask between two.
        assert!(now < 720 * MINUTE, "{what}: not over");
        let mut settled = true;
        for (at, device) in devices.iter().enumerate() {
            let what = format!("{what}: device {}", device.n);
            for (input, (added, dropped)) in &device.points {
                settled &= *added <= now;
                let there = leases[at].contains_key(input);
                if !there && *added <= now && dropped.is_none_or(|dropped| dropped > now) {
                    let mut point = point(device.n, *input);
                    if device.single.contains(input) {
                        point.watched = Watched::Property {
                            property: PropertyIdentifier::PRESENT_VALUE,
                            index: None,
                        };
                    }
                    leases[at].insert(*input, site.hub.watch(point).unwrap());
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
                    (Phase::Unreachable, why) => {
                        if !is_silent && matches!(why, Some(Why::NoAnswer(_))) {
                            gone[at].entry(*input).or_insert(now);
                        }
                        settled &= is_silent;
                    }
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
        // TODO-REMOVE
        if std::env::var("JUDGE").is_ok() {
            for r in &requests {
                println!(
                    "REQ {} {:>8.2} {:>8.2} {} {} {:?} x{}{}",
                    device.n,
                    r.at.as_secs_f64(),
                    r.end.as_secs_f64(),
                    if r.service == RP { "RP " } else { "RPM" },
                    if r.question { "?" } else { " " },
                    r.inputs,
                    r.frames,
                    if r.lost { " lost" } else { "" }
                );
            }
        }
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
            takes: false,
            heard: None,
            owed: None,
            probing: None,
            early: (None, 0),
            vain: BTreeMap::new(),
            poll: BTreeSet::new(),
            gone: false,
            polled: false,
            unserved: None,
            // A shy point's first is lost beside.
            needed: match device.is_slow(one) {
                true => 2 + u32::from(!device.shy.is_empty()),
                false => 1,
            },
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
        // It answers the question, so no first read finds it silent.
        let ignored = matches!(device.question, Question::Ignored);
        assert!(
            ignored || device.is_slow(one) || judge.polled || gone[at].is_empty(),
            "{what}: healthy, but silent: {:?}",
            gone[at]
        );
        let limit = site.client.rpm_limit(&station(device.n));
        let unserved = judge.unserved.is_some();
        size_is_said((device, &what), &requests, (limit, unserved));
        if !(unserved || device.is_slow(one)) {
            size_is_right((device, &what), &requests, limit);
        }
        if !device.is_slow(one) {
            asks_fit((device, &what), &requests, every);
        }
        none_late((device, &what), (&requests, &looks[at]), (one, every));
    }
    drop(leases);
    settle().await;
    site.stop().await;
}

/// Each fourth run from the one of number `quarter`: in one test, all of them
/// take a minute on a slow machine.
fn first_reads_go_together(quarter: usize) {
    passes(runs(&FOUND, SEEDS, 0).skip(quarter).step_by(4), run);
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
