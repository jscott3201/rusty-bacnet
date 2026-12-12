//! A WriteProperty that changes a BACnet/SC port's settings (#2852): the
//! whole of it, off the path every other WriteProperty takes.
use std::future::Future;
use std::pin::Pin;

use super::*;
use bacnet_device_core::write::Applied;

impl Request<'_> {
    /// Carry out this WriteProperty if it would change a BACnet/SC port
    /// that takes the change now, and answer it; `None` for any other
    /// write, which goes on as it would have.
    ///
    /// The change is decided with no database guard held
    /// ([`sc_port_gate::decide_write`]) and made under the write guard
    /// through [`sc_port_gate::ScPortWrites`], which judges the target
    /// again and refuses a change nobody decided on. What follows a
    /// change to a Network Port follows here too: its transition and its
    /// COV. Nothing of a BACnet/SC port is saved yet, so nothing is staged.
    ///
    /// Out of line and on the heap: a WriteProperty to any other object
    /// pays one comparison of its object type and nothing else, and this
    /// future adds nothing to that request's own (the lessons of #2817,
    /// #2820 and #3034).
    #[inline(never)]
    pub(super) fn write_sc_port<'a, T: TransportPort + 'static>(
        &'a self,
        services: &'a RequestServices<T>,
        effects: &'a mut MutationEffects,
        audit: &'a mut audit_reporter::WriteAudit<'_, T>,
    ) -> Pin<Box<dyn Future<Output = Option<Apdu>> + Send + 'a>> {
        Box::pin(async move {
            let request = &self.req.service_request;
            let decided =
                match sc_port_gate::decide_write(services, self.sc_asker(), request).await? {
                    Ok(decided) => decided,
                    Err(error) => return Some(self.error(&error)),
                };
            let mut db = services.db.write().await;
            let source = audit.write_source();
            let result = {
                let gate = &services.sc_ports;
                let mut writes = sc_port_gate::ScPortWrites::new(audit, gate, &decided);
                let observer: &mut dyn write::WriteCommitObserver = &mut writes;
                write::write_property(
                    &mut db,
                    request,
                    Some(observer),
                    Some(&source),
                    self.command_origin,
                )
            };
            Some(match result {
                Ok((oid, Applied::Written)) => {
                    let settle = &mut effects.settle;
                    commit_written_transition(|| services.event_delivery(), &mut db, oid, settle);
                    // Lock order: database, then a short table read.
                    let capture = services.cov_table.read().await.timed_capture(oid);
                    capture.run(&db);
                    effects.coarse_cov_oids.push(oid);
                    self.simple_ack()
                }
                Ok((_, Applied::Unchanged)) => self.simple_ack(),
                Err(error) => self.error(&error),
            })
        })
    }
}
