//! AtomicWriteFile to a certificate File of a BACnet/SC port (#2852,
//! design note §6.7): the decision made ahead of the write guard, and the
//! write made under it with the gate's token
//! ([`sc_port_gate`](super::sc_port_gate)).
//!
//! What such a File holds becomes the device's identity or its trust at
//! the next activation, so the File lends no storage a handler could
//! write: the octets go in through the database method that takes a
//! token, or the request is refused. Nothing here logs, counts or
//! records an octet of what is written.

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::file::FileWriteStart;
use bacnet_objects::network_port::ScCertificateWrite;
use bacnet_services::file::AtomicWriteFileRequest;
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

use super::request_services::RequestServices;
use super::sc_port_gate::{Asker, ScPortWrites};

/// The decisions for an AtomicWriteFile on a server that holds a
/// BACnet/SC port, made after `authorize_mutation` allowed the request:
/// the one change it would make to a certificate File of a port that
/// takes it now, decided, or none. The read guard is gone before the
/// policy is asked.
///
/// A request that is no such change now gets empty decisions all the
/// same, so its target is still judged under the guard: a File whose port
/// began to take changes meanwhile refuses it as undecided.
pub(in crate::server) async fn decide_file_write<T: TransportPort + 'static>(
    services: &RequestServices<T>,
    asker: Asker<'_>,
    service_request: &[u8],
) -> ScPortWrites {
    let gate = &services.sc_ports;
    let found = match AtomicWriteFileRequest::decode(service_request) {
        Ok(request) => {
            let file = request.file_identifier;
            let db = services.db.read().await;
            (db.sc_certificate_file_internal(&file)).map(|target| (file, None, target))
        }
        Err(_) => None,
    };
    #[cfg(test)]
    gate.after_recognition.wait().await;
    let mut decided = Vec::new();
    if let Some(found) = found {
        decided.extend(gate.decide(&asker, found).await);
    }
    ScPortWrites::new(gate, decided)
}

impl ScPortWrites {
    /// Under the write guard, for the stream write of an AtomicWriteFile
    /// that passed the handler's checks: judge `file` again, as the
    /// database stands now, and make or refuse the write to a certificate
    /// File of a BACnet/SC port. `None` for any other File, which its own
    /// storage takes. The position written at.
    #[inline(never)]
    pub(in crate::server) fn commit_file(
        &self,
        db: &mut ObjectDatabase,
        file: ObjectIdentifier,
        start: FileWriteStart,
        data: &[u8],
    ) -> Option<Result<u64, Error>> {
        let target = db.sc_certificate_file_internal(&file)?;
        if target.hub_lent {
            self.gate.refuse_hub_lent(&target);
            return Some(Err(Error::protocol(
                ErrorClass::SERVICES,
                ErrorCode::FILE_ACCESS_DENIED,
            )));
        }
        let write = ScCertificateWrite::Stream { start, data };
        Some(
            self.token((file, None, target))
                .and_then(|token| db.apply_sc_certificate_write_internal(token, &file, write)),
        )
    }
}
