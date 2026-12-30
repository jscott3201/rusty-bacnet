//! A check read of a subscribed point (#3137,
//! [`WatchOptions::check_every`](super::super::hub::WatchOptions::check_every)):
//! the value the device holds, set beside what it last reported.
//!
//! Each point keeps a [`Reference`]: the watched property's value as the
//! device last reported it, set by the first read and by every
//! notification and never by a check read, and emptied as each start goes
//! out, so a start whose first read failed leaves nothing for its checks
//! to disagree with until a notification comes, and a notification that
//! comes before the start's end is kept. A check read is judged against
//! it, so values that wander within the increment over several checks
//! never add up to a silence. For a Present_Value of a type that reports
//! by an increment (an analog, integer, loop, pulse converter, lighting
//! output or staging object) the read disagrees when it is further from
//! the reference than the point's own increment, else the object's
//! COV_Increment as the first read had it (when that is a finite value of
//! zero or more), else when it is any other value; a point's own increment
//! weighs any watched value that is a number. Any other value disagrees
//! when it decodes to another value: the same value encoded another way
//! agrees. A number that is not a number (NaN) agrees with another NaN and
//! disagrees with any number.
//!
//! One disagreeing read marks the point suspect; its value is delivered
//! as any check read's is. The point is read again once a poll interval has
//! passed since that read came back, and only a second read that still
//! disagrees, with no notification of the point processed in between, finds
//! the subscription silent. Any notification of the subscription counts,
//! whichever properties it carries: one processed after a read was asked
//! keeps that read from disagreeing, and one processed after the first read
//! clears the suspicion, as does a confirming read that agrees or gives no
//! value.
//!
//! A read that a call asked for ([`Checks::Called`], #3232) and not a check
//! that is due may come soon after the last, or before anything asked for the
//! object's COV_Increment. So it finds no subscription silent: disagreeing
//! while the point is suspect it leaves it so, as one that gives no value
//! does, and the read that confirms goes when it was to. While the increment
//! that weighs it isn't known, it says nothing of the subscription at all
//! ([`Verdict::Unjudged`]): it makes no point suspect, clears no suspicion, and
//! stands for no check that is due later.
//!
//! A notification of the watched property that came while a read was out
//! is newer than the read: the read says nothing then, and leaves the rows
//! it set alone. A read that gives no value of the watched property is
//! only counted.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use bytes::Bytes;
use tokio::time::Instant;

use super::{Shared, release};
use crate::client::batch::When;
use crate::format::{RawRow, decode_all};
use crate::watch::Point;
use crate::watch::sample::Via;

/// The types whose Present_Value is reported by its COV_Increment: those
/// whose object clauses give it one.
const BY_INCREMENT: [ObjectType; 10] = [
    ObjectType::ANALOG_INPUT,
    ObjectType::ANALOG_OUTPUT,
    ObjectType::ANALOG_VALUE,
    ObjectType::LARGE_ANALOG_VALUE,
    ObjectType::INTEGER_VALUE,
    ObjectType::POSITIVE_INTEGER_VALUE,
    ObjectType::LOOP,
    ObjectType::PULSE_CONVERTER,
    ObjectType::LIGHTING_OUTPUT,
    ObjectType::STAGING,
];

/// Whether `point` watches a Present_Value its device reports by an
/// increment.
pub(in crate::watch) fn by_increment(point: &Point) -> bool {
    BY_INCREMENT.contains(&point.object.object_type())
        && point.property() == (PropertyIdentifier::PRESENT_VALUE, None)
}

/// `values` as a number: one REAL, Double, Unsigned or Signed.
fn number(values: &[PropertyValue]) -> Option<f64> {
    match values {
        [PropertyValue::Real(value)] => Some(f64::from(*value)),
        [PropertyValue::Double(value)] => Some(*value),
        #[allow(
            clippy::cast_precision_loss,
            reason = "a difference between two counts this large is past any increment"
        )]
        [PropertyValue::Unsigned(value)] => Some(*value as f64),
        [PropertyValue::Signed(value)] => Some(f64::from(*value)),
        _ => None,
    }
}

