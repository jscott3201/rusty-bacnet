//! The application's certificates through its port API (#2852, design
//! note §6.4, §6.10 and §6.11), with a link that checks and prepares
//! through its TLS library: the octets are judged by that library before
//! the guard, as a peer's are, a validation and an activation are its
//! verdicts, and the activation's Audit record names the SHA-256 of each
//! certificate in effect, read from the port's copy in effect, by either
//! route.
use super::*;
use crate::sc_port_change::{ScPortApiError, ScPortStage};

/// The lower-case hex SHA-256 of the certificate in `pem`, as the record
/// names it.
fn sha256(pem: &[u8]) -> String {
    let digest = bacnet_transport::sc_tls::certificate_sha256(pem).unwrap();
    digest.iter().map(|octet| format!("{octet:02x}")).collect()
}

impl Site {
    /// The comment of the last GENERAL record.
    async fn activation_comment(&self) -> (String, Option<(ErrorClass, ErrorCode)>) {
        let records = self.records().await;
        let general =
            |record: &&BACnetAuditNotification| record.operation == AuditOperation::GENERAL;
        let record = records.iter().rfind(general).unwrap();
        (record.target_comment.clone().unwrap(), record.result)
    }
}

/// Octets the TLS library does not take as one certificate are refused
/// before the guard, as a peer's are, and the File keeps what it held;
/// the refusal is audited as the failed write of the File's data. A
/// certificate it takes replaces what the File held and waits.
#[tokio::test]
async fn the_tls_library_judges_what_the_application_stages() {
    let ca = Ca::new();
    let leaf = ca.leaf(Spec::names(["node"]));
    let site = tls_site(&ca, &leaf).await;
    let held = site.data(file(0)).await;
    let key = leaf.key().pem().replace("PRIVATE KEY", "CERTIFICATE");
    let relabelled = ScPortStage::OperationalCertificate(key.into_bytes());
    let refused = site.api().stage(relabelled).await.unwrap_err();
    let ScPortApiError::Refused(refused) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(bacnet_device_core::reply::error_fields(&refused), MALFORMED);
    let long = vec![b'x'; bacnet_types::sc_port::MAX_CERTIFICATE_PEM_OCTETS + 1];
    let long = site.api().stage(ScPortStage::OperationalCertificate(long));
    let ScPortApiError::Refused(long) = long.await.unwrap_err() else {
        panic!("refused as too long");
    };
    let full = (ErrorClass::OBJECT, ErrorCode::FILE_FULL);
    assert_eq!(bacnet_device_core::reply::error_fields(&long), full);
    assert_eq!(site.data(file(0)).await, held);
    assert!(!site.pending().await);
    let records = site.records().await;
    assert_eq!(records.len(), 2, "{records:?}");
    for record in &records {
        assert_eq!(record.target_object, Some(file(0)));
        assert!(record.result.is_some(), "{record:?}");
    }

    let reissued = ca.certify(leaf.key(), Spec::names(["node"]));
    let pem = reissued.pem().into_bytes();
    let staged = ScPortStage::OperationalCertificate(pem.clone());
    site.api().stage(staged).await.unwrap();
    assert_eq!(site.data(file(0)).await, pem);
    assert!(site.pending().await);
    let success = (ErrorClass::OBJECT, ErrorCode::SUCCESS);
    assert_eq!(site.api().validate().await.unwrap().result, success);
    // An empty issuer slot is emptied again: nothing waits for it.
    let second = ScPortStage::IssuerCertificate {
        slot: 2,
        pem: Vec::new(),
    };
    site.api().stage(second).await.unwrap();
    site.stop().await;
}

