//! Activation of written certificates through the TLS library (#2852,
//! design note §6.5, §6.6 and §6.11), with a link that checks and
//! prepares as the real one will: through the candidate
//! (`ScNodeTlsConfig::prepare_port_changes`), by the system clock.
use super::*;
use bacnet_encoding::constructed::sc_port::decode_health;
use bacnet_objects::clock::{ClockFrame, ClockReader};
use bacnet_test_pki::{Ca, Leaf, Spec};
use bacnet_transport::sc_tls::ScNodeTlsConfig;
use bacnet_types::primitives::{Date, Time};

/// A Device clock a peer has set to 15 June 2000.
struct InTheYear2000;

impl ClockReader for InTheYear2000 {
    fn read_clock(&self) -> Option<ClockFrame> {
        Some(ClockFrame {
            local_date: Date {
                year: 100,
                month: 6,
                day: 15,
                day_of_week: 4,
            },
            local_time: Time {
                hour: 12,
                minute: 0,
                second: 0,
                hundredths: 0,
            },
            utc_offset: 0,
            daylight_savings_status: false,
        })
    }
}

/// A site whose link runs on `leaf` under `ca`, its Files holding them.
async fn tls_site(ca: &Ca, leaf: &Leaf) -> Site {
    let tls = ScNodeTlsConfig::from_der(vec![ca.der()], vec![leaf.der()], leaf.key().der());
    let built = Built {
        pems: ScCertificatePems {
            operational: Some(leaf.pem().into_bytes()),
            issuers: [Some(ca.pem().into_bytes()), None],
            signing_request: None,
        },
        ..Built::default()
    };
    let site = site_built(Some(policy(|_| true)), built).await;
    assert!(site.link.tls.set(tls.unwrap()).is_ok());
    site
}

impl Site {
    /// Replace the operational certificate's File with `pem`.
    async fn replace_operational(&self, pem: &str) {
        assert_eq!(site_write(self, file(0)).await, None);
        assert_eq!(self.put(file(0), pem.as_bytes()).await, None);
    }

    /// VALIDATE_CHANGES, and the verdict recorded.
    async fn validation(&self) -> (ErrorClass, ErrorCode) {
        assert_eq!(self.command(Command::VALIDATE_CHANGES).await, None);
        let read = self.read(PropertyIdentifier::COMMAND_VALIDATION_RESULT);
        let PropertyValue::ApplicationData(octets) = read.await else {
            panic!("a BACnetHealth");
        };
        decode_health(&octets, 0).unwrap().0.result
    }
}

async fn site_write(site: &Site, file: ObjectIdentifier) -> Option<(ErrorClass, ErrorCode)> {
    site.write_to(file, SIZE, PropertyValue::Unsigned(0)).await
}

/// §6.9 and §6.11: certificate dates are the system clock's to judge,
/// never the BACnet clock a peer may set. With the Device's clock set to
/// 2000, a certificate valid only during 2000 is refused as expired, at
/// the validation and at the activation, and nothing is saved; one valid
/// from 2020, not yet valid by the Device's clock, is activated.
#[tokio::test]
async fn the_device_clock_judges_no_certificate_date() {
    let ca = Ca::new();
    let leaf = ca.leaf(Spec::names(["node"]));
    let site = tls_site(&ca, &leaf).await;
    (site.f.server.db.write().await).set_clock_reader(Some(Arc::new(InTheYear2000)));

    let of_2000 = ca.certify(leaf.key(), Spec::names(["node"]).expired());
    site.replace_operational(&of_2000.pem()).await;
    let expired = (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_EXPIRED);
    assert_eq!(site.validation().await, expired);
    let invalid = (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA);
    assert_eq!(
        site.reinitialize(State::ACTIVATE_CHANGES).await,
        Some(invalid)
    );
    assert_eq!(site.store.saves(), 0);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);

    let from_2020 = Spec::names(["node"]).valid((2020, 1, 1), (4000, 1, 1));
    let current = ca.certify(leaf.key(), from_2020);
    site.replace_operational(&current.pem()).await;
    let success = (ErrorClass::OBJECT, ErrorCode::SUCCESS);
    assert_eq!(site.validation().await, success);
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    let stored = site.store.stored(port()).unwrap();
    assert_eq!(stored.operational_certificate, current.pem().into_bytes());
    site.stop().await;
}

/// §6.6 and §6.11: storage holds the certificates in PEM and the two
/// settings, never a key: the link holds its key, and nothing of it
/// reaches storage, the snapshot's `Debug` output or the log.
#[tokio::test]
async fn storage_holds_certificates_and_never_the_key() {
    let (spy, _guard) = crate::server::warn_spy::WarnSpy::install();
    let ca = Ca::new();
    let leaf = ca.leaf(Spec::names(["node"]));
    let site = tls_site(&ca, &leaf).await;
    let reissued = ca.certify(leaf.key(), Spec::names(["node"]));
    site.replace_operational(&reissued.pem()).await;
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    let stored = site.store.stored(port()).unwrap();
    assert_eq!(stored.operational_certificate, reissued.pem().into_bytes());
    assert_eq!(stored.issuer_certificates[0], ca.pem().into_bytes());
    let key = leaf.key().der();
    let key = key.secret_der();
    let mut kept = stored.operational_certificate.clone();
    stored
        .issuer_certificates
        .iter()
        .for_each(|pem| kept.extend(pem));
    assert!(!String::from_utf8_lossy(&kept).contains("PRIVATE KEY"));
    assert!(!kept.windows(key.len()).any(|window| window == key));
    let shown = format!("{stored:?}");
    assert!(!shown.contains("BEGIN"), "{shown}");
    let warned = format!("{:?}", spy.warnings());
    assert!(!warned.contains("BEGIN"), "{warned}");
    site.stop().await;
}

#[path = "sc_port_api_tls_tests.rs"]
mod api;