/// The object's COV_Increment among a first read's `rows`, if it is a
/// finite value of zero or more: any other says nothing of what the device
/// leaves unreported. Its row is taken out when the hub read it for the
/// checks alone (`hidden`), so neither the rows nor the first sample show
/// it.
pub(in crate::watch) fn take_increment(rows: &mut Vec<RawRow>, hidden: bool) -> Option<f64> {
    let at = rows
        .iter()
        .position(|(p, _)| *p == PropertyIdentifier::COV_INCREMENT)?;
    let raw = rows[at].1.as_deref().ok();
    let increment = raw
        .and_then(decode_all)
        .as_deref()
        .and_then(number)
        .filter(|increment| increment.is_finite() && *increment >= 0.0);
    if hidden {
        drop(rows.remove(at));
    }
    increment
}

/// What a point's check reads are judged against.
#[derive(Debug, Default)]
pub(in crate::watch) struct Reference {
    /// The watched property's value as the device last reported it: by the
    /// first read, then by each notification; never by a check read.
    value: Option<Bytes>,
    /// The object's COV_Increment as the first read had it, if the hub read
    /// it ([`take_increment`]).
    increment: Option<f64>,
    /// A check read disagreed, and no notification of the point was
    /// processed since it was asked: the next read confirms or clears it.
    suspect: bool,
    /// When a notification of the point was last processed, whichever
    /// properties it carried. Kept across starts: a notification of an
    /// earlier subscription still shows that the device notifies.
    heard: Option<Instant>,
    /// Whether a notification came since the start went out: the first,
    /// which a device sends as it takes a subscription, says nothing of
    /// whether it notifies changes.
    greeted: bool,
    /// When a notification after its start's first was last processed:
    /// the device notifies changes. Kept across starts.
    renotified: Option<Instant>,
}

impl Reference {
    /// A first read's `rows`, without those a newer notification set:
    /// its value of the `watched` property is the one reported now, and a
    /// suspicion of the subscription before it is over.
    pub(super) fn first(&mut self, watched: PropertyIdentifier, rows: &[RawRow]) {
        if let Some((_, value)) = rows.iter().find(|(p, _)| *p == watched) {
            self.value = value.as_ref().ok().cloned();
        }
        self.suspect = false;
    }

    /// A start goes out: nothing reported before it stands, and its
    /// subscription has sent nothing yet.
    pub(in crate::watch) fn restart(&mut self) {
        self.value = None;
        self.suspect = false;
        self.greeted = false;
    }

    /// The start ended, its first read having the object's COV_Increment
    /// `increment`, if any.
    pub(in crate::watch) fn measured(&mut self, increment: Option<f64>) {
        self.increment = increment;
    }

    /// Whether the object's COV_Increment isn't known.
    pub(in crate::watch) fn is_unmeasured(&self) -> bool {
        self.increment.is_none()
    }

    /// A read since the start had it, if any, for want of that.
    pub(in crate::watch) fn measures(&mut self, increment: Option<f64>) {
        self.increment = self.increment.or(increment);
    }

    /// A notification of the point was processed, its values `merged`: the
    /// subscription notifies.
    pub(super) fn notified(&mut self, watched: PropertyIdentifier, merged: &[RawRow]) {
        if let Some((_, Ok(value))) = merged.iter().find(|(p, _)| *p == watched) {
            self.value = Some(value.clone());
        }
        self.suspect = false;
        let now = Instant::now();
        self.heard = Some(now);
        if std::mem::replace(&mut self.greeted, true) {
            self.renotified = Some(now);
        }
    }
}

/// Why a check read went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::watch) enum Checks {
    /// It was due.
    Due,
    /// A call asked for it, and none was due.
    Called,
}

/// What a check read found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::watch) enum Verdict {
    /// Nothing against the subscription: the read agreed, gave no value,
    /// or a notification came while it was out.
    Agrees,
    /// The read disagreed, the first to: read again a poll interval later.
    Suspect,
    /// The read, which a call asked for, says nothing of the subscription, a
    /// value or none: what weighs one isn't known. All stays as it was.
    Unjudged,
    /// The point was suspect, and the read, which a call asked for, didn't
    /// clear it: read again when it was to be.
    Still,
    /// The read that followed a disagreeing one disagreed too, with no
    /// notification processed since the first was asked.
    Silent,
}

