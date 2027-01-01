//! Who put a BACnet/SC port's stored values there (#2852, design note
//! §6.6): what a start saved of its configuration gives way to the
//! configuration at the next one, and what an activation saved wins over
//! it, from before it takes effect until it is taken back. What only one of
//! the record's two parts does is `parts`'s.
use super::*;
use crate::policy::FnPolicy;
use bacnet_objects::host::ScPortReads;
use bacnet_objects::network_port::ScPortOrigin::{Changed, Configured};

/// A site whose link was built with [`built_with`], its storage holding
/// `stored`, started.
async fn started(stored: Option<ScPortSnapshot>) -> Site {
    let mut site = site_at_start(Some(built_with()), stored).await;
    site.f.server.start_sc_ports_for_test().await.unwrap();
    site
}

/// [`stored`], as a start saved it of an earlier configuration.
fn stored_at_start() -> ScPortSnapshot {
    let mut earlier = stored();
    (earlier.certificates_origin, earlier.settings_origin) = (Configured, Configured);
    earlier
}

/// Whether a start said that stored values run in place of the
/// configuration's.
fn said_stored_wins(spy: &WarnSpy) -> bool {
    (spy.warnings().iter()).any(|said| {
        said.message.contains("an activation stored differ")
            && said.message.contains("the configured ones are ignored")
    })
}

/// A configuration changed since the last start runs: the record that
/// start saved is not asked about, however little it fits the link's key
/// now, and the new one takes its place. The same record left by an
/// activation runs, and the start says so.
#[tokio::test]
async fn the_configuration_replaces_what_a_start_saved_and_not_what_a_change_did() {
    let (spy, _guard) = WarnSpy::install();
    let mut site = site_at_start(Some(built_with()), Some(stored_at_start())).await;
    let error = (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_INVALID);
    *site.link.refuse_restore.lock().unwrap() = Some(ScPortRefusal::new(error, "another key's"));
    site.f.server.start_sc_ports_for_test().await.unwrap();
    assert_eq!(site.link.restores.load(Ordering::SeqCst), 0);
    assert_eq!(site.file_holds(0).await, built_with().operational);
    assert_eq!(site.store.stored(port()), Some(configured()));
    assert!(!said_stored_wins(&spy), "{:?}", spy.warnings());
    site.stop().await;

    let (spy, _guard) = WarnSpy::install();
    let site = started(Some(stored())).await;
    assert_eq!(site.link.restores.load(Ordering::SeqCst), 1);
    assert_eq!(site.file_holds(0).await, stored().operational_certificate);
    assert_eq!(site.store.stored(port()), Some(stored()), "still a change");
    assert!(said_stored_wins(&spy), "{:?}", spy.warnings());
    site.stop().await;
}

/// Storage that gives back what no start gave it is refused, whoever the
/// record names: a record of the configuration's with something other than
/// certificates in it, and so the certificates a port that lends its hub
/// keeps for a change and doesn't run, which its link never sees.
#[tokio::test]
async fn a_record_no_start_saved_refuses_the_start() {
    let mut garbled = stored_at_start();
    garbled.issuer_certificates[0] = b"not a certificate".to_vec();
    let mut empty = stored_at_start();
    empty.operational_certificate.clear();
    // With no TLS library only a missing certificate shows.
    let garbled = cfg!(feature = "sc-tls").then_some(garbled);
    let wrong = garbled.into_iter().chain([empty]);
    let kept = |record: &ScPortSnapshot| {
        let mut kept = record.clone();
        kept.certificates_origin = Changed;
        (true, kept)
    };
    let cases: Vec<_> = (wrong.flat_map(|record| [kept(&record), (false, record)])).collect();
    for (hub, record) in cases {
        let built = Built {
            hub,
            start: Some((Some(built_with()), Some(record))),
            ..Built::default()
        };
        let mut site = site_built(Some(policy(|_| true)), built).await;
        let said = site.f.server.start_sc_ports_for_test().await.unwrap_err();
        let said = said.to_string();
        assert!(
            said.contains("something other than the certificates"),
            "{said}"
        );
        assert_eq!(site.store.saves(), 0);
        site.stop().await;
    }
}

