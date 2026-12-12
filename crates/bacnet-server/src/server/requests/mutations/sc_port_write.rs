//! A WriteProperty that changes a BACnet/SC port's settings (#2852): the
//! two steps of it that every other WriteProperty goes without.
use std::future::Future;
use std::pin::Pin;

use super::*;
use bacnet_device_core::write::Applied;
use bacnet_objects::device::AuditWriteSource;

/// What a write would change on a BACnet/SC port, decided; see
/// [`sc_port_gate::decide_write`].
type ScDecided = Option<Result<Vec<sc_port_gate::Decided>, Error>>;

impl Request<'_> {
    /// What this WriteProperty, which names a Network Port, would change
    /// on a BACnet/SC port that takes the change now, decided with no
    /// database guard held ([`sc_port_gate::decide_write`]). `None` for any
    /// other write.
    ///
    /// Out of line and on the heap: a WriteProperty to any other object
    /// pays one comparison of its object type, and this future adds a
    /// pointer to that request's own (the lessons of #2817, #2820 and
    /// #3034).
    #[inline(never)]
    pub(super) fn decide_sc_port<'a, T: TransportPort + 'static>(
        &'a self,
        services: &'a RequestServices<T>,
    ) -> Pin<Box<dyn Future<Output = ScDecided> + Send + 'a>> {
        Box::pin(sc_port_gate::decide_write(
            services,
            self.sc_asker(),
            &self.req.service_request,
        ))
    }

    /// The write of a request [`decide_sc_port`](Self::decide_sc_port)
    /// decided, under the write guard, through
    /// [`sc_port_gate::ScPortWrites`]: it judges the target again and
    /// refuses a change nobody decided on.
    ///
    /// Out of line, so the handler's own call keeps the request's audit as
    /// its one observer and the write it reaches keeps one caller on the
    /// path every other WriteProperty takes (the lesson of #2913).
    #[inline(never)]
    pub(super) fn write_sc_port(
        &self,
        db: &mut ObjectDatabase,
        gate: &sc_port_gate::ScPortGate,
        decided: &[sc_port_gate::Decided],
        audit: &mut dyn write::WriteCommitObserver,
        source: &AuditWriteSource,
    ) -> Result<(ObjectIdentifier, Applied), Error> {
        let mut writes = sc_port_gate::ScPortWrites::new(audit, gate, decided);
        write::write_property(
            db,
            &self.req.service_request,
            Some(&mut writes),
            Some(source),
            self.command_origin,
        )
    }
}