impl Shared {
    /// Whether a check read disagreed, and its confirming read is due.
    pub(in crate::watch) fn suspect(&self) -> bool {
        self.lock().reference.suspect
    }

    /// Whether a notification of the point after its start's first was
    /// processed after `at`: the device notified a change since.
    pub(in crate::watch) fn renotified_since(&self, at: Instant) -> bool {
        let renotified = self.lock().reference.renotified;
        renotified.is_some_and(|renotified| renotified > at)
    }

    /// Fold a check read asked at `asked`, as `checks` says: its rows, which
    /// `came` then, or `None` when it gave none. What it found of the subscription.
    pub(in crate::watch) fn check(
        &self,
        seq: &AtomicU64,
        read: Option<Vec<RawRow>>,
        (checks, asked): (Checks, Instant),
        came: When,
    ) -> Verdict {
        let watched = self.point.property().0;
        let mut guard = self.lock();
        if guard.ended() {
            return Verdict::Agrees;
        }
        let state = &mut *guard;
        let weighed = self.increment.is_some()
            || !by_increment(&self.point)
            || !state.reference.is_unmeasured();
        let unjudged = checks == Checks::Called && !weighed;
        let value = read
            .as_deref()
            .and_then(|rows| rows.iter().find(|(p, _)| *p == watched))
            .and_then(|(_, value)| value.as_ref().ok())
            .cloned();
        let (Some(rows), Some(value)) = (read, value) else {
            state.snapshot.check_failures += 1;
            let still = state.reference.suspect && checks == Checks::Called;
            state.reference.suspect = still;
            self.changed(state, seq, Duration::ZERO);
            release(guard);
            return match still {
                _ if unjudged => Verdict::Unjudged,
                true => Verdict::Still,
                false => Verdict::Agrees,
            };
        };
        let newer = |property: &PropertyIdentifier| {
            state.notified.get(property).is_some_and(|at| *at >= asked)
        };
        if newer(&watched) {
            return match unjudged {
                true => Verdict::Unjudged,
                false => Verdict::Agrees,
            };
        }
        let kept: Vec<RawRow> = rows.iter().filter(|(p, _)| !newer(p)).cloned().collect();
        let reference = &state.reference;
        // The subscription notified while the read was out.
        let heard = reference.heard.is_some_and(|at| at >= asked);
        let differs = !heard
            && reference
                .value
                .as_deref()
                .is_some_and(|held| self.differs(held, &value, reference.increment));
        let verdict = match (differs, reference.suspect) {
            _ if unjudged => Verdict::Unjudged,
            (false, _) => Verdict::Agrees,
            (true, true) if checks == Checks::Called => Verdict::Still,
            (true, true) => Verdict::Silent,
            (true, false) => Verdict::Suspect,
        };
        state.reference.suspect = match verdict {
            Verdict::Unjudged => reference.suspect,
            Verdict::Suspect | Verdict::Still => true,
            Verdict::Agrees | Verdict::Silent => false,
        };
        state.answered(&kept);
        state.updated(came);
        state.snapshot.via = Some(Via::Check);
        state.snapshot.checks += 1;
        state.snapshot.silences += u64::from(verdict == Verdict::Silent);
        state.failure = None;
        self.changed(state, seq, Duration::ZERO);
        release(guard);
        self.sample_of(Ok(rows), Via::Check, came);
        verdict
    }

    /// Whether the value `read` is further from the value `held` than the
    /// subscription leaves unreported, `device` the object's COV_Increment
    /// as the first read had it. Equal values never are.
    fn differs(&self, held: &[u8], read: &[u8], device: Option<f64>) -> bool {
        if held == read {
            return false;
        }
        let (held, read) = (decode_all(held), decode_all(read));
        if held.is_some() && held == read {
            // One value, encoded another way.
            return false;
        }
        let increment = self
            .increment
            .map(f64::from)
            .or(device.filter(|_| by_increment(&self.point)));
        let (held, read) = (
            held.as_deref().and_then(number),
            read.as_deref().and_then(number),
        );
        match (increment, held, read) {
            // A sensor back from NaN, or gone to it, is a change.
            (_, Some(held), Some(read)) if held.is_nan() || read.is_nan() => {
                held.is_nan() != read.is_nan()
            }
            (Some(increment), Some(held), Some(read)) => (held - read).abs() > increment,
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests;
