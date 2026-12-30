//! The judge of the [random requests](super): it knows the rules and none of
//! the queue.

use super::*;

/// Units have so many places in a row at the most while others could go.
const ROW: u32 = 8;

/// And renewals so many while another that is no unit's could.
const RENEWALS: u32 = 3;

/// So many urgent renewals of a device may cost one of its other requests a
/// place, and one of those that aren't.
const URGENT_COST: usize = 3;

/// Each went as soon as it could have: a place after the one before, at both
/// rates, with its device and, behind a router, the path free. And no two
/// had the same device or path at once. One without a turn asks for neither.
pub(super) fn judge_places(
    asked: &[Asked],
    global: Duration,
    of: impl Fn(u16) -> Duration,
    what: &str,
) {
    let mut last: Option<&Asked> = None;
    let mut on_network: BTreeMap<u16, &Asked> = BTreeMap::new();
    let mut on_path: BTreeMap<u16, &Asked> = BTreeMap::new();
    let mut at_device: BTreeMap<(u16, u32), &Asked> = BTreeMap::new();
    for one in asked.iter().filter(|one| one.went.is_some()) {
        let now = one.went.unwrap();
        // One that isn't over yet, at the end of the run, had no successor.
        let over = |until: Option<Instant>| until.unwrap_or(now + SECOND);
        let place = last.map(|last| last.went.unwrap() + global);
        let there = on_network.get(&one.network);
        let its_place = there.map(|there| there.went.unwrap() + of(one.network));
        let turn = one.kind != Kind::Turnless;
        let path = on_path.get(&one.network).filter(|_| turn);
        let path = path
            .filter(|_| one.network != 0)
            .map(|there| over(there.ended));
        let device = at_device.get(&(one.network, one.device));
        let device = device.filter(|_| turn);
        let device = device.map(
            |before| match one.kind == Kind::Later && before.of == one.of {
                true => over(before.ended),
                false => over(before.keeps_until()),
            },
        );
        let could = [place, its_place, path, device].into_iter().flatten();
        let could = could.fold(one.asked, Instant::max);
        assert_eq!(now, could, "{what}: {one:?} after {last:?}");
        last = Some(one);
        on_network.insert(one.network, one);
        if turn {
            on_path.insert(one.network, one);
            at_device.insert((one.network, one.device), one);
        }
    }
}

/// On `network`, which units keep free of others: no new unit goes while one
/// without a turn waits that another went before, unless one of those went
/// between the two. How many waited while a new unit went.
pub(super) fn judge_turnless(asked: &[Asked], network: u16, what: &str) -> usize {
    let there: Vec<&Asked> = asked.iter().filter(|one| one.network == network).collect();
    let turnless = || there.iter().filter(|one| one.kind == Kind::Turnless);
    let (mut before, mut judged) = (None, 0);
    for one in &there {
        let Some(now) = one.went else { break };
        match one.kind {
            Kind::Turnless => before = None,
            Kind::First => {
                let waits = || turnless().filter(|other| other.waits(now));
                let again = before.and_then(|before| waits().find(|other| other.asked < before));
                assert!(again.is_none(), "{what}: {again:?} waits at {one:?} too");
                judged += waits().count();
                before = Some(now);
            }
            _ => {}
        }
    }
    judged
}

/// One without a turn goes between the requests of a unit that has begun on its
/// network only after so many places of units in a row, there or in all, or
/// while an urgent renewal waits.
pub(super) fn judge_between(asked: &[Asked], what: &str) {
    let (mut all, mut rows) = (0, BTreeMap::new());
    for one in asked {
        let Some(now) = one.went else { break };
        let row = rows.entry(one.network).or_insert(0);
        let waiting = || asked.iter().filter(|other| other.waits(now));
        if one.kind == Kind::Turnless && all.max(*row) < ROW {
            let there = |other: &&Asked| other.network == one.network;
            let later = waiting()
                .filter(there)
                .find(|other| other.kind == Kind::Later);
            let urgent = waiting().any(|other| other.kind.urgent(now).is_some());
            assert!(
                later.is_none() || urgent,
                "{what}: {one:?} before {later:?}"
            );
        }
        match one.kind {
            Kind::First | Kind::Later => (all, *row) = (all + 1, *row + 1),
            Kind::Renewal(..) => {}
            Kind::Own | Kind::Watch | Kind::Turnless => (all, *row) = (0, 0),
        }
    }
}

