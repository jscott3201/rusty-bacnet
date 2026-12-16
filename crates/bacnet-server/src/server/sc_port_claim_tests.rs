//! What a claim of protocol revision 24 needs of a server with a BACnet/SC
//! port (#2852, design note §4.3), at the whole start of a server on a link
//! it was given running: each missing piece refuses the start alone, in
//! its own words, and with every piece there it starts, the port's
//! certificate Files and signing request served and its changes activated.
//! The same refusals before a builder's first dial are the live tests'.
use super::*;
use bacnet_types::protocol_revision::ProtocolRevision as Claim;

/// What a start at `claimed` is given beyond what the claim needs, and the
/// link it starts on.
async fn start_at(
    claimed: Claim,
    ports: &[(u32, u32)],
    lends: bool,
    change: impl FnOnce(&mut ServerConfig, &Link),
) -> (
    Result<BACnetServer<TestTransport>, StartError>,
    Arc<Link>,
    tokio::sync::mpsc::Sender<bacnet_transport::port::ReceivedNpdu>,
) {
    let mut identity = DeviceIdentity::new(2852, 0)
        .unwrap()
        .with_device_uuid(UUID)
        .with_protocol_revision(claimed);
    for &(instance, files) in ports {
        let files = ScCertificateFiles {
            operational: files,
            issuers: [files + 1, files + 2],
            signing_request: files + 3,
        };
        let profile = bacnet_objects::network_port::ScPortProfile::default();
        let entry = NetworkPortEntry::sc(instance, 10 * instance, VMAC)
            .with_sc_profile(profile.with_certificate_files(files));
        identity = identity.with_network_port(entry).unwrap();
    }
    let db = build_database_with_extra(&identity, Vec::new()).unwrap();
    let link = Arc::new(Link::default());
    let mut config = ServerConfig {
        device: identity,
        sc_port_persistence: Some(Arc::new(Store::default())),
        on_reinitialize: Some(Arc::new(|_, _| Ok(()))),
        ..Default::default()
    };
    change(&mut config, &link);
    let (inbound, rx) = tokio::sync::mpsc::channel(4);
    let mut transport = TestTransport::builder().local_mac(&VMAC).inbound(rx);
    transport = match lends {
        true => {
            let lent: Arc<dyn ScPortStatus> = link.clone();
            transport.data_link(DataLink::Sc).sc_port_status(lent)
        }
        false => transport.data_link(DataLink::Bip),
    };
    let started = BACnetServer::start(config, db, transport.build()).await;
    (started, link, inbound)
}

/// Port 2, on its default Files.
const ONE: &[(u32, u32)] = &[(2, ScCertificateFiles::DEFAULT.operational)];

/// Names the certificates every link below runs on, but the one that
/// names none.
fn names_certificates(_: &mut ServerConfig, link: &Link) {
    link.built_with.set(built_with()).unwrap();
}

/// Everything the claim needs: the server starts at 24, its port's Files
/// hold the link's certificates and the request it signed, and changes
/// can be activated. At 23 the same device starts without any of it.
#[tokio::test]
async fn a_server_with_every_piece_starts_at_24() {
    let (started, link, _inbound) = start_at(Claim::R24, ONE, true, names_certificates).await;
    let mut server = started.unwrap();
    assert_eq!(server.sc_port_activation(), ScPortActivation::Activates);
    let holds = async |index: usize| {
        let db = server.db.read().await;
        let data = db.get(&file(index)).unwrap().file_storage().unwrap();
        data.read_stream(0, 1 << 16).unwrap().data
    };
    assert_eq!(holds(0).await, built_with().operational);
    assert_eq!(holds(3).await, link.signing_request().unwrap());
    server.stop().await.unwrap();

    let bare = |config: &mut ServerConfig, link: &Link| {
        config.sc_port_persistence = None;
        config.on_reinitialize = None;
        link.stays_down.store(true, Ordering::SeqCst);
        link.split_second.store(true, Ordering::SeqCst);
        link.no_request.store(true, Ordering::SeqCst);
    };
    let (started, _link, _inbound) = start_at(Claim::R23, ONE, true, bare).await;
    let mut server = started.unwrap();
    assert_eq!(server.sc_port_activation(), ScPortActivation::NotConfigured);
    server.stop().await.unwrap();
}

