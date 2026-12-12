//! The step of a WriteProperty that names a Network Port or a File, and
//! of an AtomicWriteFile on a server that holds a BACnet/SC port (#2852),
//! which every other request goes without.
use std::future::Future;
use std::pin::Pin;

use super::*;

impl Request<'_> {
    /// Decide what this WriteProperty, which names a Network Port or a
    /// File, would change on a BACnet/SC port, with no database guard held
    /// ([`sc_port_gate::decide_write`]), and hand the decisions to the
    /// request's audit, which makes or refuses the change under the write
    /// guard. Nothing is handed over on a server that holds no such port.
    ///
    /// Out of line and on the heap: a WriteProperty to any other object
    /// pays one comparison of its object type, this future adds a pointer
    /// to that request's own, and the write keeps its one call with the
    /// audit as its one observer (the lessons of #2817, #2820, #2913 and
    /// #3034).
    #[inline(never)]
    pub(super) fn decide_sc_port<'a, T: TransportPort + 'static>(
        &'a self,
        services: &'a RequestServices<T>,
        audit: &'a mut audit_reporter::WriteAudit<'_, T>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let request = &self.req.service_request;
            if let Some(writes) =
                sc_port_gate::decide_write(services, self.sc_asker(), request).await
            {
                audit.sc_port_writes(writes);
            }
        })
    }

    /// [`decide_sc_port`](Self::decide_sc_port) for an AtomicWriteFile
    /// that names a certificate File of a BACnet/SC port held
    /// ([`sc_port_files::decide_file_write`]).
    #[inline(never)]
    pub(super) fn decide_sc_file<'a, T: TransportPort + 'static>(
        &'a self,
        services: &'a RequestServices<T>,
        audit: &'a mut audit_reporter::WriteAudit<'_, T>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let request = &self.req.service_request;
            let decide = crate::server::sc_port_files::decide_file_write;
            audit.sc_port_writes(decide(services, self.sc_asker(), request).await);
        })
    }
}
