//! Object-owned configuration snapshots and the active target mutation boundary.
use super::*;
use crate::clock::ClockFrame;
use crate::host::{AuditReporterRuntime, AuditReporterState, AuditStatusUpdates, AuditWriteSource};

/// One coherent Reporter property snapshot. Runtime readers never mutate it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditReporterConfiguration {
    /// Description.
    pub description: String,
    /// Audit_Level, never DEFAULT.
    pub audit_level: AuditLevel,
    /// Auditable_Operations.
    pub auditable_operations: AuditOperationFlags,
    /// Issue_Confirmed_Notifications.
    pub confirmed: bool,
    /// Monitored_Objects: `None` without the property, which monitors every
    /// object.
    pub monitored_objects: Option<Vec<BACnetObjectSelector>>,
    /// Audit_Priority_Filter.
    pub audit_priority_filter: BACnetPriorityFilter,
    /// Maximum_Send_Delay: `None` without it and Send_Now.
    pub maximum_send_delay: Option<AuditSendDelay>,
}
impl Default for AuditReporterConfiguration {
    fn default() -> Self {
        Self {
            description: String::new(),
            audit_level: AuditLevel::NONE,
            auditable_operations: AuditOperationFlags::empty(),
            confirmed: false,
            monitored_objects: None,
            audit_priority_filter: BACnetPriorityFilter::all(),
            maximum_send_delay: None,
        }
    }
}
impl AuditReporterConfiguration {
    /// Whether the Reporter reports anything (its level isn't NONE).
    pub fn enabled(&self) -> bool {
        self.audit_level != AuditLevel::NONE
    }
    /// Nominal membership, independent of operation/value filters or self fallback.
    pub fn monitors(&self, target: ObjectIdentifier) -> bool {
        self.monitored_objects.as_ref().is_none_or(|selectors| {
            selectors.iter().any(|s| match s {
                BACnetObjectSelector::None => false,
                BACnetObjectSelector::Object(oid) => *oid == target,
                BACnetObjectSelector::ObjectType(kind) => *kind == target.object_type(),
            })
        })
    }
    /// Whether it monitors an object of type `kind` yet to be named, which
    /// only a selector of that type, or none at all, does.
    pub fn monitors_unassigned(&self, kind: ObjectType) -> bool {
        self.monitored_objects.as_ref().is_none_or(|selectors| {
            selectors.iter().any(
                |s| matches!(s, BACnetObjectSelector::ObjectType(selected) if *selected == kind),
            )
        })
    }
    /// The value `property` reads as: `None` for one this doesn't hold, or
    /// that the Reporter doesn't have.
    pub fn property(&self, property: PropertyIdentifier) -> Option<PropertyValue> {
        let bits = |(unused_bits, data)| PropertyValue::BitString { unused_bits, data };
        match property {
            PropertyIdentifier::DESCRIPTION => {
                Some(PropertyValue::CharacterString(self.description.clone()))
            }
            PropertyIdentifier::AUDIT_LEVEL => {
                Some(PropertyValue::Enumerated(self.audit_level.to_raw()))
            }
            PropertyIdentifier::AUDITABLE_OPERATIONS => {
                Some(bits(self.auditable_operations.to_bacnet()))
            }
            PropertyIdentifier::ISSUE_CONFIRMED_NOTIFICATIONS => {
                Some(PropertyValue::Boolean(self.confirmed))
            }
            PropertyIdentifier::AUDIT_PRIORITY_FILTER => {
                Some(bits(self.audit_priority_filter.to_bacnet()))
            }
            PropertyIdentifier::MAXIMUM_SEND_DELAY => self
                .maximum_send_delay
                .map(|delay| PropertyValue::Unsigned(u64::from(delay.seconds()))),
            PropertyIdentifier::MONITORED_OBJECTS => self.monitored_objects.as_ref().map(|v| {
                PropertyValue::List(
                    v.iter()
                        .map(BACnetObjectSelector::encode_property_value)
                        .collect(),
                )
            }),
            _ => None,
        }
    }
}