/// The link's verdict decides: a certificate the operational key did not
/// sign is refused at the validation and at the activation, nothing is
/// saved, and the record of the refusal names what is still in effect.
/// The one that fits is activated, and the record names it: the digests
/// come from the copy in effect, never from what was staged.
#[tokio::test]
async fn an_activation_record_names_what_is_in_effect() {
    let ca = Ca::new();
    let leaf = ca.leaf(Spec::names(["node"]));
    let site = tls_site(&ca, &leaf).await;
    let issuer = sha256(ca.pem().as_bytes());
    let first = sha256(leaf.pem().as_bytes());

    let stranger = ca.leaf(Spec::names(["node"]));
    let foreign = ScPortStage::OperationalCertificate(stranger.pem().into_bytes());
    site.api().stage(foreign).await.unwrap();
    let unknown_key = (ErrorClass::SECURITY, ErrorCode::UNKNOWN_CERTIFICATE_KEY);
    assert_eq!(site.api().validate().await.unwrap().result, unknown_key);
    assert!(site.api().activate().await.is_err());
    assert_eq!(site.store.saves(), 0);
    let (comment, result) = site.activation_comment().await;
    assert!(result.is_some());
    assert!(
        comment.contains(&format!("operational {first}")),
        "{comment}"
    );
    assert!(
        !comment.contains(&sha256(stranger.pem().as_bytes())),
        "{comment}"
    );

    let reissued = ca.certify(leaf.key(), Spec::names(["node"]));
    let staged = ScPortStage::OperationalCertificate(reissued.pem().into_bytes());
    site.api().stage(staged).await.unwrap();
    site.api().activate().await.unwrap();
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    let (comment, result) = site.activation_comment().await;
    assert_eq!(result, None);
    let second = sha256(reissued.pem().as_bytes());
    let named = format!("SHA-256 in effect: operational {second}, issuer 1 {issuer}, issuer 2 -");
    assert!(comment.ends_with(&named), "{comment}");

    // A peer's ReinitializeDevice is recorded the same way.
    let again = ca.certify(leaf.key(), Spec::names(["node"]));
    site.replace_operational(&again.pem()).await;
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    let (comment, _) = site.activation_comment().await;
    let third = sha256(again.pem().as_bytes());
    assert!(
        comment.contains(&format!("operational {third}")),
        "{comment}"
    );
    site.stop().await;
}

/// A port that lends a hub takes no certificate from the application
/// either: the hub's are changed through its own configuration.
#[tokio::test]
async fn a_port_that_lends_a_hub_takes_no_certificate() {
    let built = Built {
        hub: true,
        pems: published(),
        ..Built::default()
    };
    let site = site_built(None, built).await;
    let pem = certificate("operational");
    let refused = site.api().stage(ScPortStage::OperationalCertificate(pem));
    let refused = refused.await.unwrap_err();
    assert!(
        matches!(refused, ScPortApiError::HubLent { instance: 2 }),
        "{refused:?}"
    );
    assert!(!site.pending().await);
    site.stop().await;
}

/// The activation's GENERAL record, naming three digests, fits a 480-octet
/// APDU, the smallest a BACnet/SC device would plausibly take, confirmed or
/// not: a record that did not fit would be dropped when it is encoded.
#[tokio::test]
async fn an_activation_record_with_three_digests_fits_a_small_apdu() {
    let ca = Ca::new();
    let leaf = ca.leaf(Spec::names(["node"]));
    let site = tls_site(&ca, &leaf).await;
    let other = Ca::new().pem().into_bytes();
    let second = ScPortStage::IssuerCertificate {
        slot: 2,
        pem: other,
    };
    site.api().stage(second).await.unwrap();
    let reissued = ca.certify(leaf.key(), Spec::names(["node"]));
    let staged = ScPortStage::OperationalCertificate(reissued.pem().into_bytes());
    site.api().stage(staged).await.unwrap();
    site.api().activate().await.unwrap();
    let records = site.records().await;
    let general = |record: &&BACnetAuditNotification| record.operation == AuditOperation::GENERAL;
    let mut record = records.iter().rfind(general).unwrap().clone();
    assert!(
        !record.target_comment.as_ref().unwrap().contains(" -"),
        "{record:?}"
    );
    // The longest instance a port can have.
    let comment = record.target_comment.take().unwrap();
    record.target_comment = Some(comment.replace("Port 2:", "Port 4194302:"));
    for confirmed in [true, false] {
        let encoded =
            crate::server::audit_reporter::encode_notification(&record, confirmed, 480, 0);
        assert!(encoded.is_some(), "{} octets", comment.len());
    }
    site.stop().await;
}
