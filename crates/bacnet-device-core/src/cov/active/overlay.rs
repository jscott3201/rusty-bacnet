//! [`ActiveCovOverlay`]: a read overlay that answers the local Device's
//! Active_COV_Subscriptions and Active_COV_Multiple_Subscriptions from a
//! [`CovTable`], and serves everything else as stored (Clause 12.11).

use alloc::borrow::Cow;
use alloc::sync::Arc;

use bacnet_objects::audit::AuditReporterObject;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::file::{FileConfiguration, FileStorage};
use bacnet_objects::host::{
    AuditLogForwarding, AuditPolicy, CalendarState, CommandRunner, EnrollmentEval,
};
use bacnet_objects::property_metadata::{PropertyMetadata, has_property};
use bacnet_objects::traits::{AuditLog, BACnetObject, CovReporting, EventReporting, LogBuffer};
use bacnet_time::Instant;
use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier as P};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use super::{ActiveCovMultipleSubscriptions, ActiveCovSubscriptions};
use crate::cov::CovTable;
use crate::read::ReadOverlay;

/// The local Device's two subscription lists, read live from `table` at one
/// instant, for any read that takes a [`ReadOverlay`]
/// (`Responder::read`, the read plans).
///
/// A list is projected only when a read asks for it, against the database
/// the read runs on: an entry whose object is gone is left out, and each
/// numeric entry names the increment in use, as the server's lists do. The
/// Device answers for both only while its Property_List names them;
/// every other object, and every other property, is served as stored.
///
/// `MULTIPLE` false leaves Active_COV_Multiple_Subscriptions to the stored
/// Device, for a host whose table can hold no COV-multiple reference (the
/// `Reporter`, until #2320): its list from the table would be the Device's
/// own empty one, and the image then links neither that projection nor its
/// encoder.
#[derive(Clone, Copy)]
pub struct ActiveCovOverlay<'a, const MULTIPLE: bool = true> {
    table: &'a CovTable,
    db: &'a ObjectDatabase,
    device: ObjectIdentifier,
    now: Instant,
}

impl<'a, const MULTIPLE: bool> ActiveCovOverlay<'a, MULTIPLE> {
    /// The lists of `device` in `table`, as of `now`, projected against
    /// `db`.
    pub fn new(
        table: &'a CovTable,
        db: &'a ObjectDatabase,
        device: ObjectIdentifier,
        now: Instant,
    ) -> Self {
        Self {
            table,
            db,
            device,
            now,
        }
    }

    /// The live value of `property` of the local Device, if it is one of
    /// the two lists.
    fn list(&self, property: P) -> Option<PropertyValue> {
        match property {
            P::ACTIVE_COV_SUBSCRIPTIONS => ActiveCovSubscriptions::project(
                self.db,
                self.device,
                self.table.active_cov_entries(self.now),
            )
            .resolve(self.device, property),
            P::ACTIVE_COV_MULTIPLE_SUBSCRIPTIONS if MULTIPLE => {
                ActiveCovMultipleSubscriptions::project(
                    self.db,
                    self.device,
                    self.table.active_cov_multiple_entries(self.now),
                )
                .resolve(self.device, property)
            }
            _ => None,
        }
    }
}

impl<'a, const MULTIPLE: bool> ReadOverlay for ActiveCovOverlay<'a, MULTIPLE> {
    type View<'v>
        = ActiveCovView<'v, MULTIPLE>
    where
        Self: 'v;

    fn view<'v>(&'v self, stored: &'v dyn BACnetObject) -> Option<ActiveCovView<'v, MULTIPLE>> {
        (stored.object_identifier() == self.device).then_some(ActiveCovView {
            stored,
            overlay: *self,
        })
    }
}

/// The local Device as an [`ActiveCovOverlay`] serves it.
pub struct ActiveCovView<'a, const MULTIPLE: bool = true> {
    stored: &'a dyn BACnetObject,
    overlay: ActiveCovOverlay<'a, MULTIPLE>,
}

impl<const MULTIPLE: bool> BACnetObject for ActiveCovView<'_, MULTIPLE> {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.stored.object_identifier()
    }
    fn object_name(&self) -> &str {
        self.stored.object_name()
    }
    fn read_property(&self, property: P, index: Option<u32>) -> Result<PropertyValue, Error> {
        // A list takes no index; the stored Device refuses one as it does.
        if index.is_none()
            && (property == P::ACTIVE_COV_SUBSCRIPTIONS
                || MULTIPLE && property == P::ACTIVE_COV_MULTIPLE_SUBSCRIPTIONS)
            && has_property(&self.stored.property_metadata(), property)
            && let Some(live) = self.overlay.list(property)
        {
            return Ok(live);
        }
        self.stored.read_property(property, index)
    }
    fn write_property(
        &mut self,
        _: P,
        _: Option<u32>,
        _: PropertyValue,
        _: Option<u8>,
    ) -> Result<(), Error> {
        Err(Error::protocol(
            ErrorClass::PROPERTY,
            ErrorCode::WRITE_ACCESS_DENIED,
        ))
    }
    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        self.stored.property_metadata()
    }
    // Every other read-only query is the stored object's own answer, as the
    // server's Device view forwards them; the view serves reads only.
    // `tell_claim` keeps its default: the view borrows the stored object and
    // the database for one read, so it is never a `'static` object an
    // `ObjectDatabase::add` could take, and is never told a claim.
    fn check_claim(
        &self,
        claimed: bacnet_types::protocol_revision::ProtocolRevision,
    ) -> Result<(), bacnet_types::protocol_revision::RevisionError> {
        self.stored.check_claim(claimed)
    }
    fn audit_policy(&self) -> Option<&dyn AuditPolicy> {
        self.stored.audit_policy()
    }
    fn audit_reporter(&self) -> Option<&AuditReporterObject> {
        self.stored.audit_reporter()
    }
    fn command_runner(&self) -> Option<&dyn CommandRunner> {
        self.stored.command_runner()
    }
    fn event_reporting(&self) -> Option<&dyn EventReporting> {
        self.stored.event_reporting()
    }
    fn enrollment_eval(&self) -> Option<&dyn EnrollmentEval> {
        self.stored.enrollment_eval()
    }
    fn cov(&self) -> Option<&dyn CovReporting> {
        self.stored.cov()
    }
    fn calendar_state(&self) -> Option<&dyn CalendarState> {
        self.stored.calendar_state()
    }
    fn audit_log(&self) -> Option<&dyn AuditLog> {
        self.stored.audit_log()
    }
    fn audit_log_forwarding(&self) -> Option<Arc<AuditLogForwarding>> {
        self.stored.audit_log_forwarding()
    }
    fn file_configuration(&self) -> Option<&dyn FileConfiguration> {
        self.stored.file_configuration()
    }
    fn file_storage(&self) -> Option<&dyn FileStorage> {
        self.stored.file_storage()
    }
    fn log_buffer(&self) -> Option<&dyn LogBuffer> {
        self.stored.log_buffer()
    }
}