/// Weakly installed target owner. Prepare every notification before committing
/// the object-owned configuration, without awaiting or reacquiring the database.
pub trait AuditReporterChangeSink: Send + Sync {
    /// Whether the runtime still takes changes: a Reporter refuses its
    /// writes when it doesn't.
    fn is_active(&self) -> bool;
    /// Take a write of Send_Now as `value`.
    fn send_now(
        &self,
        reporter: ObjectIdentifier,
        status: &Arc<AuditReporterStatus>,
        value: bool,
        source: Option<&AuditWriteSource>,
        clock: Option<ClockFrame>,
    ) -> Result<(), Error>;
    /// Take the change of the Reporter's configuration to `next`, and commit
    /// it to `status`.
    fn change(
        &self,
        reporter: ObjectIdentifier,
        status: &Arc<AuditReporterStatus>,
        next: AuditReporterConfiguration,
        source: Option<&AuditWriteSource>,
        clock: Option<ClockFrame>,
    ) -> Result<(), Error>;
}

/// Scoped concrete Reporter capability; it never exposes a replaceable object.
pub struct AuditReporterAuthority<'a>(
    pub(super) &'a mut AuditReporterObject,
    /// The source Audit owner [`configure`](Self::configure) answers to.
    Option<&'a alloc::sync::Weak<crate::host::AuditOwnership>>,
);
impl<'a> AuditReporterAuthority<'a> {
    pub(super) fn new(reporter: &'a mut AuditReporterObject) -> Self {
        Self(reporter, None)
    }
}
impl AuditReporterAuthority<'_> {
    /// Atomically replace all trusted local Reporter settings without a
    /// network write.
    ///
    /// Invalid settings are refused before any mutation. `None` selectors
    /// remove Monitored_Objects (catch-all); `Some(vec![])` retains the
    /// property and selects no ordinary targets. An installed target owner
    /// prepares required records and lifecycle admission.
    ///
    /// Supply every field together, including the optional paired delay
    /// capability. Active target ownership fixes pair presence; an active
    /// source owner ([`with_source_owner`](AuditReporterRuntime::with_source_owner)) rejects
    /// it. `None` omits both delay/control properties; a present zero is
    /// immediate.
    pub fn configure(
        &mut self,
        level: AuditLevel,
        operations: AuditOperationFlags,
        confirmed: bool,
        selectors: Option<Vec<BACnetObjectSelector>>,
        priorities: BACnetPriorityFilter,
        maximum_send_delay: Option<AuditSendDelay>,
    ) -> Result<(), Error> {
        let source_active = self
            .1
            .is_some_and(|owner| owner.upgrade().is_some_and(|owner| owner.is_active()));
        if source_active && (selectors.is_some() || maximum_send_delay.is_some()) {
            return Err(Error::unsupported(
                "source Audit does not support Monitored_Objects or delayed notifications",
            ));
        }
        let mut next = self.0.configuration();
        next.audit_level = level;
        next.auditable_operations = operations;
        next.confirmed = confirmed;
        next.monitored_objects = selectors;
        next.audit_priority_filter = priorities;
        next.maximum_send_delay = maximum_send_delay;
        self.0.change_configuration(next, None)
    }
    /// Refuse, with WRITE_ACCESS_DENIED, a Reporter an Audit runtime still
    /// holds, so a caller can check every Reporter it means to
    /// [`configure`](Self::configure) before it changes one.
    pub fn validate_installation(&self) -> Result<(), Error> {
        if self
            .0
            .change_sink
            .as_ref()
            .and_then(alloc::sync::Weak::upgrade)
            .is_some()
            || self.0.change_owner.upgrade().is_some()
        {
            return Err(crate::common::write_access_denied_error());
        }
        Ok(())
    }

    /// The Reporter this authority changes.
    pub fn object_identifier(&self) -> ObjectIdentifier {
        self.0.oid
    }
    pub(super) fn write_description(
        &mut self,
        value: PropertyValue,
        index: Option<u32>,
        source: Option<&AuditWriteSource>,
    ) -> Result<(), Error> {
        if index.is_some() {
            return Err(crate::common::property_is_not_an_array_error());
        }
        let mut next = self.0.configuration();
        crate::common::write_description(
            &mut next.description,
            PropertyIdentifier::DESCRIPTION,
            &value,
        )
        .expect("Description branch")?;
        self.0.change_configuration(next, source)
    }
}