/// On `network`, which has a path but no rate of its own, one without a turn
/// is in one line with those on the local network at the global rate alone:
/// none of these goes that came after it, unless another there came before.
/// How many of them went as it waited.
pub(super) fn judge_line(asked: &[Asked], network: u16, what: &str) -> usize {
    let is_own = |one: &&Asked| matches!(one.kind, Kind::Own | Kind::Watch);
    let local = || asked.iter().filter(|one| one.network == 0);
    let mut judged = 0;
    for one in local().filter(is_own) {
        let Some(now) = one.went else { break };
        let waits = |other: &&Asked| other.waits(now);
        let there = asked.iter().filter(|other| other.network == network);
        let mut turnless = there.filter(|other| other.kind == Kind::Turnless);
        let Some(first) = turnless.find(waits) else {
            continue;
        };
        let others = local().filter(waits);
        let others = others.filter(|other| is_own(other) || other.kind == Kind::Turnless);
        let oldest = others.fold(one.asked, |oldest, other| oldest.min(other.asked));
        assert!(oldest <= first.asked, "{what}: {first:?} waits at {one:?}");
        judged += 1;
    }
    judged
}

/// A count that may be uncertain, as two things came in the same instant.
#[derive(Debug, Clone, Copy, Default)]
struct Count {
    least: u32,
    most: u32,
}

/// What the renewals of a device cost its own requests: for each of those, by
/// its task and when it was asked for, the renewals that cost it a place for
/// sure, by when they went. The rate is of a place each 100 ms.
type Lost = BTreeMap<(u32, Instant), HashSet<Instant>>;

/// Of the own requests to `device` that wait until `now` at least the first,
/// which is next in line there as somebody is out on it. `None` if a unit
/// waits there, which goes first.
fn first_own(asked: &[Asked], device: u32, now: Instant) -> Option<&Asked> {
    let there = asked.iter().filter(|one| one.device == device);
    let mut there = there.filter(|one| {
        let gone = one.went.or(one.ended);
        one.asked <= now && gone.is_none_or(|gone| gone >= now)
    });
    // One that comes in this instant may be too late for it.
    let own = |one: &&Asked| one.kind == Kind::Own && one.asked < now;
    let first = there.clone().filter(own);
    let unit = there.any(|one| one.kind == Kind::First);
    first.min_by_key(|one| one.asked).filter(|_| !unit)
}

/// Between a place that went at `last` and `one`, what the renewals that were
/// out cost the requests that waited for their devices, as far as it is sure:
/// a place that nobody took, and that of `one` if it is an own one that came
/// after.
fn adds_lost(asked: &[Asked], last: Instant, one: &Asked, tie: bool, lost: &mut Lost) {
    let now = one.went.unwrap();
    let place = last + ms(100);
    let renewals = asked.iter().filter(|one| one.kind.is_renewal());
    for renewal in renewals.filter(|renewal| renewal.keeps(last) || renewal.went == Some(last)) {
        let ended = renewal.ended.unwrap_or(now + SECOND);
        let at = if ended <= now { ended } else { now };
        let Some(first) = first_own(asked, renewal.device, at) else {
            continue;
        };
        // Not one that `one` may have taken in the instant that this ended.
        let nobody_took_it = ended < now && place < ended;
        let later = ended > now && !tie && one.kind == Kind::Own && first.asked < one.asked;
        if nobody_took_it || later {
            let to = lost.entry((first.of, first.asked)).or_default();
            to.insert(renewal.went.unwrap());
        }
    }
}

/// How many renewals may have cost `own` a place until `now`: those that were
/// out for long enough.
fn most_lost(asked: &[Asked], own: &Asked, now: Instant) -> usize {
    let there = asked.iter().filter(|one| one.device == own.device);
    let there = there.filter(|one| one.kind.is_renewal());
    let cost = there.filter(|one| {
        let (Some(went), Some(ended)) = (one.went, one.ended) else {
            return false;
        };
        ended <= now && ended >= own.asked && ended >= went + ms(100)
    });
    cost.count()
}

