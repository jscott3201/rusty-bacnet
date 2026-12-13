//! A server built without `sc-tls` has no TLS library to judge what is
//! written to a certificate File of a BACnet/SC port (#2852, design note
//! §6.14), so it takes none: with a policy that allows everything, a
//! well-framed block is refused with SERVICES / FILE_ACCESS_DENIED, the
//! policy unasked, and the File stays as it was. (No link of this stack
//! exists in such a build; the port here stands for one an application's
//! own transport would publish.)
#![cfg(not(feature = "sc-tls"))]
use super::*;
use bacnet_services::file::{AtomicWriteFileRequest, FileWriteAccessMethod};

#[tokio::test]
async fn a_server_without_a_tls_library_takes_no_certificate() {
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let site = site(Some(policy(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        true
    })))
    .await;
    let files = bacnet_objects::network_port::ScCertificateFiles::DEFAULT.instances();
    let pem = b"-----BEGIN CERTIFICATE-----\nbmV3\n-----END CERTIFICATE-----\n";
    for instance in &files[..3] {
        let file = oid(ObjectType::FILE, *instance);
        let mut wire = BytesMut::new();
        AtomicWriteFileRequest {
            file_identifier: file,
            access: FileWriteAccessMethod::Stream {
                file_start_position: 0,
                file_data: pem.to_vec(),
            },
        }
        .encode(&mut wire);
        let service = ConfirmedServiceChoice::ATOMIC_WRITE_FILE;
        let reply = dispatch(&site.f.server, service, wire.freeze()).await;
        let denied = (ErrorClass::SERVICES, ErrorCode::FILE_ACCESS_DENIED);
        assert_eq!(code(&reply), Some(denied), "File {instance}");
        let db = site.f.server.db.read().await;
        let storage = db.get(&file).unwrap().file_storage().unwrap();
        assert!(storage.read_stream(0, 9).unwrap().data.is_empty());
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0, "the policy is not asked");
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(false));
    site.stop().await;
}