impl<'a> AuditReporterRuntime<'a> for AuditReporterAuthority<'a> {
    fn with_source_owner(self, owner: &'a alloc::sync::Weak<crate::host::AuditOwnership>) -> Self {
        Self(self.0, Some(owner))
    }

    fn install(
        &mut self,
        sink: &Arc<dyn AuditReporterChangeSink>,
        owner: &Arc<crate::host::AuditOwnership>,
    ) -> Result<(), Error> {
        self.validate_installation()?;
        self.0.change_sink = Some(Arc::downgrade(sink));
        self.0.change_owner = Arc::downgrade(owner);
        Ok(())
    }

    fn uninstall(&mut self, sink: &Arc<dyn AuditReporterChangeSink>) {
        if !sink.is_active()
            && self
                .0
                .change_sink
                .as_ref()
                .and_then(alloc::sync::Weak::upgrade)
                .is_some_and(|current| Arc::ptr_eq(&current, sink))
        {
            self.0.change_sink = None;
            self.0.change_owner = alloc::sync::Weak::new();
        }
    }

    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        value: PropertyValue,
        index: Option<u32>,
        source: Option<&AuditWriteSource>,
    ) -> Result<(), Error> {
        if property == PropertyIdentifier::DESCRIPTION {
            return self.write_description(value, index, source);
        }
        if !matches!(
            property,
            PropertyIdentifier::MAXIMUM_SEND_DELAY | PropertyIdentifier::SEND_NOW
        ) {
            return Err(crate::common::write_access_denied_error());
        }
        let mut next = self.0.configuration();
        if next.maximum_send_delay.is_none() {
            return Err(crate::common::unknown_property_error());
        }
        if index.is_some() {
            return Err(crate::common::property_is_not_an_array_error());
        }
        if matches!(value, PropertyValue::Null) {
            // Equal configuration still checks sealed ownership before no-op success.
            return self.0.change_configuration(next, source);
        }
        match (property, value) {
            (PropertyIdentifier::MAXIMUM_SEND_DELAY, PropertyValue::Unsigned(seconds)) => {
                let seconds = u32::try_from(seconds)
                    .map_err(|_| crate::common::value_out_of_range_error())?;
                next.maximum_send_delay = Some(AuditSendDelay::new(seconds)?);
                self.0.change_configuration(next, source)
            }
            (PropertyIdentifier::SEND_NOW, PropertyValue::Boolean(value)) => {
                self.0.command_send_now(value, source)
            }
            _ => Err(crate::common::invalid_data_type_error()),
        }
    }
}

impl AuditReporterObject {
    pub(super) fn change_configuration(
        &mut self,
        next: AuditReporterConfiguration,
        source: Option<&AuditWriteSource>,
    ) -> Result<(), Error> {
        if next.audit_level == AuditLevel::DEFAULT {
            return Err(Error::range(
                "Audit Reporter audit level must not be DEFAULT",
            ));
        }
        if let Some(sink) = self
            .change_sink
            .as_ref()
            .and_then(alloc::sync::Weak::upgrade)
        {
            if !sink.is_active() {
                return Err(crate::common::write_access_denied_error());
            }
            if self.configuration().maximum_send_delay.is_some()
                != next.maximum_send_delay.is_some()
            {
                return Err(crate::common::write_access_denied_error());
            }
            if self.configuration() == next {
                return Ok(());
            }
            return sink.change(
                self.oid,
                &self.status,
                next,
                source,
                self.clock.as_ref().and_then(|clock| clock.read_clock()),
            );
        }
        if self.change_owner.upgrade().is_some() {
            return Err(crate::common::write_access_denied_error());
        }
        self.status.commit_configuration(next, |_| Ok(()))
    }
}
