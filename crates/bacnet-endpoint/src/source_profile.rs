//! Complete source profile preflight, before mutation or ingress ownership.
use super::*;
use bacnet_objects::property_metadata::has_property;
/// Routed source Audit bindings: each Device, its network, its MAC there
/// and whether that address is marked one station (#2738).
pub(crate) type RoutedBindings = Vec<(ObjectIdentifier, u16, bacnet_types::MacAddr, bool)>;

impl<T: TransportPort + 'static> Node<T> {
    /// Write the active source profile's Device Audit recipient as a trusted local operation.
    ///
    /// `Some(value)` validates and changes the actual Device value, atomically
    /// admitting its two notifications: to the old and the new recipient, or
    /// to the new one and by global broadcast when the old is an Address the
    /// session's number does not name. `None` is NULL relinquishment: it
    /// succeeds unchanged after the same live-owner checks. Equal values are also
    /// no-ops. This is runtime mutation, not initial provisioning or route setup.
    ///
    /// Available in a running node with a source Audit Reporter. Local calls
    /// identify the local Device and have no network invoke ID; they do not invoke
    /// the inbound network authorizer. Unavailable routes or precommit resource
    /// failures leave state unchanged. Success establishes commit and owned
    /// delivery admission, not remote receipt. The session's sealed state is
    /// rechecked after acquiring the database; pre-start, stopping, stopped and
    /// sessions without a source owner reject the operation.
    ///
    /// The call never waits for the database in its caller's task (#2759):
    /// with the database busy, a task the session owns waits for it and
    /// makes the change, so a caller that polls this once and then holds it
    /// holds up nothing. A caller that goes before that task has the
    /// database leaves the value unchanged.
    pub async fn write_audit_recipient(
        &self,
        recipient: Option<bacnet_types::constructed::BACnetRecipient>,
    ) -> Result<(), Error> {
        // One text, the variant by cause (#1833): the session's state, a
        // session with no source owner, or an owner shut for good.
        const UNAVAILABLE: &str = "endpoint source Audit owner is not running";
        let closed = || Error::state(bacnet_types::error::Lifecycle::Closed, UNAVAILABLE);
        if !self.is_running() {
            return Err(Error::state(self.not_running_state(), UNAVAILABLE));
        }
        let (Some(source), Some(runtime)) = (&self.source_audit, &self.source_recipient) else {
            return Err(Error::invalid_config(UNAVAILABLE));
        };
        // The session can't stop while this call borrows it, so under the
        // guard the owner is what may have gone.
        let runtime = Arc::clone(runtime);
        source
            .under_write_guard(move |_, db| {
                if !runtime.owner.is_active() {
                    return Err(closed());
                }
                runtime.write_local(db, recipient)
            })
            .await
            .unwrap_or_else(|| Err(closed()))
    }

    /// Reports a reset the application carries out for its own reasons, not
    /// at a peer's ReinitializeDevice request: a DEVICE_RESET Audit record
    /// from this device, with no invoke ID (Clause 19.6, Table 19-5 covers
    /// resets for any reason, #1837). The counterpart of
    /// `BACnetServer::report_device_reset_local`.
    ///
    /// An accepted WARMSTART or COLDSTART is recorded already; don't report
    /// it again. The record goes through the session's source Reporter
    /// ([`NodeBuilder::source_audit_reporter`]),
    /// filtered by its Audit_Level and Auditable_Operations as a peer's
    /// reset's is, and nothing is recorded without one. It returns once the
    /// record is admitted, not delivered, so call it before the restart
    /// begins and give delivery time before the process exits. It never
    /// waits for the database in its caller's task, as
    /// [`write_audit_recipient`](Self::write_audit_recipient) doesn't
    /// (#2759).
    ///
    /// # Errors
    /// [`Error::State`] when the session is not running.
    pub async fn report_device_reset_local(&self) -> Result<(), Error> {
        if !self.is_running() {
            return Err(self.not_running());
        }
        let Some(source) = &self.source_audit else {
            return Ok(());
        };
        // Synchronous under the guard: no await while it is held. With the
        // session's pool closed nothing is recorded, as after a stop.
        source
            .under_write_guard(|source, db| {
                source.device_operation(
                    db,
                    bacnet_types::enums::AuditOperation::DEVICE_RESET,
                    None,
                );
            })
            .await;
        Ok(())
    }

    /// The routes the selected source Reporter delivers by, checked against
    /// the link the session will start: IPv4 B/IP's broadcast endpoint, or
    /// any other link's own MAC and group rule (#2357).
    pub(super) fn prepare_source_routes(
        &self,
    ) -> Result<crate::source_audit::recipient::SourceRoutes, Error> {
        use crate::source_audit::recipient::{SourceLink, SourceRoutes};
        // A link that gives no unicast facts offers source Audit nothing.
        let no_link = || Error::unsupported("source Audit requires the session's link");
        let ingress = self.ingress.as_ref().ok_or_else(no_link)?;
        match ingress.bip_broadcast_endpoint() {
            Some(broadcast) => {
                if !self.source_audit_link_bindings.is_empty() {
                    return Err(Error::invalid_config(
                        "source Audit link bindings need a link other than IPv4 B/IP; \
                         B/IP takes source_audit_device_binding",
                    ));
                }
                SourceRoutes::new(&self.source_audit_bindings, broadcast)?
                    .bind_routed(&self.source_audit_routed_bindings)
            }
            None => {
                if !self.source_audit_bindings.is_empty() {
                    return Err(Error::invalid_config(
                        "B/IP source Audit bindings need an IPv4 B/IP link",
                    ));
                }
                let (local, groups) = ingress.link_unicast_facts().ok_or_else(no_link)?;
                SourceRoutes::for_link(
                    &self.source_audit_link_bindings,
                    SourceLink::Other { local, groups },
                )?
                .bind_routed(&self.source_audit_routed_bindings)
            }
        }
    }

    pub(super) fn prepare_source_audit_reporter(
        &mut self,
    ) -> Result<Option<crate::source_audit::recipient::SourceRoutes>, Error> {
        let Some(selected) = self.source_audit_reporter else {
            return Ok(None);
        };
        // Each refusal below is of the session's configuration, but for a
        // Reporter asking for what source Audit doesn't do (#1833). The
        // build refused a Reporter on a silent client, without a database,
        // or beside a server whose policy doesn't decide mutations (#2617).
        let routes = self.prepare_source_routes()?;
        let db = self.database.as_mut().ok_or(Error::invalid_config(
            "source Audit Reporter requires an attached local database",
        ))?;
        // Ready sessions have not shared the Arc with a server. Synchronous,
        // exclusive validation has no await/cancellation or concurrent mutation.
        let db = Arc::get_mut(db)
            .expect("database is unshared before startup")
            .get_mut();
        // The local Device is the audit identity. Source ownership refuses any
        // new Device and keeps this one, so it stays the lowest while owned.
        let device = db.local_device().identifier().ok_or(Error::invalid_config(
            "source Audit Reporter requires a concrete local Device",
        ))?;
        if self
            .identity
            .as_ref()
            .is_some_and(|identity| device.instance_number() != identity.instance())
        {
            return Err(Error::invalid_config(
                "source Audit Reporter local Device does not match session identity",
            ));
        }
        let recipient = db
            .get_mut(&device)
            .and_then(|object| object.device_authority_internal())
            .filter(|authority| authority.object_identifier() == device)
            .and_then(|authority| authority.provisioned_audit_recipient().cloned())
            .ok_or(Error::invalid_config(
                "source Audit requires a provisioned built-in Device recipient",
            ))?;
        routes.validate_initial(&recipient)?;
        if selected.object_type() != ObjectType::AUDIT_REPORTER {
            return Err(Error::invalid_config(
                "source selection must be an Audit Reporter",
            ));
        }
        let object = db.get(&selected).ok_or(Error::invalid_config(
            "selected source Audit Reporter is absent from the database",
        ))?;
        if !object
            .audit_reporter()
            .is_some_and(|reporter| reporter.object_identifier() == selected)
        {
            return Err(Error::invalid_config(
                "selected object lacks the Audit Reporter capability",
            ));
        }
        if object.audit_reporter().is_some_and(|reporter| {
            has_property(
                &reporter.property_metadata(),
                PropertyIdentifier::MONITORED_OBJECTS,
            ) || reporter
                .configuration_internal()
                .maximum_send_delay
                .is_some()
        }) {
            return Err(Error::unsupported(
                "source Audit does not support Monitored_Objects or delayed notifications",
            ));
        }
        for (oid, object) in db.iter_objects() {
            if oid != selected && oid.object_type() == ObjectType::AUDIT_REPORTER {
                match object.read_property(PropertyIdentifier::AUDIT_SOURCE_REPORTER, None) {
                    Ok(PropertyValue::Boolean(false)) => {}
                    Ok(PropertyValue::Boolean(true)) => {
                        return Err(Error::invalid_config(
                            "database already contains a conflicting source Audit Reporter",
                        ));
                    }
                    _ => {
                        return Err(Error::invalid_config(
                            "cannot determine another Audit Reporter's source ownership",
                        ));
                    }
                }
            }
        }
        Ok(Some(routes))
    }
}
