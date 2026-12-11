//! One explicit registered B/IP or B/IPv6 association; declaration is not
//! registration. The port may run in NORMAL, FOREIGN or BBMD mode; startup
//! publishes it. A B/IPv6 port registers through
//! [`TransportPort::bip6_port`] and publishes its VMAC and multicast group
//! too, as the full server's does (#1579, #1940).
use super::*;
use bacnet_server::network_port_registration as registration;
use bacnet_transport::port::{Bip6Port, BipPort};

/// What the started link reports for its registered port, with the port
/// capacity: B/IP's or B/IPv6's.
pub(super) type BoundPorts = (Option<(BipPort, u16)>, Option<(Bip6Port, u16)>);

impl<T: TransportPort + 'static> Node<T> {
    /// Reserve and publish the Network Port
    /// [`NodeBuilder::registered_network_port`] named, on the started link.
    pub(super) async fn prepare_registered_port(&mut self) -> Result<(), Error> {
        let Some(oid) = self.registered_network_port else {
            return Ok(());
        };
        let ingress = self.ingress.as_mut().ok_or_else(missing_ingress)?;
        let address = match ingress.bip_port() {
            Some(port) => registration::bip_address(&port, ingress.bip_broadcast_endpoint())?,
            None if ingress.bip6_port().is_some() => return self.prepare_bip6(oid).await,
            // A B/IP link that reports no mode is configured both ways.
            None if ingress.bip_broadcast_endpoint().is_some() => {
                return Err(Error::invalid_config(
                    "registered Network Port refused: a BBMD that also registers as a \
                     foreign device has no single B/IP mode",
                ));
            }
            None => return Err(not_ip()),
        };
        let db = self.database.as_ref().ok_or_else(no_database)?;
        let mut db = db.write().await;
        // Validate identity before reservation so a rejected configuration has no effects.
        let configured = db
            .configured_bip_port_internal(&oid)
            .ok_or(Error::invalid_config("selected built-in B/IP port missing"))?;
        if let Some(identity) = &self.identity {
            identity.validate_registered_bip_internal(oid, &configured)?;
        }
        let (_, lease) =
            db.reserve_bip_port_internal(oid, address.ip().octets(), address.port())?;
        self.registered_port_lease = Arc::downgrade(&lease);
        ingress.retain_network_port_lease_internal(lease)
    }

    /// [`prepare_registered_port`](Self::prepare_registered_port) for a
    /// B/IPv6 link: one concrete unicast address, a VMAC from the served
    /// Device's instance (#2057) and the identity entry, all checked before
    /// the port is reserved.
    async fn prepare_bip6(&mut self, oid: ObjectIdentifier) -> Result<(), Error> {
        let ingress = self.ingress.as_mut().ok_or_else(missing_ingress)?;
        let port = ingress.bip6_port().ok_or_else(not_ip)?;
        let db = self.database.as_ref().ok_or_else(no_database)?;
        let mut db = db.write().await;
        // The served Device: the identity's, else the database's own.
        let served = self
            .identity
            .as_ref()
            .map(|identity| identity.instance())
            .or_else(|| {
                db.local_device()
                    .identifier()
                    .map(|device| device.instance_number())
            });
        let address = registration::bip6_address(&port, served)?;
        // Validate identity before reservation so a rejected configuration has no effects.
        let configured = db
            .configured_bip6_port_internal(&oid)
            .ok_or(Error::invalid_config(
                "selected built-in B/IPv6 port missing",
            ))?;
        if let Some(identity) = &self.identity {
            identity.validate_registered_bip6_internal(oid, &configured)?;
        }
        let (_, lease) =
            db.reserve_bip6_port_internal(oid, address.ip().octets(), address.port())?;
        self.registered_port_lease = Arc::downgrade(&lease);
        ingress.retain_network_port_lease_internal(lease)
    }

    pub(super) async fn publish_registered_port(
        &mut self,
        actual: BoundPorts,
        local_network: &bacnet_network::network_number::LocalNetworkNumber,
    ) -> Result<(), Error> {
        let Some(oid) = self.registered_network_port else {
            return Ok(());
        };
        let mut db = self
            .database
            .as_ref()
            .expect("validated database")
            .write()
            .await;
        // The identity entry follows only once the database took the bind.
        let bound = match actual {
            (Some((port, capacity)), _) => Bound::V4(registration::publish_bip(
                &mut db,
                oid,
                port,
                capacity.into(),
            )?),
            (None, Some((port, capacity))) => {
                let (address, vmac) =
                    registration::publish_bip6(&mut db, oid, port, capacity.into())?;
                Bound::V6(address, vmac)
            }
            // The started link reports neither bind its preflight saw: no
            // single B/IP mode now, a configuration refusal as the server's
            // twin of this check makes it (#1833).
            (None, None) => {
                return Err(Error::invalid_config(
                    "registered B/IP mode changed during bind",
                ));
            }
        };
        // Written values activate only through a server's ReinitializeDevice
        // handler, which the server's build sets; the reservation left the
        // port not activating, as a session with no server keeps it.

        // The port's configured number is the local network number from the
        // start (#1403); the Number owner copies every later change from the
        // port, as the full server's does.
        if let Some(state) = db.network_number_internal(oid, None) {
            local_network.publish(state);
        }
        if let Some(identity) = &mut self.identity {
            match bound {
                Bound::V4(address) => identity.publish_registered_bip_internal(oid, address),
                Bound::V6(address, vmac) => {
                    identity.publish_registered_bip6_internal(oid, address, vmac)
                }
            }
        }
        Ok(())
    }

    /// Publish the database's BACnet/SC ports once the link runs (#2852),
    /// as a server's start does: each is lent the link's view (the SC
    /// builder's monitor, or `transport`'s, the view the session's own link
    /// lends), and at claim 24 its certificate Files are added.
    pub(super) async fn publish_sc_ports(
        &mut self,
        transport: Option<Arc<dyn bacnet_types::sc_port::ScPortStatus>>,
    ) -> Result<(), Error> {
        let Some(database) = self.database.as_ref() else {
            return Ok(());
        };
        let status = match self.link.sc.clone() {
            Some(monitor) => {
                Some(Arc::new(monitor) as Arc<dyn bacnet_types::sc_port::ScPortStatus>)
            }
            None => transport,
        };
        let uuid = self
            .identity
            .as_ref()
            .map_or([0; 16], bacnet_objects::DeviceIdentity::device_uuid);
        database
            .write()
            .await
            .publish_sc_ports_internal(status, &Default::default(), uuid)
    }
}

/// The bind a started link published for its registered port.
enum Bound {
    V4(std::net::SocketAddrV4),
    V6(std::net::SocketAddrV6, [u8; 3]),
}

/// A session without its ingress, which it keeps from `new` to its drop, so
/// this is never met: one without it could never run again (#1833).
fn missing_ingress() -> Error {
    Error::state(bacnet_types::error::Lifecycle::Closed, "missing ingress")
}

/// A link that can't serve a registered Network Port.
fn not_ip() -> Error {
    Error::unsupported("registration requires B/IP or B/IPv6")
}

/// A session with no database to hold the registered port.
fn no_database() -> Error {
    Error::invalid_config("registered port requires database")
}