/// An activation marks the part it changes as a change's, from the save
/// on: a crash before the swap leaves it for the next start to run. Once it
/// is in effect a later start saves it again as a change.
#[tokio::test]
async fn an_activation_marks_what_it_saves_before_it_takes_effect() {
    let site = started(None).await;
    assert_eq!(site.store.stored(port()), Some(configured()));
    assert_eq!(site.write(INITIATE, off()).await, None);
    let pause = &site.f.server.sc_ports.after_save;
    pause.arm();
    tokio::select! {
        reply = site.reinitialize(State::ACTIVATE_CHANGES) => panic!("answered: {reply:?}"),
        () = pause.reached() => {}
    }
    let mut changed = configured();
    (changed.settings_origin, changed.direct_initiate) = (Changed, false);
    assert_eq!(site.store.stored(port()), Some(changed.clone()));
    let db = site.f.server.db.read().await;
    assert_eq!(db.sc_port_snapshot(&port()), Some(configured()));
    drop(db);
    site.stop().await;

    // The next start, on the storage the crash left.
    let site = started(Some(changed.clone())).await;
    let asked = site.link.asked.lock().unwrap().clone().unwrap();
    assert_eq!(asked.direct_initiate, Some(false));
    assert_eq!(site.store.stored(port()), Some(changed));
    site.stop().await;
}

/// A refused activation puts the earlier record back with both its marks,
/// whichever parts a change had put there: a peer's refused setting leaves
/// the settings the configuration's again, and the certificates whoever's
/// they were. So it does on a port that lends its hub, with the
/// certificates that port keeps and doesn't run.
#[tokio::test]
async fn a_roll_back_keeps_both_marks() {
    for hub in [false, true] {
        for marks in [
            (Configured, Configured),
            (Configured, Changed),
            (Changed, Configured),
            (Changed, Changed),
        ] {
            let mut record = stored();
            (record.certificates_origin, record.settings_origin) = marks;
            record.direct_initiate = true;
            let built = Built {
                hub,
                start: Some((Some(built_with()), Some(record))),
                ..Built::default()
            };
            let mut site = site_built(Some(policy(|_| true)), built).await;
            site.f.server.start_sc_ports_for_test().await.unwrap();
            let held = site.store.stored(port()).unwrap();
            assert_eq!((held.certificates_origin, held.settings_origin), marks);
            let certificates = match marks.0 {
                Changed => stored().operational_certificate,
                Configured => built_with().operational,
            };
            assert_eq!(held.operational_certificate, certificates);
            assert_eq!(site.write(INITIATE, off()).await, None);
            site.f.server.config_mut().on_reinitialize = Some(Arc::new(|_, _| {
                Err(Error::protocol(ErrorClass::DEVICE, ErrorCode::OTHER))
            }));
            let saves = site.store.saves();
            assert!(site.reinitialize(State::ACTIVATE_CHANGES).await.is_some());
            assert_eq!(site.store.saves(), saves + 2, "saved, then put back");
            assert_eq!(site.store.stored(port()), Some(held), "{marks:?} {hub}");
            site.stop().await;
        }
    }
}

/// The application's own activation is a change as a peer's is.
#[tokio::test]
async fn the_application_s_activation_is_a_change() {
    let site = started(None).await;
    (site.api().stage(ScPortStage::DirectInitiate(false)).await).unwrap();
    site.api().activate().await.unwrap();
    let held = site.store.stored(port()).unwrap();
    assert_eq!(held.settings_origin, Changed);
    assert_eq!(held.certificates_origin, Configured);
    site.stop().await;
}

/// A port that lends its hub takes the direct-connect settings of a
/// change's record, and none of the configuration's.
#[tokio::test]
async fn a_lent_hub_takes_no_setting_a_start_saved() {
    for (record, initiates) in [(stored_at_start(), true), (stored(), false)] {
        let built = Built {
            hub: true,
            start: Some((Some(built_with()), Some(record))),
            ..Built::default()
        };
        let allow: FnPolicy = policy(|_| true);
        let mut site = site_built(Some(allow), built).await;
        site.f.server.start_sc_ports_for_test().await.unwrap();
        let db = site.f.server.db.read().await;
        let running = db.sc_port_certificates(&port()).cloned();
        drop(db);
        assert_eq!(site.read(INITIATE).await, PropertyValue::Boolean(initiates));
        assert_eq!(running, Some(built_with()));
        site.stop().await;
    }
}

#[path = "sc_port_parts_tests.rs"]
mod parts;
