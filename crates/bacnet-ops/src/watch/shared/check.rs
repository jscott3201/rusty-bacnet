//! A check read of a subscribed point (#3137,
//! [`WatchOptions::check_every`](super::super::hub::WatchOptions::check_every)):
//! the value the device holds, set beside what its notifications said.
//!
//! The read is folded in as any read is, its update via [`Via::Check`] with
//! the time moved on. It says the subscription is silent when its value of
//! the watched property is further from the value held than the
//! subscription lets the device leave unreported. For a Present_Value of a
//! type that reports by an increment (an analog, integer, loop, pulse
//! converter, lighting output or staging object) that is the point's own
//! increment, else the object's COV_Increment as the first read had it,
//! else any change; for any other value, a binary or multi-state one
//! included, any change.
//!
//! A notification that came while the read was out is newer than the
//! read, and word that the subscription still notifies: the read says
//! nothing then, and leaves the rows it set alone. A read that gives no
//! value of the watched property is only counted.

use std::sync::atomic::AtomicU64;
use std::time::{Duration, SystemTime};

use bacnet_encoding::primitives::decode_application_value;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use tokio::time::Instant;

use super::{Shared, fold, release};
use crate::format::RawRow;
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

/// `raw` as a number: an application-tagged REAL, Double, Unsigned or
/// Signed.
fn number(raw: &[u8]) -> Option<f64> {
    match decode_application_value(raw, 0) {
        Ok((PropertyValue::Real(value), _)) => Some(f64::from(value)),
        Ok((PropertyValue::Double(value), _)) => Some(value),
        #[allow(
            clippy::cast_precision_loss,
            reason = "a difference between two counts this large is past any increment"
        )]
        Ok((PropertyValue::Unsigned(value), _)) => Some(value as f64),
        Ok((PropertyValue::Signed(value), _)) => Some(f64::from(value)),
        _ => None,
    }
}

impl Shared {
    /// Fold a check read asked at `asked`: its rows, or `None` when it gave
    /// none. Whether it found the subscription silent.
    pub(in crate::watch) fn check(
        &self,
        seq: &AtomicU64,
        read: Option<Vec<RawRow>>,
        asked: Instant,
    ) -> bool {
        let watched = self.point.property().0;
        let mut guard = self.lock();
        if guard.ended() {
            return false;
        }
        let state = &mut *guard;
        let value = read
            .as_deref()
            .and_then(|rows| rows.iter().find(|(p, _)| *p == watched))
            .and_then(|(_, value)| value.as_ref().ok())
            .cloned();
        let (Some(rows), Some(value)) = (read, value) else {
            state.snapshot.check_failures += 1;
            self.changed(state, seq, Duration::ZERO);
            release(guard);
            return false;
        };
        let newer = |property: &PropertyIdentifier| {
            state.notified.get(property).is_some_and(|at| *at >= asked)
        };
        if newer(&watched) {
            return false;
        }
        let kept: Vec<RawRow> = rows.iter().filter(|(p, _)| !newer(p)).cloned().collect();
        let held = state.snapshot.rows.iter().find(|(p, _)| *p == watched);
        let silent = match held {
            Some((_, Ok(held))) => self.differs(&state.snapshot.rows, held, &value),
            // Nothing held to tell the read from.
            _ => false,
        };
        fold(&mut state.snapshot.rows, &kept);
        state.snapshot.updated = Some(Instant::now());
        state.wall = Some(SystemTime::now());
        state.snapshot.via = Some(Via::Check);
        state.snapshot.checks += 1;
        state.snapshot.silences += u64::from(silent);
        state.failure = None;
        self.changed(state, seq, Duration::ZERO);
        release(guard);
        self.sample(Ok(rows), Via::Check);
        silent
    }

    /// Whether the value `read` is further from the value `held` than the
    /// subscription leaves unreported, `rows` holding the object's
    /// COV_Increment if it was read.
    fn differs(&self, rows: &[RawRow], held: &[u8], read: &[u8]) -> bool {
        if !by_increment(&self.point) {
            return held != read;
        }
        let (Some(held_number), Some(read_number)) = (number(held), number(read)) else {
            return held != read;
        };
        let device = || {
            let (_, raw) = rows
                .iter()
                .find(|(p, _)| *p == PropertyIdentifier::COV_INCREMENT)?;
            raw.as_deref().ok().and_then(number)
        };
        match self.increment.map(f64::from).or_else(device) {
            Some(increment) => (held_number - read_number).abs() > increment,
            None => held != read,
        }
    }
}
