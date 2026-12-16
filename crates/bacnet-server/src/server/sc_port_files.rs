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
use bacnet_services::file::{AtomicWriteFileRequest, FileWriteAccessMethod};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::sc_port::MAX_CERTIFICATE_PEM_OCTETS;

use super::request_services::RequestServices;
use super::sc_port_gate::{Answer, Asker, Decided, ScPortWrites};

/// Why `data`, written to a certificate File, is refused whatever the
/// policy would say; none when the policy is to be asked. The length is
/// judged first, so nothing longer than a File holds is parsed.
///
/// The object checks a block's label and framing only. Whether the block
/// is a certificate is the TLS library's to say
/// ([`is_port_certificate`](bacnet_transport::sc_tls::is_port_certificate)):
/// a private key under a certificate label is refused here, before it is
/// stored where any peer reads it back.
#[cfg(feature = "sc-tls")]
pub(super) fn unfit(data: &[u8]) -> Option<(Answer, &'static str)> {
    if data.len() > MAX_CERTIFICATE_PEM_OCTETS {
        Some((Answer::TooLong, "more octets than a certificate File holds"))
    } else if !bacnet_transport::sc_tls::is_port_certificate(data) {
        let reason = "the TLS library does not take the octets as one certificate";
        Some((Answer::NotACertificate, reason))
    } else {
        None
    }
}

/// Without `sc-tls` this server has no TLS library to judge what is
/// written, so it takes no certificate at all. (Such a build has no
/// BACnet/SC link of this stack's; only a transport of the application's
/// own could publish a port that takes changes.)
#[cfg(not(feature = "sc-tls"))]
pub(super) fn unfit(data: &[u8]) -> Option<(Answer, &'static str)> {
    if data.len() > MAX_CERTIFICATE_PEM_OCTETS {
        Some((Answer::TooLong, "more octets than a certificate File holds"))
    } else {
        let reason = "this server is built without sc-tls and cannot judge a certificate";
        Some((Answer::Unjudged, reason))
    }
}

/// The decisions for an AtomicWriteFile that names a certificate File of
/// a BACnet/SC port held ([`ScPortGate::names_certificate_file`]), made
/// after `authorize_mutation` allowed the request: the one change it
/// would make to a File whose port takes it now, decided, or none. The
/// read guard is gone before the octets are judged and the policy asked.
///
/// The policy is asked only about a write that could be made: a stream
/// write, to a port that lends no hub, of octets the TLS library takes
/// as one certificate. Anything else is answered without it, and the
/// log says why.
///
/// A request that is no such change now gets empty decisions all the
/// same, so its target is still judged under the guard: a File whose port
/// began to take changes meanwhile refuses it as undecided.
///
/// [`ScPortGate::names_certificate_file`]: super::sc_port_gate::ScPortGate::names_certificate_file
pub(in crate::server) async fn decide_file_write<T: TransportPort + 'static>(
    services: &RequestServices<T>,
    asker: Asker<'_>,
    service_request: &[u8],
) -> ScPortWrites {
    let gate = &services.sc_ports;
    let request = AtomicWriteFileRequest::decode(service_request).ok();
    let found = match &request {
        Some(request) => {
            let file = request.file_identifier;
            let target = services.db.read().await.sc_certificate_file_internal(&file);
            target.map(|target| (file, None, target))
        }
        None => None,
    };
    #[cfg(test)]
    gate.after_recognition.wait().await;
    let mut decided = Vec::new();
    let data = request.as_ref().and_then(|request| match &request.access {
        FileWriteAccessMethod::Stream { file_data, .. } => Some(file_data.as_slice()),
        // A stream File takes no records: the handler refuses.
        FileWriteAccessMethod::Record { .. } => None,
    });
    if let (Some(found), Some(data)) = (found, data) {
        let (written, property, target) = found;
        if target.hub_lent {
            // The File reads Read_Only FALSE, and a local rule refuses
            // every write to it (Decision (maintainer, 2026-12-07)):
            // `commit_file` does, and says why, with no policy asked.
        } else if let Some((answer, reason)) = unfit(data) {
            gate.refuse_unasked(&target, reason);
            decided.push(Decided {
                written,
                property,
                target,
                answer,
                verdict: None,
            });
        } else {
            decided.extend(gate.decide(&asker, found).await);
        }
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
                .and_then(|(token, _)| db.apply_sc_certificate_write_internal(token, &file, write)),
        )
    }
}
