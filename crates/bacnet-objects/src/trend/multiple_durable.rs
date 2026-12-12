//! A Trend Log Multiple kept in storage (#1541); see
//! [`crate::log_persistence`].

use crate::prelude::*;
use alloc::sync::Arc;

use bacnet_types::constructed::BACnetLogMultipleRecord;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::{Date, Time};

use super::TrendLogMultipleObject;
use crate::log_buffer::LogRecordBuffer;
use crate::log_persistence::store::{DurableLog, LogState, LogStore, impl_durable_log, staging};
use crate::log_persistence::{LogCommitCadence, LogReportingSettings, LogStorage};
use crate::log_reporting::BufferReadyReporting;
use crate::trend::CovSettings;

impl TrendLogMultipleObject {
    /// Open a Trend Log Multiple kept in `storage`, or start one there
    /// when it holds none yet, as
    /// [`TrendLogObject::with_storage`](crate::trend::TrendLogObject::with_storage)
    /// does. Its snapshot holds the whole Log_DeviceObjectProperty array, up
    /// to [`MAX_LOG_DEVICE_OBJECT_PROPERTIES`](crate::trend::MAX_LOG_DEVICE_OBJECT_PROPERTIES)
    /// references, its Logging_Type is POLLED or TRIGGERED, and it keeps no
    /// COV settings, which a Trend Log Multiple doesn't have (Table 12-35).
    pub fn with_storage(
        instance: u32,
        name: impl Into<String>,
        buffer_size: u32,
        storage: Arc<dyn LogStorage>,
    ) -> Result<Self, Error> {
        let mut log = Self::new(instance, name, buffer_size)?;
        let (opening, loaded) = LogStore::open(log.oid, buffer_size, storage, &log.log_state())?;
        if let Some(mut snapshot) = loaded {
            log.lifecycle().reopen(&mut snapshot)?;
            if let Some(acquisition) = snapshot.acquisition {
                log.acquisition.restore(acquisition);
            }
            log.log_device_object_property = snapshot.log_device_object_property;
            staging::restore(&mut log, &snapshot.reporting);
        }
        let state = log.log_state();
        let store = opening.finish(&state, log.durable_parts().1)?;
        log.store = Some(store);
        Ok(log)
    }

    /// Whether the log came back from a snapshot its storage held, rather
    /// than starting empty. Always false without storage.
    pub fn reopened(&self) -> bool {
        self.store.as_ref().is_some_and(LogStore::is_reopened)
    }

    /// When the log synchronizes its journal; `None` without storage.
    pub fn commit_cadence(&self) -> Option<LogCommitCadence> {
        self.store.as_ref().map(LogStore::cadence)
    }

    /// Set when the log synchronizes its journal. Refused with
    /// [`Error::InvalidConfig`] on a log without storage, and on one that
    /// has let go of its storage (as at the server's stop), where the
    /// setting would have no effect.
    pub fn set_commit_cadence(&mut self, cadence: LogCommitCadence) -> Result<(), Error> {
        let store = self.store.as_mut().ok_or(Error::invalid_config(
            "a log without storage has no commit cadence to set",
        ))?;
        if store.is_released() {
            return Err(Error::invalid_config(
                "a log that has let go of its storage has no commit cadence to set",
            ));
        }
        store.set_cadence(cadence);
        Ok(())
    }

    /// The generation of the newest image storage holds, as
    /// [`TrendLogObject::storage_generation`](crate::trend::TrendLogObject::storage_generation)
    /// gives it.
    pub fn storage_generation(&self) -> Option<u64> {
        self.store.as_ref().map(LogStore::generation)
    }

    /// The reporting settings storage keeps because a write set them, now
    /// or before a restart, as
    /// [`TrendLogObject::written_reporting`](crate::trend::TrendLogObject::written_reporting)
    /// gives them (#1952).
    pub fn written_reporting(&self) -> LogReportingSettings {
        staging::written(self)
    }

    /// Drop every reporting setting a write saved, so the setters apply
    /// again, as
    /// [`TrendLogObject::clear_written_reporting`](crate::trend::TrendLogObject::clear_written_reporting)
    /// does (#1952).
    pub fn clear_written_reporting(&mut self) -> Result<(), Error> {
        staging::clear(self)
    }

    /// Whether a setter of `property` leaves it alone, as a write set it.
    pub(super) fn kept_over_setter(&self, property: PropertyIdentifier) -> bool {
        let kept = staging::kept_over_setter(self, property);
        if kept {
            log_debug!(log = %self.oid, ?property, "A written reporting setting kept over a setter");
        }
        kept
    }
}

impl DurableLog for TrendLogMultipleObject {
    type Record = BACnetLogMultipleRecord;

    fn log_state(&self) -> LogState {
        LogState::of(
            &self.log_buffer,
            self.log_enable,
            self.stop_when_full,
            &self.window,
            &self.reporting,
        )
        .trend(
            self.acquisition.settings(),
            self.log_device_object_property.clone(),
        )
    }

    fn store(&self) -> Option<&LogStore<BACnetLogMultipleRecord>> {
        self.store.as_ref()
    }

    fn reporting(&self) -> (&BufferReadyReporting, Option<&CovSettings>) {
        (&self.reporting, None)
    }

    fn reporting_mut(&mut self) -> (&mut BufferReadyReporting, Option<&mut CovSettings>) {
        (&mut self.reporting, None)
    }

    fn description_mut(&mut self) -> &mut String {
        &mut self.description
    }

    fn durable_parts(
        &mut self,
    ) -> (
        Option<&mut LogStore<BACnetLogMultipleRecord>>,
        &LogRecordBuffer<BACnetLogMultipleRecord>,
    ) {
        (self.store.as_mut(), &self.log_buffer)
    }

    fn record_owed_interruption(&mut self, fallback: Option<(Date, Time)>) -> bool {
        self.lifecycle().record_interruption_now(fallback)
    }
}

impl_durable_log!(TrendLogMultipleObject);