/// Each piece missing alone refuses the start, naming the port, the claim
/// and the piece, and hands the database back; storage is not written.
#[tokio::test]
async fn each_missing_piece_refuses_the_start_at_24_alone() {
    type Change = fn(&mut ServerConfig, &Link);
    let certificates: fn(&Link) = |link| link.built_with.set(built_with()).unwrap();
    let cases: [(&str, Change); 7] = [
        ("has no storage for the port", |config, _| {
            config.sc_port_persistence = None;
        }),
        ("has no ReinitializeDevice handler", |config, _| {
            config.on_reinitialize = None;
        }),
        ("its link does not reconnect", |_, link| {
            link.stays_down.store(true, Ordering::SeqCst);
        }),
        ("the heartbeat interval is 30.5s", |_, link| {
            link.split_second.store(true, Ordering::SeqCst);
        }),
        ("a secp256k1 key signs no request", |_, link| {
            link.no_request.store(true, Ordering::SeqCst);
        }),
        ("the link names no certificates it runs", |_, link| {
            // Asked for before the request, which this link would sign.
            assert!(link.built_with.get().is_none());
        }),
        ("its link can't put changes into effect", |_, link| {
            link.fixed.store(true, Ordering::SeqCst);
        }),
    ];
    for (why, change) in cases {
        let store = Arc::new(Store::default());
        let kept = store.clone();
        let (started, _link, _inbound) = start_at(Claim::R24, ONE, true, move |config, link| {
            config.sc_port_persistence = Some(kept);
            if !why.contains("names no certificates") {
                certificates(link);
            }
            change(config, link);
        })
        .await;
        let (error, db) = started
            .err()
            .unwrap_or_else(|| panic!("{why}"))
            .into_parts();
        let said = error.to_string();
        assert!(
            said.contains("BACnet/SC port 2 can't claim protocol revision 24"),
            "{said}"
        );
        assert!(said.contains(why), "{said}");
        assert!(db.is_some(), "{why}: the database comes back");
        assert_eq!(store.saves(), 0, "{why}");
    }
}

/// Storage that can never make a save durable refuses the claim on a link
/// that was running before the server's start, which no check before a
/// dial saw, and hands the database back. A save that fails for now does
/// not: the server starts, its port read-only. At 23 neither is asked.
#[tokio::test]
async fn storage_that_can_never_keep_a_change_refuses_the_start_at_24() {
    let never: fn() -> Store = || Store::never_durable("the medium is a ROM");
    let full: fn() -> Store = || {
        let store = Store::default();
        store.fail(&[1]);
        store
    };
    let start = async |claimed, store: Store| {
        let store = Arc::new(store);
        let given = store.clone();
        let started = start_at(claimed, ONE, true, |config, link| {
            config.sc_port_persistence = Some(given);
            names_certificates(config, link);
        });
        (started.await, store)
    };

    let ((started, _link, _inbound), store) = start(Claim::R24, never()).await;
    let (error, db) = started.err().expect("refused").into_parts();
    let said = error.to_string();
    for part in [
        "BACnet/SC port 2 can't claim protocol revision 24",
        "can never make a save durable (the medium is a ROM)",
        "give the server other storage",
        "revision 23",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(db.is_some(), "the database comes back");
    assert_eq!(store.saves(), 1);

    let ((started, _link, _inbound), _store) = start(Claim::R24, full()).await;
    let mut server = started.unwrap();
    let ScPortActivation::StorageRefused { error, .. } = server.sc_port_activation() else {
        panic!("{:?}", server.sc_port_activation());
    };
    assert!(error.contains("the disk is full"), "{error}");
    server.stop().await.unwrap();

    for store in [never(), full()] {
        let ((started, _link, _inbound), store) = start(Claim::R23, store).await;
        started.unwrap().stop().await.unwrap();
        assert_eq!(store.saves(), 0);
    }
}

/// A port on no link of the server's own (a B/IP device that declares one)
/// and two ports of one link can't have their changes put into effect.
#[tokio::test]
async fn a_port_with_no_link_of_its_own_is_refused_at_24() {
    let two: &[(u32, u32)] = &[(2, 2000), (3, 3000)];
    for (ports, lends, why) in [
        (
            ONE,
            false,
            "not the port of the server's own BACnet/SC link",
        ),
        (two, true, "another BACnet/SC port shares its link"),
    ] {
        let (started, _link, _inbound) =
            start_at(Claim::R24, ports, lends, names_certificates).await;
        let said = started.err().unwrap().error().to_string();
        assert!(said.contains(why), "{said}");
        let (started, _link, _inbound) =
            start_at(Claim::R23, ports, lends, names_certificates).await;
        started.unwrap().stop().await.unwrap();
    }
}
