//! When the device's Time_Of_Device_Restart is read alone (#3233): for a cue,
//! which says that the device may have restarted, or that one more reading is
//! needed.
//!
//! | The cue | The read |
//! |---|---|
//! | an I-Am, or a restart notification | goes after a part of [`SPREAD`] set by the address and the hub, so devices answering one Who-Is are asked one after another |
//! | another time than the last, whatever found it | a wait later: that reading says whether the time stands |
//! | a call for a read of points, where the poll that served it couldn't ask for the time | at once |
//! | the same, where the poll did and nothing came of that | a wait later |
//! | the read at the first subscription, or after the first poll, lost | a wait later |
//! | the device named itself another than the one just read | at once |
//!
//! **One cue waits**, and what comes meanwhile shares its read. It goes at the
//! pace of [`Pace`]: a minute after the last, and twice as long each time, up
//! to a lifetime. The wait starts from the first again after another time, and
//! as the device answers again after a silence. The read at the first
//! subscription goes at once and starts no wait, nor does the one after the
//! first poll.
//!
//! **A poll does as well** if it is due within [`SOON`] and will ask for the
//! time, as far as the hub knows by then: then none goes alone. No poll asks
//! for it whose first point is read property by property, as what only rides in
//! a request has none to ride in. A cue is served by an answer to a request
//! that went after it came. Lost or unclear, the cue stays for the next.
//!
//! **While the time is left out** ([`asked`](super::asked)) no cue has it read,
//! and the hourly read serves it. Set aside, or lost in a poll that counts as a
//! read alone, it is read for one. An instance that no answer named, and that
//! has no such property, is read for none for an hour.
//!
//! **A silent device** is read for a cue all the same, as its answer ends the
//! silence. A point's instance has its proof for that
//! ([`exact`](super::super::exact)). Unanswered, the cue stays, but nothing
//! goes for it until another comes, or the device has answered something.

use std::hash::{Hash, Hasher};
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::super::ToldBy;
use super::super::identity::Check;
use super::super::pace::Pace;
use super::super::{Device, Mode, Op, Row};
use crate::device::DeviceAddress;

/// The longest a restart check waits after an announcement: a part of it
/// set by the device's address and the hub.
const SPREAD: Duration = Duration::from_secs(10);

/// A poll that asks for the time is waited for so long, and no longer.
const SOON: Duration = Duration::from_secs(60);

/// What waits for a reading of the time.
#[derive(Debug)]
struct Cue {
    /// What made the hub look.
    told_by: ToldBy,
    /// The end of its spread.
    due: Instant,
    /// The request that is out, or queued, went after it.
    asked: bool,
    /// One for it went to a silent device, which didn't answer.
    unheard: bool,
}

/// The cue that waits, and the pace of the reads.
#[derive(Debug, Default)]
pub(super) struct Cues {
    cue: Option<Cue>,
    pace: Pace,
    /// A read alone for one is queued or running.
    reading: bool,
}

impl Cues {
    /// What is left of them when the points are given up, and what waits for
    /// the device is dropped if `dropped`.
    pub(super) fn given_up(&self, dropped: bool) -> Self {
        Self {
            reading: self.reading && !dropped,
            ..Self::default()
        }
    }

    /// Something said that the device may have restarted: a read may go from
    /// `due` on. What others said is named before the hub's own cue.
    fn heard(&mut self, told_by: ToldBy, due: Instant) {
        let Some(cue) = &mut self.cue else {
            let (asked, unheard) = (false, false);
            self.cue = Some(Cue {
                told_by,
                due,
                asked,
                unheard,
            });
            return;
        };
        if cue.told_by == ToldBy::Poll {
            cue.told_by = told_by;
        }
        if cue.asked || cue.unheard {
            (cue.due, cue.asked, cue.unheard) = (due, false, false);
        }
    }

    /// A cue of the hub's own.
    pub(super) fn own(&mut self) {
        self.heard(ToldBy::Poll, Instant::now());
    }

    /// The poll that ended was for a call: a cue that it was to serve. One
    /// that waits already does for the call, also if it came since the poll
    /// went.
    pub(super) fn called(&mut self) {
        if self.cue.is_none() {
            self.own();
            self.asked();
        }
    }

    /// The time is another: the wait starts from the first again, and the
    /// time is read once more when that is over.
    pub(super) fn changed(&mut self, now: Instant, cap: Duration) {
        self.pace = Pace::default();
        self.pace.spend(now, cap);
        self.own();
    }

    /// A request that asks for the time goes.
    pub(super) fn asked(&mut self) {
        if let Some(cue) = &mut self.cue {
            cue.asked = true;
        }
    }

    /// It was answered.
    pub(super) fn served(&mut self) {
        self.cue.take_if(|cue| cue.asked);
    }