/// On the local network, at one rate: each place went to the one that the
/// rules say. What waited since the same instant only may have come before
/// the choice or after it, so nothing is said of that. It knows none without
/// a turn.
pub(super) fn judge_order(asked: &[Asked], what: &str) -> usize {
    let (mut owed, mut row) = (Count::default(), Count::default());
    // What is owed of the places since the last unit began.
    let mut since = Count::default();
    // The renewals that went in a row, and whether one that is no unit's went
    // since the last place of a unit.
    let (mut renewals, mut between) = (Count::default(), false);
    let mut judged = 0;
    // When anything came or ended.
    let instants = asked.iter().flat_map(|one| {
        let urgent = match one.kind {
            Kind::Renewal(urgent, _) => Some(urgent),
            _ => None,
        };
        [Some(one.asked), one.ended, one.keeps_until(), urgent]
    });
    let instants: HashSet<Instant> = instants.flatten().collect();
    let ended = asked
        .iter()
        .filter_map(|one| Some((one.device, one.ended?)));
    let ended: HashSet<(u32, Instant)> = ended.collect();
    // Of each task what it asked, one after the other; of each device who
    // had it last.
    let mut tasks: BTreeMap<u32, VecDeque<&Asked>> = BTreeMap::new();
    for one in asked {
        tasks.entry(one.of).or_default().push_back(one);
    }
    for all in tasks.values_mut() {
        all.make_contiguous().sort_by_key(|one| one.asked);
    }
    let mut at_device: BTreeMap<u32, &Asked> = BTreeMap::new();
    let mut lost = Lost::new();
    let mut last = None;
    for one in asked {
        let Some(now) = one.went else { break };
        for all in tasks.values_mut() {
            let gone = |one: &&Asked| one.went.or(one.ended).is_some_and(|gone| gone <= now);
            while all.front().is_some_and(gone) {
                all.pop_front();
            }
        }
        let tie = instants.contains(&now);
        let free = |other: &Asked| {
            let there = at_device.get(&other.device);
            there.is_none_or(|there| !there.keeps(now))
        };
        let waiting = || {
            let first = tasks.values().filter_map(|all| all.front().copied());
            first.filter(|other| other.waits(now))
        };
        // Of a device only the first that came waits for a place, and none
        // while a unit might have claimed it.
        let unit_at =
            |device| waiting().any(|other| other.kind == Kind::First && other.device == device);
        let is_other = |kind: Kind| kind == Kind::Own || kind.is_renewal();
        let others = || waiting().filter(|other| is_other(other.kind) && free(other));
        // One at the device of the unit that goes may have been in the queue
        // until that took it over, or not.
        let took = |other: &&Asked| one.kind == Kind::First && other.device == one.device;
        // The next one at a device is in the queue a moment after the one
        // before it was given up, maybe as the place had gone.
        let in_line = |device| !unit_at(device) && !ended.contains(&(device, now));
        // Of its other requests a device's gate is the first one's: that gives
        // it to a renewal until these cost it so many places.
        if let Some(last) = last {
            adds_lost(asked, last, one, tie, &mut lost);
        }
        let own_first = |device| {
            let there = waiting().chain([one]);
            let there = there.filter(|other| other.device == device);
            let own = there.filter(|other| other.kind == Kind::Own);
            own.min_by_key(|other| other.asked)
        };
        let bound = |renewal: &Asked| match renewal.kind.urgent(now) {
            Some(_) => URGENT_COST,
            None => 1,
        };
        let can = |other: &&Asked| {
            let own = own_first(other.device).filter(|_| other.kind.is_renewal());
            own.is_none_or(|own| most_lost(asked, own, now) < bound(other))
        };
        let surely = || others().filter(|other| in_line(other.device) && !took(other));
        let surely = || surely().filter(can);
        // Units get fewer places in a row while an urgent renewal could go.
        let row_of = |urgent| if urgent { 1 } else { ROW };
        let is_urgent = |other: &Asked| other.kind.urgent(now).is_some();
        let row_least = row_of(surely().any(is_urgent));
        let row_most = row_of(others().chain([one]).any(is_urgent));
        // If nobody was in the queue as the place came, nothing is owed since
        // the next one did, maybe in this instant.
        let idle = last.is_some_and(|last| now > last + ms(100));
        let before = |other: &Asked| {
            let there = at_device
                .get(&other.device)
                .map(|there| there.keeps_until());
            other.asked < now && there.is_none_or(|until| until.is_some_and(|until| until < now))
        };
        let own = Some(one).filter(|one| is_other(one.kind));
        if idle || tie && !surely().chain(own).any(before) {
            (owed.least, since.least, row.least) = (0, 0, 0);
        }
        let what = || {
            let before = format!("owed {owed:?}, in a row {row:?}, renewals {renewals:?}");
            format!("{what}: {one:?}, {before}, one between: {between}")
        };
        // Renewals that had their three in a row hold no unit back.
        let goes_on = |other: &Asked| !other.kind.is_renewal() || renewals.most < RENEWALS;
        let holds_back = || surely().find(|other| goes_on(other));
        let is_own = |other: &Asked| is_other(other.kind) && !other.kind.is_renewal();
        let may_hold_back = renewals.least < RENEWALS || others().chain([one]).any(is_own);
        let later = waiting().any(|other| other.kind == Kind::Later);
        // A unit takes a device over from one that waits there, but not twice
        // from the same one: nothing is said of a unit at such a device.
        let own_at = |device| {
            let mut there = waiting().chain([one]);
            there.any(|other| is_other(other.kind) && other.device == device)
        };
        let firsts = || waiting().filter(|other| other.kind == Kind::First && free(other));
        let firsts = || firsts().filter(|other| !own_at(other.device));
        if !tie {
            judged += 1;
            match one.kind {
                Kind::Later => {
                    let full = row.least >= row_least && !between;
                    let other = holds_back().filter(|other| full && other.of != one.of);
                    assert!(other.is_none(), "{}: too many before {other:?}", what());
                }
                Kind::First => {
                    assert!(!later, "{}: a later one waits", what());
                    let other = holds_back().filter(|_| owed.least > 0);
                    assert!(other.is_none(), "{}: {other:?} is owed it", what());
                    let older = firsts().find(|other| other.asked < one.asked);
                    assert!(older.is_none(), "{}: {older:?} came before", what());
                }
                Kind::Turnless => unreachable!("{}", what()),
                Kind::Own | Kind::Watch | Kind::Renewal(..) => {
                    assert!(
                        !later || row.most >= row_most && !between && may_hold_back,
                        "{}: a later one waits",
                        what()
                    );
                    let unit = firsts().next();
                    assert!(
                        unit.is_none() || owed.most > 0 && may_hold_back || later,
                        "{}: {unit:?} waits",
                        what()
                    );
                    let renewal = one.kind.is_renewal();
                    let same = |other: &&Asked| other.kind.is_renewal() == renewal;
                    // Urgent ones first, by their ends, then as they came.
                    let place = |one: &Asked| match one.kind.urgent(now) {
                        Some(ends) => (0, ends),
                        None => (1, one.asked),
                    };
                    let mut like = surely().filter(same);
                    let older = like.find(|other| place(other) < place(one));
                    assert!(older.is_none(), "{}: {older:?} came before", what());
                    let own = own_first(one.device).filter(|_| renewal);
                    let cost = own.and_then(|own| lost.get(&(own.of, own.asked)));
                    let cost = cost.map_or(0, HashSet::len);
                    assert!(cost < bound(one), "{}: {own:?} lost {cost}", what());
                    // Whose turn it is of the two.
                    let other = surely().find(|other| !same(other));
                    let turn = match renewal {
                        true => renewals.least < RENEWALS,
                        false => renewals.most >= RENEWALS,
                    };
                    assert!(turn || other.is_none(), "{}: {other:?} is next", what());
                }
            }
        }
        // What this place adds.
        let could_most = u32::from(tie || others().any(|other| other.of != one.of));
        let could_least = u32::from(!tie && surely().any(|other| other.of != one.of));
        let own_most = tie || others().any(|other| other.of != one.of && is_own(other));
        let own_least = !tie && surely().any(|other| other.of != one.of && is_own(other));
        match one.kind {
            Kind::Renewal(..) => {
                renewals.least += 1;
                renewals.most += 1;
            }
            Kind::Own | Kind::Watch => renewals = Count::default(),
            Kind::Turnless => unreachable!("no load that is judged here has any"),
            // The place after their three, which no other could have had.
            Kind::First | Kind::Later if !own_least && renewals.most >= RENEWALS => {
                if !own_most {
                    let fewer = renewals.least < RENEWALS;
                    renewals.most = if fewer { RENEWALS - 1 } else { 0 };
                }
                renewals.least = 0;
            }
            Kind::First | Kind::Later => {}
        }
        between = is_other(one.kind);
        if one.kind.is_renewal() {
            // Its place counts for nobody.
        } else if is_other(one.kind) {
            for count in [&mut owed, &mut since] {
                count.least = count.least.saturating_sub(1);
                count.most = count.most.saturating_sub(1);
            }
            row = Count::default();
        } else {
            // With no other in the queue nothing is owed any more. One that
            // waits for a device that is out, or that a unit may have
            // claimed, isn't there.
            let none_waits = !waiting().any(|other| is_other(other.kind));
            if one.kind == Kind::First {
                since = Count::default();
            }
            for count in [&mut since, &mut row] {
                count.least += could_least;
                count.most += could_most;
            }
            // The larger one is owed, not both.
            owed.least = owed.least.max(since.least);
            owed.most = owed.most.max(since.most);
            for count in [&mut owed, &mut since, &mut row] {
                if surely().next().is_none() {
                    count.least = 0;
                }
                if none_waits && !tie {
                    count.most = 0;
                }
            }
        }
        last = Some(now);
        at_device.insert(one.device, one);
    }
    judged
}

