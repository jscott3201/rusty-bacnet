//! Resolve Device declarations while the session still owns an unstarted link.
use crate::session::EndpointSession;
use bacnet_objects::object_profile::FileTagsPersistence;
use bacnet_transport::port::TransportPort;
use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;
use bacnet_types::error::{Error, Refusal};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

impl<T: TransportPort + 'static> EndpointSession<T> {
    /// Keep what peers write to the Device the session builds in the file at
    /// `path` (#2730), as a server builder's
    /// [`device_storage_path`](bacnet_server::server::ServerBuilder::device_storage_path)
    /// does for the Device it builds, with the same rules for a missing,
    /// damaged or unwritable file. A relative `path` is resolved against the
    /// current directory here. The session builds the Device from its
    /// [`device`](Self::device) identity when no database was given, at
    /// [`start`](Self::start), which refuses the path on a
    /// [`SessionRole::ClientOnly`](crate::session::SessionRole::ClientOnly)
    /// session, which runs no server to write it, and beside a
    /// [`with_database`](Self::with_database) database, whose Device brings
    /// its own storage. A server builder given to
    /// [`with_server`](Self::with_server) takes no path of its own here:
    /// the session builds the node's Device. Peers write to it only
    /// through a server whose policy lets them; the read-only one lets
    /// none.
    ///
    /// # Panics
    /// Panics if startup has already consumed the session configuration.
    pub fn with_device_storage_path(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.assert_configurable();
        let path = path.into();
        self.device_storage_path = Some(std::path::absolute(&path).unwrap_or(path));
        self
    }

    pub(super) async fn prepare_identity(&mut self) -> Result<(), Error> {
        if let Some(path) = &self.device_storage_path {
            if matches!(self.role, crate::session::SessionRole::ClientOnly) {
                return Err(storage_refused(
                    path,
                    "a client-only session runs no server, so it has no Device for peers to \
                     write",
                ));
            }
            if self.database.is_some() {
                return Err(storage_refused(
                    path,
                    "the session was given a database, whose Device brings its own storage",
                ));
            }
        }
        let Some(identity) = self.identity.as_ref() else {
            // A serving session with no identity was refused before this (it
            // needs one to run its server), and a client-only one above.
            return Ok(());
        };
        let identity = identity.resolve(self.local_receive_capacity)?;
        self.check_identity_links(&identity)?;
        // Validate before replacing configuration or constructing an object.
        if let Some(database) = &self.database {
            let database = database.read().await;
            // The database kept out what is newer than its own claim, so
            // that has to be the identity's (#2846).
            identity.validate_database(&database)?;
            // Its Network Port objects against the link, as the identity's
            // entries are above (#2852).
            database.check_sc_ports_internal(
                self.data_links.contains(&DataLink::Sc),
                self.sc_vmac.as_ref().map(MacAddr::as_slice),
                identity.device_uuid(),
            )?;
            if let Some(oid) = database.selected_device() {
                identity.validate_device(database.get(&oid).expect("selected under guard"))?;
            }
        }
        if self.database.is_none() {
            let database = match &self.device_storage_path {
                Some(path) => {
                    bacnet_objects::device_identity::build_database_with_tags_persistence(
                        &identity,
                        Arc::new(FileTagsPersistence::new(path)?),
                        Vec::new(),
                    )?
                }
                None => identity.build_database()?,
            };
            self.database = Some(Arc::new(RwLock::new(database)));
        }
        self.client_config.max_apdu_length = identity.max_apdu_length();
        self.config.max_apdu_length = identity.max_apdu_length();
        self.identity = Some(identity);
        Ok(())
    }
}

impl<T: TransportPort + 'static> EndpointSession<T> {
    /// `identity` against the kinds of link the node's transport reports,
    /// which the start checks and a [`NodeBuilder`](super::NodeBuilder)'s
    /// build checks too.
    pub(super) fn check_identity_links(
        &self,
        identity: &bacnet_objects::DeviceIdentity,
    ) -> Result<(), Error> {
        // A BACnet/SC device can't claim revision 24 yet (#2852), whichever
        // way the session serves.
        for link in &self.data_links {
            identity.protocol_revision().check_data_link(*link)?;
        }
        // Its BACnet/SC ports against the link, here so that an identity
        // given after an SC builder's checks, or to a session built on an SC
        // transport by hand, is held to them too (#2852). Beside a router's
        // BACnet/SC port the VMAC is the router's, unknown here.
        if self.data_links.contains(&DataLink::Sc) {
            bacnet_objects::device_identity::check_sc_link_ports(
                identity.network_ports(),
                self.sc_vmac.as_ref().map(MacAddr::as_slice),
            )?;
        }
        Ok(())
    }
}

/// A start refused for its Device storage path: `why`. Owned text, as it
/// names the path.
pub(super) fn storage_refused(path: &std::path::Path, why: &str) -> Error {
    Error::InvalidConfig(Refusal::text(format!(
        "device storage path {} is for the Device the session builds from its identity: {why}",
        path.display()
    )))
}

