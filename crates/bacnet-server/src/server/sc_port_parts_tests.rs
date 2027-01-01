//! The two parts of a BACnet/SC port's record, each with its own mark
//! (#2852, design note §6.6; Decision (lead, 2026-12-16)): a change of one
//! leaves the other to the configuration, and the certificates a port that
//! lends its hub keeps outlast what that port runs. Each test takes one
//! port's storage through several starts and looks at what it holds after
//! each.
//!
//! The link here is [`Link`], built to initiate and to accept direct
//! connections: the SC server builder's link has neither function, so over
//! it no peer can activate a setting. What needs only certificates runs
//! through that builder in `live`'s claim tests.
use super::*;
use bacnet_objects::host::ScPortReads;

/// A start of the port on the storage the one before left.
struct Run {
    certificates: ScPortCertificatePems,
    only_accepts: bool,
    hub: bool,
}

impl Run {
    /// A link built with `certificates`, to initiate and accept.
    fn on(certificates: ScPortCertificatePems) -> Self {
        Self {
            certificates,
            only_accepts: false,
            hub: false,
        }
    }

    /// The same, the port lending a hub.
    fn lending(certificates: ScPortCertificatePems) -> Self {
        Self {
            hub: true,
            ..Self::on(certificates)
        }
    }

    /// Start it with `storage` in the port's storage.
    async fn start(self, storage: Option<ScPortSnapshot>) -> Site {
        let built = Built {
            hub: self.hub,
            only_accepts: self.only_accepts,
            start: Some((Some(self.certificates), storage)),
            ..Built::default()
        };
        let mut site = site_built(Some(policy(|_| true)), built).await;
        site.f.server.start_sc_ports_for_test().await.unwrap();
        site
    }
}

impl Site {
    /// What the port's storage holds, in its two parts: what the port
    /// itself says it is to hold by then, so the next save keeps it.
    async fn holds(&self) -> [(ScPortOrigin, Held); 2] {
        let held = self.store.stored(port()).unwrap();
        let db = self.f.server.db.read().await;
        assert_eq!(db.sc_port_snapshot(&port()).as_ref(), Some(&held));
        drop(db);
        let pems = ScPortCertificatePems::new(
            held.operational_certificate.clone(),
            held.issuer_certificates.clone(),
        );
        let enables = [held.direct_initiate, held.direct_accept];
        [
            (held.certificates_origin, Held::Certificates(pems)),
            (held.settings_origin, Held::Settings(enables)),
        ]
    }

    /// The certificates in effect.
    async fn runs(&self) -> ScPortCertificatePems {
        let db = self.f.server.db.read().await;
        db.sc_port_certificates(&port()).unwrap().clone()
    }

    /// Turn direct initiate off, as a peer does, and activate it.
    async fn activate_initiate_off(&self) {
        assert_eq!(self.write(INITIATE, off()).await, None);
        assert_eq!(self.reinitialize(State::ACTIVATE_CHANGES).await, None);
    }

    /// Stop it, and hand on what its storage holds.
    async fn leaves(self) -> Option<ScPortSnapshot> {
        let held = self.store.stored(port());
        self.stop().await;
        held
    }
}

/// One part of a record.
#[derive(Debug, PartialEq)]
enum Held {
    Certificates(ScPortCertificatePems),
    Settings([bool; 2]),
}
use Held::{Certificates, Settings};

/// The certificates of a configuration changed since [`built_with`]:
/// another operational certificate and another CA.
fn reconfigured() -> ScPortCertificatePems {
    ScPortCertificatePems::new(pem("TmV3"), [pem("TmV3Q0E"), Vec::new()])
}

/// The certificates of [`stored`].
fn activated() -> ScPortCertificatePems {
    ScPortCertificatePems::new(
        stored().operational_certificate,
        stored().issuer_certificates,
    )
}

/// [`stored`]'s certificates from a change, beside settings the
/// configuration gave: what a certificate activation alone leaves.
fn activated_alone() -> ScPortSnapshot {
    let mut record = stored();
    (record.settings_origin, record.direct_initiate) = (Configured, true);
    record
}

/// A setting activated on its own doesn't pin the certificates: the next
/// start runs the CA the configuration names by then, says nothing of it,
/// and keeps the setting.
#[tokio::test]
async fn a_setting_activated_alone_leaves_the_certificates_to_the_configuration() {
    let site = Run::on(built_with()).start(None).await;
    site.activate_initiate_off().await;
    let expected = [
        (Configured, Certificates(built_with())),
        (Changed, Settings([false, true])),
    ];
    assert_eq!(site.holds().await, expected);
    let left = site.leaves().await;

    let (spy, _guard) = WarnSpy::install();
    let site = Run::on(reconfigured()).start(left).await;
    let asked = site.link.asked.lock().unwrap().clone().unwrap();
    assert_eq!(asked.certificates, Some(reconfigured()));
    assert_eq!(asked.direct_initiate, Some(false));
    assert_eq!(site.runs().await, reconfigured());
    assert_eq!(site.read(INITIATE).await, off());
    let expected = [
        (Configured, Certificates(reconfigured())),
        (Changed, Settings([false, true])),
    ];
    assert_eq!(site.holds().await, expected);
    let warned = spy.warnings();
    let says = |what: &str| (warned.iter()).any(|said| said.message.contains(what));
    assert!(
        says("the direct-connect settings an activation"),
        "{warned:?}"
    );
    assert!(!says("the certificates an activation"), "{warned:?}");
    site.stop().await;
}

