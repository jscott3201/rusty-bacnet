//! Shared database-local timestamp ordering authority.
use alloc::sync::Arc;

use super::ObjectDatabase;
use crate::host::EventNumbers;
use crate::sync::Mutex;

/// One database's clockless timestamp source, also borrowed by its Device sink.
#[derive(Default)]
pub struct EventSequence(Mutex<u16>);

impl EventSequence {
    /// Serialize preparation and commit without consuming on an error. The
    /// closure must not reenter this authority or invoke arbitrary user code.
    pub fn transaction<R, E>(
        &self,
        prepare_commit: impl FnOnce(u16) -> Result<R, E>,
    ) -> Result<R, E> {
        let mut number = self.0.lock();
        let value = prepare_commit(*number)?;
        *number = number.wrapping_add(1);
        Ok(value)
    }
    /// Reserve a bounded aggregate's consecutive timestamps, committing none on error.
    pub fn transaction_many<R, E>(
        &self,
        count: u16,
        prepare_commit: impl FnOnce(u16) -> Result<R, E>,
    ) -> Result<R, E> {
        let mut number = self.0.lock();
        let result = prepare_commit(*number)?;
        *number = number.wrapping_add(count);
        Ok(result)
    }
    fn current(&self) -> u16 {
        *self.0.lock()
    }
    fn confirm(&self, expected: u16) -> bool {
        let mut number = self.0.lock();
        if *number != expected {
            return false;
        }
        *number = number.wrapping_add(1);
        true
    }
}

/// A non-consuming reservation of the database-local event sequence source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventSequenceReservation {
    number: u16,
}

impl EventSequenceReservation {
    /// The sequence number selected by this reservation.
    pub fn number(self) -> u16 {
        self.number
    }
}

impl EventNumbers for ObjectDatabase {
    fn event_sequence(&self) -> Arc<EventSequence> {
        Arc::clone(&self.event_sequence)
    }

    fn next_event_sequence_number(&mut self) -> u16 {
        let reservation = self.reserve_event_sequence_number();
        let number = reservation.number();
        let confirmed = self.confirm_event_sequence_number(reservation);
        debug_assert!(
            confirmed,
            "a reservation cannot become stale without mutation"
        );
        number
    }

    fn reserve_event_sequence_number(&self) -> EventSequenceReservation {
        EventSequenceReservation {
            number: self.event_sequence.current(),
        }
    }

    fn confirm_event_sequence_number(&mut self, reservation: EventSequenceReservation) -> bool {
        self.event_sequence.confirm(reservation.number)
    }
}