    /// It didn't ask for the time after all.
    pub(super) fn unasked(&mut self) {
        if let Some(cue) = &mut self.cue {
            cue.asked = false;
        }
    }

    /// Nothing that counts came of it by `now`, the device being silent if
    /// `silent`: the next goes when the wait is over, which is `cap` at most.
    pub(super) fn lost(&mut self, now: Instant, cap: Duration, silent: bool) {
        if let Some(cue) = &mut self.cue {
            cue.unheard |= silent && cue.asked;
            cue.asked = false;
            if self.pace.ready(now) {
                self.pace.spend(now, cap);
            }
        }
    }

    /// The silent device answered something.
    pub(super) fn answers_again(&mut self) {
        if let Some(cue) = &mut self.cue {
            cue.unheard = false;
            self.pace = Pace::default();
        }
    }

    /// Whether any waits.
    pub(super) fn any(&self) -> bool {
        self.cue.is_some()
    }

    /// Whether one may have the time read alone at `now`.
    fn may_go(&self, now: Instant) -> bool {
        let goes = |cue: &Cue| cue.due <= now && !cue.asked && !cue.unheard;
        self.cue.as_ref().is_some_and(goes) && self.pace.ready(now) && !self.reading
    }

    /// The read alone came back.
    pub(super) fn read(&mut self) {
        self.reading = false;
    }
}

/// The part of [`SPREAD`] the device at `address` waits in the hub whose
/// process identifiers start at `hub`.
fn spread(address: &DeviceAddress, hub: u32) -> Duration {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (address, hub).hash(&mut hasher);
    SPREAD.mul_f64((hasher.finish() % 1000) as f64 / 1000.0)
}

impl<T: TransportPort + 'static> Device<T> {
    /// Read the time as the first point is subscribed.
    pub(super) fn learn_time(&mut self) {
        self.restarts.cues.own();
        self.read_time_alone();
    }

    /// Device `instance` at the address may have restarted, by `told_by`: read
    /// its restart time within the spread, if it is the points' device. For
    /// one known by its proof that goes in place of the read while it is
    /// silent.
    pub(in crate::watch::device) fn restart_cue(&mut self, instance: u32, told_by: ToldBy) {
        if self.watched() != Some(instance) {
            return;
        }
        let hub = self.inner.registry.process_base;
        let due = Instant::now() + spread(&self.address, hub);
        let proves = self.exact.is_some() && self.line.is_silent();
        let cues = &mut self.restarts.cues;
        cues.heard(told_by, due);
        if let Some(cue) = cues.cue.as_mut().filter(|_| proves) {
            cue.unheard = true;
        }
    }

    /// Every tick: read the time alone for a cue whose turn it is, unless a
    /// poll asks for it soon.
    pub(super) fn cue_due(&mut self, now: Instant) {
        let restarts = &self.restarts;
        let goes = restarts.cues.may_go(now) && restarts.answers.serve_cues();
        let has = |instance| restarts.answers.may_have(instance);
        if goes && self.watched().is_some_and(has) && !self.asks_time_soon(now) {
            let cap = self.lifetime();
            self.restarts.cues.pace.spend(now, cap);
            self.read_time_alone();
        }
    }

    /// Whether a poll that will ask for the time is due within [`SOON`] of
    /// `now`.
    fn asks_time_soon(&self, now: Instant) -> bool {
        let next = || self.next_poll(now).filter(|next| *next <= now + SOON);
        !self.line.is_silent()
            && self.asks_time()
            && self.polls_name_device()
            && next().is_some_and(|next| self.takes_riders(next))
    }

    /// Whether a poll is due within [`SOON`] of `now` that goes without a
    /// call.
    pub(super) fn polls_soon(&self, now: Instant) -> bool {
        let by = now + SOON;
        let own = |row: &Row| match row.mode {
            Mode::Polled => true,
            Mode::Cov(..) => row.cut_off() || self.check_due(row).is_some_and(|due| due <= by),
            _ => false,
        };
        let mut joining = self.rows.values().filter(|row| row.alone.joins());
        joining.any(own) && self.poll_next(now).is_none_or(|next| next <= by)
    }

    /// Queue a read of the points' device's time for the cue that waits,
    /// unless one is under way.
    fn read_time_alone(&mut self) {
        let instance = self.watched();
        let cues = &mut self.restarts.cues;
        let (Some(instance), Some(cue), false) = (instance, &mut cues.cue, cues.reading) else {
            return;
        };
        (cue.asked, cues.reading) = (true, true);
        let told_by = cue.told_by;
        let check = Check::RestartTime { instance, told_by };
        self.ops.push_back(Op::Check(check));
    }
}