/// The configuration's certificates are judged with the stored setting, as
/// one set, so a refusal there is not laid to storage alone: it names the
/// configuration as what to correct.
#[tokio::test]
async fn a_configuration_refused_with_a_stored_setting_is_named() {
    let mut record = configured();
    (record.settings_origin, record.direct_initiate) = (Changed, false);
    let mut site = site_at_start(Some(reconfigured()), Some(record.clone())).await;
    let error = (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_INVALID);
    *site.link.refuse_restore.lock().unwrap() = Some(ScPortRefusal::new(error, "another key's"));
    let said = site.f.server.start_sc_ports_for_test().await.unwrap_err();
    let said = said.to_string();
    for words in [
        "port 2",
        "another key's",
        "correct the link's configuration",
    ] {
        assert!(said.contains(words), "{said}");
    }
    assert_eq!(site.store.saves(), 0);
    assert_eq!(site.store.stored(port()), Some(record));
    site.stop().await;
}

/// The reverse: a certificate activated on its own doesn't pin the
/// settings. The next start runs it on a link built since not to initiate
/// direct connections, which a record that pinned both would have refused.
#[cfg(feature = "sc-tls")]
#[tokio::test]
async fn a_certificate_activated_alone_leaves_the_settings_to_the_configuration() {
    use bacnet_services::file::{AtomicWriteFileRequest, FileWriteAccessMethod};
    let ca = bacnet_test_pki::Ca::new().pem().into_bytes();
    let site = Run::on(built_with()).start(None).await;
    let mut request = BytesMut::new();
    AtomicWriteFileRequest {
        file_identifier: file(2),
        access: FileWriteAccessMethod::Stream {
            file_start_position: 0,
            file_data: ca.clone(),
        },
    }
    .encode(&mut request);
    let service = ConfirmedServiceChoice::ATOMIC_WRITE_FILE;
    let reply = dispatch(&site.f.server, service, request.freeze()).await;
    assert!(matches!(reply, Apdu::ComplexAck(_)), "{reply:?}");
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    let mut with_ca = built_with();
    with_ca.issuers[1] = ca;
    let expected = [
        (Changed, Certificates(with_ca.clone())),
        (Configured, Settings([true, true])),
    ];
    assert_eq!(site.holds().await, expected);
    let left = site.leaves().await;

    let narrowed = Run {
        only_accepts: true,
        ..Run::on(reconfigured())
    };
    let site = narrowed.start(left).await;
    let asked = site.link.asked.lock().unwrap().clone().unwrap();
    assert_eq!(asked.direct_initiate, Some(false));
    assert_eq!(site.runs().await, with_ca);
    let expected = [
        (Changed, Certificates(with_ca)),
        (Configured, Settings([false, true])),
    ];
    assert_eq!(site.holds().await, expected);
    site.stop().await;
}

/// A port that lends its hub, with certificates a change stored before it
/// did: its start's save and a setting activated there both leave those in
/// storage, still a change's, though it runs its link's, so they run again
/// once the port lends no hub. What the activation says is in effect is
/// what runs.
#[tokio::test]
async fn a_lent_hub_s_storage_keeps_the_certificates_a_change_stored() {
    let (spy, _guard) = WarnSpy::install_at(tracing::Level::INFO);
    let site = (Run::lending(built_with()))
        .start(Some(activated_alone()))
        .await;
    assert_eq!(site.link.restores.load(Ordering::SeqCst), 0, "its own set");
    assert_eq!(site.store.saves(), 1);
    let kept = (Changed, Certificates(activated()));
    let expected = [kept, (Configured, Settings([true, true]))];
    assert_eq!(site.holds().await, expected);
    assert_eq!(site.runs().await, built_with());

    site.activate_initiate_off().await;
    let kept = (Changed, Certificates(activated()));
    let settings = || (Changed, Settings([false, true]));
    assert_eq!(site.holds().await, [kept, settings()]);
    assert_eq!(site.runs().await, built_with());
    let in_effect = crate::server::sc_port_start::in_effect;
    let said = format!("{:?}", spy.warnings());
    assert!(said.contains(&in_effect(&built_with())), "{said}");
    assert!(!said.contains(&in_effect(&activated())), "{said}");
    let left = site.leaves().await;

    // Another start that lends the hub, on a configuration changed since.
    let site = Run::lending(reconfigured()).start(left).await;
    let kept = (Changed, Certificates(activated()));
    assert_eq!(site.holds().await, [kept, settings()]);
    assert_eq!(site.runs().await, reconfigured());
    let left = site.leaves().await;

    let site = Run::on(reconfigured()).start(left).await;
    assert_eq!(site.runs().await, activated());
    let runs = (Changed, Certificates(activated()));
    assert_eq!(site.holds().await, [runs, settings()]);
    site.stop().await;
}

/// Without certificates a change stored, the same port's storage holds its
/// link's, as the configuration's, through its start and a setting
/// activated there: a CA taken out of the configuration later is gone from
/// the next start on, hub or none.
#[tokio::test]
async fn a_lent_hub_s_storage_marks_the_link_s_certificates_as_the_configuration_s() {
    let site = Run::lending(built_with()).start(None).await;
    let own = || (Configured, Certificates(built_with()));
    assert_eq!(
        site.holds().await,
        [own(), (Configured, Settings([true, true]))]
    );
    site.activate_initiate_off().await;
    let settings = || (Changed, Settings([false, true]));
    assert_eq!(site.holds().await, [own(), settings()]);
    let left = site.leaves().await;

    for run in [Run::lending(reconfigured()), Run::on(reconfigured())] {
        let site = run.start(left.clone()).await;
        assert_eq!(site.runs().await, reconfigured());
        let now = (Configured, Certificates(reconfigured()));
        assert_eq!(site.holds().await, [now, settings()]);
        site.stop().await;
    }
}