/// Each renewal that went did so before its subscription's end. How many
/// went, and how many were too late.
pub(super) fn judge_ends(asked: &[Asked], what: &str) -> (usize, usize) {
    let (mut went, mut late) = (0, 0);
    for one in asked {
        let Kind::Renewal(_, ends) = one.kind else {
            continue;
        };
        went += usize::from(one.went.is_some());
        let over = one.ended.is_some_and(|ended| ended >= ends);
        late += usize::from(one.went.is_none() && over);
        assert!(one.went.is_none_or(|went| went < ends), "{what}: {one:?}");
        assert!(one.went.or(one.ended).is_none_or(|end| end <= ends + ms(1)));
    }
    (went, late)
}

/// Nobody waited without an end, however many renewals there are: not the
/// requests of a unit, nor those to a device whose renewals are due. Units of
/// twelve slow requests that follow each other at a device keep its other
/// requests out for up to 69 s without any renewal (seed 198).
pub(super) fn judge_waits(asked: &[Asked], end: Instant, what: &str) {
    for one in asked.iter().filter(|one| !one.kind.is_renewal()) {
        let waited = one.went.or(one.ended).unwrap_or(end) - one.asked;
        assert!(waited < 90 * SECOND, "{what}: {one:?}");
    }
}

/// On `network`, which has a path or a rate of its own, no more than three
/// renewals went in a row while another that is no unit's could have gone.
pub(super) fn judge_turns(asked: &[Asked], network: u16, what: &str) {
    let there: Vec<&Asked> = asked.iter().filter(|one| one.network == network).collect();
    let mut renewals = 0;
    for (i, one) in there.iter().enumerate() {
        let Some(now) = one.went else { break };
        // At the same device something else may be first.
        let clear = |device| {
            let same = there.iter().filter(|other| other.kind != Kind::Turnless);
            let mut same = same.filter(|other| other.device == device);
            same.all(|other| {
                let own = matches!(other.kind, Kind::Own | Kind::Watch);
                let ended = other.keeps_until() == Some(now);
                !ended && !other.keeps(now) && (own || !other.waits(now))
            })
        };
        let other = || {
            let mut others = there[i..].iter();
            others.find(|other| {
                let own = matches!(other.kind, Kind::Own | Kind::Watch);
                own && other.waits(now) && clear(other.device)
            })
        };
        match one.kind {
            Kind::Own | Kind::Watch => renewals = 0,
            // It has no turn on a path, but a place at the rate.
            Kind::Turnless if network == 0 => renewals = 0,
            Kind::Turnless => {}
            // At a rate it had the place after their row, which nobody else
            // could have had. A path is a unit's in its own turn.
            Kind::First | Kind::Later => {
                if network == 0 && renewals >= RENEWALS && other().is_none() {
                    renewals = 0;
                }
            }
            Kind::Renewal(..) => {
                renewals += 1;
                let other = (renewals > RENEWALS).then(other).flatten();
                assert!(other.is_none(), "{what}: {other:?} waits at {one:?}");
            }
        }
    }
}