/// Keep generated declarations local to a successful preflight. In particular,
/// failure or cancellation must not turn a later identity correction into a
/// mismatch against a stock Device generated by the abandoned attempt.
struct IdentityPreparation<'a, T: TransportPort + 'static> {
    session: &'a mut EndpointSession<T>,
    original: Option<bacnet_objects::DeviceIdentity>,
    had_database: bool,
    client_capacity: u16,
    session_capacity: u16,
    /// The database was bound to the identity's Device (#2227).
    bound: bool,
    committed: bool,
}

impl<T: TransportPort + 'static> Drop for IdentityPreparation<'_, T> {
    fn drop(&mut self) {
        if !self.committed {
            // The mark of a served database, taken with the binding.
            self.session.serving = None;
            self.session.identity = self.original.take();
            self.session.client_config.max_apdu_length = self.client_capacity;
            self.session.config.max_apdu_length = self.session_capacity;
            if !self.had_database {
                self.session.database = None;
            } else if self.bound
                && let Some(mut database) = self
                    .session
                    .database
                    .as_ref()
                    .and_then(|db| db.try_write().ok())
            {
                // Release the binding a failed or cancelled preflight made.
                // Nothing in the preflight still holds the guard by now.
                database.bind_local_device_internal(None);
            }
        }
    }
}

/// A node has two holders of a segment timeout until the builders are
/// reshaped (#2928): its identity, which stays the source, and its request
/// settings. One set in the settings must be the identity's.
pub(super) fn segment_timeout_agrees(
    identity: &bacnet_objects::DeviceIdentity,
    requests: bacnet_types::request_settings::RequestSettings,
) -> Result<(), Error> {
    let stated = Duration::from_millis(identity.apdu_segment_timeout_ms());
    if requests.segment_timeout_is_set() && requests.segment_timeout() != stated {
        return Err(segment_timeouts_differ(requests.segment_timeout(), stated));
    }
    Ok(())
}

impl<T: TransportPort + 'static> EndpointSession<T> {
    /// [`segment_timeout_agrees`], of the session's identity and settings.
    fn check_segment_timeout(&self) -> Result<(), Error> {
        match &self.identity {
            Some(identity) => segment_timeout_agrees(identity, self.config.requests),
            None => Ok(()),
        }
    }

    pub(super) async fn prepare_start(
        &mut self,
    ) -> Result<Option<crate::source_audit::recipient::SourceRoutes>, Error> {
        self.check_segment_timeout()?;
        let mut preparation = IdentityPreparation {
            original: self.identity.clone(),
            had_database: self.database.is_some(),
            client_capacity: self.client_config.max_apdu_length,
            session_capacity: self.config.max_apdu_length,
            session: self,
            bound: false,
            committed: false,
        };
        // The full server the session will build, refused before anything
        // changes (#2617).
        preparation.session.check_server_builder()?;
        preparation.session.prepare_identity().await?;
        preparation.session.check_server_settings().await?;
        let routes = preparation.session.prepare_source_audit_reporter()?;
        // Bind the database to the identity's Device from here on, as a
        // server's is, even beside a lower one added later (#2227); with no
        // identity it keeps its lowest Device. A preflight that fails or is
        // cancelled after this releases the binding again (Drop).
        preparation.session.bind_identity_device()?;
        preparation.bound = true;
        preparation.session.prepare_registered_port().await?;
        preparation.committed = true;
        Ok(routes)
    }
}

impl<T: TransportPort + 'static> EndpointSession<T> {
    /// Bind the startup database to the identity's Device, or release it to
    /// the lowest Device without an identity. It takes the guard without
    /// waiting: a database the application holds locked fails the preflight,
    /// leaving the session ready to retry.
    ///
    /// Under the same guard the session marks the database served (#2846),
    /// so the claim is fixed from here with no refusal point of its own and
    /// no window after the guard. A preflight that fails or is cancelled
    /// lets go of the mark (`IdentityPreparation`'s Drop).
    fn bind_identity_device(&mut self) -> Result<(), Error> {
        let device = self.identity.as_ref().map(|identity| identity.device_oid());
        if let Some(database) = &self.database {
            let mut database = database
                .try_write()
                // Another holder has the database's lock.
                .map_err(|_| Error::limit_reached("endpoint database is locked at start"))?;
            database.bind_local_device_internal(device);
            self.serving = Some(database.serve_internal());
        }
        Ok(())
    }
}

fn segment_timeouts_differ(set: Duration, stated: Duration) -> Error {
    let ms = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
    Error::InvalidConfig(
        Refusal::new(
            "a node's segment timeout is its identity's APDU_Segment_Timeout ({} ms): the \
             request settings set another ({} ms)",
        )
        .with_values(ms(stated), ms(set)),
    )
}

#[cfg(test)]
#[path = "session_storage_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "session_request_settings_tests.rs"]
mod request_settings_tests;
