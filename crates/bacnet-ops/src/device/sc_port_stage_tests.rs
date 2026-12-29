//! A certificate's stage where it stops (#2852): before anything is sent
//! when the port was read elsewhere or the certificate's write could not
//! go, and with the File's state not known when a request goes unanswered
//! or draws an Abort. On the in-memory link (`test_bus`), against devices
//! with plain stream Files; the whole flow against a device at revision 24
//! is `bacnet-integration-tests`' `sc_port_certificates`.

use std::time::Duration;

use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::device_identity::{DeviceIdentity, build_database_with_extra};
use bacnet_objects::file::FileObject;
use bacnet_objects::traits::BACnetObject;
use bacnet_server::server::BACnetServer;
use bacnet_test_pki::{Ca, Spec};
use bacnet_transport::test_transport::{SendLog, TestTransport};
use bacnet_types::enums::{ConfirmedServiceChoice, EngineeringUnits, ObjectType};
use bacnet_types::error::RemoteError;
use bacnet_types::primitives::ObjectIdentifier;

use super::routed_tests::Routed;
use super::test_bus::{Bus, N, TurnAway, at, client, mac, name_of, requests, settle, stop};
use super::{Answer, DeviceAddress, QUIET};
use crate::client::RESOLVE_WAIT;
use crate::error::OpsError;
use crate::limits::{Overlay, TogetherError, TogetherOptions};
use crate::sc_port::{CertificateSlot, ScPortFault, ScPortFiles};

const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;
const WRITE: ConfirmedServiceChoice = ConfirmedServiceChoice::WRITE_PROPERTY;
const AWF: ConfirmedServiceChoice = ConfirmedServiceChoice::ATOMIC_WRITE_FILE;
const SLOT: CertificateSlot = CertificateSlot::Operational;

fn file(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::FILE, instance).unwrap()
}

/// Device N, named `name`, with stream Files 5 to 7 holding `old`.
async fn filed(port: TestTransport, name: &str) -> BACnetServer<TestTransport> {
    let identity = DeviceIdentity::new(N, 42).unwrap();
    let ai = AnalogInputObject::new(1, name, EngineeringUnits::DEGREES_CELSIUS).unwrap();
    let mut objects: Vec<Box<dyn BACnetObject>> = vec![Box::new(ai)];
    for instance in 5..=7 {
        let mut stream =
            FileObject::new(instance, format!("FILE-{instance}"), "text/plain").unwrap();
        stream.set_data(b"old".to_vec());
        objects.push(Box::new(stream));
    }
    let database = build_database_with_extra(&identity, objects).unwrap();
    BACnetServer::generic_builder()
        .device(identity)
        .database(database)
        .transport(port)
        .build()
        .await
        .unwrap()
}

/// The port as a read at `device` would leave it, its Files 5 to 7.
fn files_at(device: DeviceAddress) -> ScPortFiles {
    ScPortFiles {
        device,
        port: ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap(),
        certificates: [file(5), file(6), file(7)],
        signing_request: None,
        changes_pending: Some(false),
    }
}

/// A device's own certificate, for the operational slot: with `names`
/// long enough, too long for one APDU.
fn certificate(names: usize) -> Vec<u8> {
    let names = (0..names).map(|n| format!("name-{n:03}.device.example.invalid"));
    let leaf = Ca::new().leaf(Spec::names(names));
    leaf.pem().into_bytes()
}

/// The writes `sent` holds to stations 2 and 3.
fn writes(sent: &SendLog) -> usize {
    [WRITE, AWF]
        .into_iter()
        .map(|service| requests(sent, service, 2) + requests(sent, service, 3))
        .sum()
}

#[tokio::test(start_paused = true)]
async fn a_port_read_at_another_address_is_refused_with_nothing_sent() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let lab = filed(bus.port(2), "A").await;
    let device = client.device(at(2)).await.unwrap();
    let pem = certificate(1);
    let files = files_at(at(3));
    let error = device.stage_sc_certificate(&files, SLOT, &pem);
    let error = error.await.unwrap_err();
    let OpsError::ScPort(ScPortFault::OtherDevice { read_at, sends_to }) = &error else {
        panic!("{error:?}");
    };
    assert_eq!((read_at, sends_to), (&at(3), &at(2)));
    assert!(error.to_string().starts_with("not sent"), "{error}");
    assert_eq!(writes(&sent), 0);
    stop(vec![lab]).await;
}

/// A following handle whose device moved after its port was read sends
/// nothing to either address.
#[tokio::test(start_paused = true)]
async fn a_following_handle_that_moved_since_the_read_sends_nothing() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let old = filed(bus.port(2), "A").await;
    bus.i_am(2, N);
    settle().await;
    let device = client.device(N).await.unwrap();
    assert_eq!(name_of(&device).await.unwrap(), "A");
    let files = files_at(device.address());
    tokio::time::sleep(QUIET * 2).await;
    let new = filed(bus.port(3), "B").await;
    bus.i_am(3, N);
    settle().await;
    bus.silence(2);
    assert!(name_of(&device).await.unwrap_err().timed_out());
    tokio::time::sleep(RESOLVE_WAIT).await;
    assert_eq!(name_of(&device).await.unwrap(), "B");
    assert_eq!(device.address(), at(3));

    let pem = certificate(1);
    let error = device.stage_sc_certificate(&files, SLOT, &pem).await;
    let error = error.unwrap_err();
    assert!(
        matches!(
            &error,
            OpsError::ScPort(ScPortFault::OtherDevice { read_at, sends_to })
                if *read_at == at(2) && *sends_to == at(3)
        ),
        "{error:?}"
    );
    assert_eq!(writes(&sent), 0);
    stop(vec![old, new]).await;
}

/// The device's I-Am says it takes no segments, and the certificate is
/// too long for one APDU: the client would refuse its write, so File_Size
/// 0 is never sent and the File keeps what it held.
#[tokio::test(start_paused = true)]
async fn a_certificate_the_client_could_not_send_empties_nothing() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let lab = filed(bus.port(2), "A").await;
    bus.i_am(2, N);
    settle().await;
    let device = client.device(at(2)).await.unwrap();
    let pem = certificate(60);
    assert!(pem.len() > 1476, "{} octets", pem.len());
    let files = files_at(at(2));
    let error = device.stage_sc_certificate(&files, SLOT, &pem);
    let error = error.await.unwrap_err();
    let OpsError::ScPort(ScPortFault::Unsendable { file: staged, .. }) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(*staged, file(5));
    assert!(error.to_string().starts_with("not sent"), "{error}");
    assert_eq!(writes(&sent), 0);
    stop(vec![lab]).await;
}

/// File_Size 0 goes unanswered: whether the File was emptied is not known,
/// and the certificate's write is not sent.
#[tokio::test(start_paused = true)]
async fn no_answer_to_file_size_leaves_the_file_unknown() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let lab = filed(bus.port(2), "A").await;
    let device = client.device(at(2)).await.unwrap();
    bus.lose(2, 1);
    let pem = certificate(1);
    let files = files_at(at(2));
    let error = device.stage_sc_certificate(&files, SLOT, &pem);
    let error = error.await.unwrap_err();
    assert!(
        matches!(
            &error,
            OpsError::ScPort(ScPortFault::MayBeEmpty { emptied: false, .. })
        ),
        "{error:?}"
    );
    assert!(error.timed_out(), "{error:?}");
    assert!(error.to_string().contains("may be empty"), "{error}");
    assert_eq!(requests(&sent, AWF, 2), 0);
    stop(vec![lab]).await;
}

/// The device takes File_Size 0 and the certificate's write goes
/// unanswered: the File is empty or holds the certificate, which the error
/// says is not known, where a refusal would say empty.
#[tokio::test(start_paused = true)]
async fn no_answer_to_the_certificate_leaves_the_file_unknown() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let lab = filed(bus.port(2), "A").await;
    let device = client.device(at(2)).await.unwrap();
    bus.lose_after(2, 1, 1);
    let pem = certificate(1);
    let files = files_at(at(2));
    let error = device.stage_sc_certificate(&files, SLOT, &pem);
    let error = error.await.unwrap_err();
    assert!(
        matches!(
            &error,
            OpsError::ScPort(ScPortFault::MayBeEmpty { emptied: true, .. })
        ),
        "{error:?}"
    );
    assert!(error.to_string().contains("may be empty"), "{error}");
    assert_eq!(requests(&sent, WRITE, 2), 1);
    assert_eq!(requests(&sent, AWF, 2), 1);
    stop(vec![lab]).await;
}

/// Inside [`Device::together`](crate::Device::together) (#3231) with its
/// longest time over: File_Size 0 held back leaves the File as it was, and
/// the error says that nothing was sent; the certificate's write held back
/// after it never went, so the File is empty, and the error says that.
#[tokio::test(start_paused = true)]
async fn a_stage_held_back_says_whether_the_file_was_emptied() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let lab = filed(bus.port(2), "A").await;
    let device = client.device(at(2)).await.unwrap();
    client.limits().set_overlay(Some(&Overlay {
        global: 1,
        network: 0,
        rates: Vec::new(),
    }));
    let options = TogetherOptions::new().with_longest(Duration::from_millis(500));
    let pem = certificate(1);
    let files = files_at(at(2));
    let first = device.together(options.clone(), async {
        name_of(&device).await.unwrap();
        device.stage_sc_certificate(&files, SLOT, &pem).await
    });
    let error = first.await.unwrap_err();
    assert!(
        matches!(error, OpsError::Together(TogetherError::TimeOver)),
        "{error:?}"
    );
    assert_eq!(writes(&sent), 0);
    // Its first request goes at once again.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let stage = device.stage_sc_certificate(&files, SLOT, &pem);
    let error = device.together(options, stage).await.unwrap_err();
    let OpsError::ScPort(ScPortFault::Emptied { source, .. }) = &error else {
        panic!("{error:?}");
    };
    assert!(
        matches!(**source, OpsError::Together(TogetherError::TimeOver)),
        "{source:?}"
    );
    assert_eq!(requests(&sent, WRITE, 2), 1);
    assert_eq!(requests(&sent, AWF, 2), 0);
    stop(vec![lab]).await;
}

/// An Abort to File_Size 0 never says the File is as it was: the client
/// builds Aborts of its own, as for a segmented reply it gives up after the
/// device has done the request, so the File's state is not known, and the
/// certificate's write is not sent.
#[tokio::test(start_paused = true)]
async fn an_abort_of_file_size_leaves_the_file_unknown() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let lab = filed(bus.port(2), "A").await;
    let device = client.device(at(2)).await.unwrap();
    bus.turn_away(2, 1, TurnAway::Abort);
    let pem = certificate(1);
    let files = files_at(at(2));
    let error = device.stage_sc_certificate(&files, SLOT, &pem);
    let error = error.await.unwrap_err();
    let OpsError::ScPort(ScPortFault::MayBeEmpty { emptied: false, .. }) = &error else {
        panic!("{error:?}");
    };
    assert!(
        matches!(error.remote(), Some(RemoteError::Abort { .. })),
        "{error:?}"
    );
    assert!(error.to_string().contains("may be empty"), "{error}");
    assert!(error.to_string().contains("was not confirmed"), "{error}");
    assert_eq!(requests(&sent, AWF, 2), 0);
    stop(vec![lab]).await;
}

/// An Abort to the certificate's write, after the device took File_Size 0,
/// never says the File is empty: it may hold the certificate.
#[tokio::test(start_paused = true)]
async fn an_abort_of_the_certificate_leaves_the_file_unknown() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let lab = filed(bus.port(2), "A").await;
    let device = client.device(at(2)).await.unwrap();
    bus.turn_away_after(2, 1, 1, TurnAway::Abort);
    let pem = certificate(1);
    let files = files_at(at(2));
    let error = device.stage_sc_certificate(&files, SLOT, &pem);
    let error = error.await.unwrap_err();
    let OpsError::ScPort(ScPortFault::MayBeEmpty { emptied: true, .. }) = &error else {
        panic!("{error:?}");
    };
    assert!(
        matches!(error.remote(), Some(RemoteError::Abort { .. })),
        "{error:?}"
    );
    assert!(error.to_string().contains("may be empty"), "{error}");
    assert_eq!(requests(&sent, WRITE, 2), 1);
    assert_eq!(requests(&sent, AWF, 2), 1);
    stop(vec![lab]).await;
}

/// What is announced as a stage waits for the device's turn (#3268).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Claim {
    /// N by a second device, which answers as N too.
    Device,
    /// N where nobody answers.
    Nobody,
    /// Another instance by station 3 itself, which answers as N still.
    Another,
    /// No claim to N, but more announcements at once than the client keeps up with.
    Burst,
}

impl Claim {
    const ALL: [Self; 4] = [Self::Device, Self::Nobody, Self::Another, Self::Burst];

    /// `claim` comes a second after station 3's turn went to another
    /// request, which has it for a second more.
    async fn during_a_turn(self, bus: &Bus, client: &crate::Client<TestTransport>) {
        let busy = client.limits().turn(&at(3)).await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        self.comes(bus);
        tokio::time::sleep(Duration::from_secs(1)).await;
        drop(busy);
    }

    fn comes(self, bus: &Bus) {
        match self {
            Self::Device => {
                bus.unsilence(2);
                bus.i_am(2, N);
            }
            Self::Nobody => bus.i_am(4, N),
            Self::Another => bus.i_am(3, N + 1),
            Self::Burst => (100..200).for_each(|n| bus.i_am(n, 2_000 + u32::from(n))),
        }
    }
}

/// A device at station 3 with the port's Files, which claims N alone, and a
/// slower one at station 2, with a handle following N at station 3.
async fn placed(
    bus: &std::sync::Arc<Bus>,
) -> (
    crate::Client<TestTransport>,
    SendLog,
    Vec<BACnetServer<TestTransport>>,
    crate::Device<TestTransport>,
) {
    let (client, sent) = client(bus).await;
    let servers = vec![
        filed(bus.port(2), "A").await,
        filed(bus.port(3), "impostor").await,
    ];
    bus.silence(2);
    let device = client.device(N).await.unwrap();
    assert_eq!(device.address(), at(3));
    (client, sent, servers, device)
}

/// Whether `error` names stations `claims` as the choice left open.
fn ambiguous(error: &OpsError, claims: [u8; 2]) -> bool {
    matches!(error, OpsError::Ambiguous { instance: N, candidates }
        if *candidates == claims.map(at))
}

/// The instance is claimed elsewhere while File_Size 0 waits for its turn:
/// the stage asks first. A second device leaves it ambiguous, with nothing
/// sent and the File as it was, which the error says by being no fault of
/// the stage's; otherwise the certificate is staged.
#[tokio::test(start_paused = true)]
async fn a_claim_before_a_stage_is_asked_first() {
    for claim in Claim::ALL {
        let bus = Bus::new();
        let (client, sent, servers, device) = placed(&bus).await;
        let (pem, files) = (certificate(1), files_at(at(3)));
        let (staged, ()) = tokio::join!(
            async {
                // Behind the request that has the turn.
                tokio::task::yield_now().await;
                let stage = device.stage_sc_certificate(&files, SLOT, &pem);
                stage.await
            },
            claim.during_a_turn(&bus, &client)
        );
        if claim == Claim::Device {
            let error = staged.unwrap_err();
            assert!(ambiguous(&error, [2, 3]), "{claim:?}: {error:?}");
            assert_eq!(writes(&sent), 0, "{claim:?}");
        } else {
            assert_eq!(staged.unwrap().device, at(3), "{claim:?}");
            assert_eq!(writes(&sent), 2, "{claim:?}");
        }
        stop(servers).await;
    }
}

/// It is claimed elsewhere between the stage's two writes, or the station
/// announces itself as another device: the certificate doesn't go to a
/// device that may be the wrong one, whoever claims the instance, and the
/// error says that the File is empty by then. A burst of
/// announcements with no such claim leaves no File empty.
#[tokio::test(start_paused = true)]
async fn a_claim_between_the_writes_of_a_stage_says_the_file_is_empty() {
    for claim in Claim::ALL {
        let bus = Bus::new();
        let (client, sent, servers, device) = placed(&bus).await;
        let (pem, files) = (certificate(1), files_at(at(3)));
        // The time between two requests, from the last that went on: both of
        // the stage's writes wait for their places.
        let rate = Overlay {
            global: 1,
            network: 0,
            rates: Vec::new(),
        };
        client.limits().set_overlay(Some(&rate));
        let between = Duration::from_secs(1) / rate.global;
        let (staged, ()) = tokio::join!(device.stage_sc_certificate(&files, SLOT, &pem), async {
            // Half way between the two.
            tokio::time::sleep(between * 3 / 2).await;
            assert_eq!((requests(&sent, WRITE, 3), requests(&sent, AWF, 3)), (1, 0));
            claim.comes(&bus);
        });
        assert_eq!(requests(&sent, WRITE, 3), 1, "{claim:?}");
        let went = requests(&sent, AWF, 3);
        if claim == Claim::Burst {
            assert_eq!(staged.unwrap().device, at(3));
            assert_eq!(went, 1);
        } else {
            let error = staged.unwrap_err();
            let OpsError::ScPort(ScPortFault::Emptied { source, .. }) = &error else {
                panic!("{claim:?}: {error:?}");
            };
            let named = match claim {
                Claim::Device => ambiguous(source, [2, 3]),
                Claim::Nobody => ambiguous(source, [3, 4]),
                _ => matches!(&**source, OpsError::NotConfirmed { at: held, answer, .. }
                    if (held, answer) == (&at(3), &Some(Answer::Announced(N + 1)))),
            };
            assert!(named, "{claim:?}: {source:?}");
            assert_eq!(went, 0, "{claim:?}");
        }
        assert_eq!(requests(&sent, WRITE, 2) + requests(&sent, AWF, 2), 0);
        let free = client.limits().gate(&at(3)).available_permits();
        assert_eq!(free, 1, "{claim:?}");
        // Staged again, what was announced is asked about, and it goes.
        if matches!(claim, Claim::Nobody | Claim::Another) {
            let stage = device.stage_sc_certificate(&files, SLOT, &pem);
            assert_eq!(stage.await.unwrap().device, at(3));
        }
        stop(servers).await;
    }
}

/// Behind a router a request to a silent station holds the path for as long
/// as the client waits for its answer. One that came while File_Size 0 was
/// out goes after the certificate, so the File isn't empty meanwhile.
#[tokio::test(start_paused = true)]
async fn nothing_goes_to_the_network_between_the_writes_of_a_stage() {
    let mut lab = Routed::new(|near| near.port(1)).await;
    stop(vec![lab.servers.remove(1)]).await;
    lab.servers.push(filed(lab.three.port(6), "filed").await);
    let (client, router) = (&lab.client, mac(254));
    let low = client.low_level();
    low.configure_routed_path_max_npdu(&router, 3, 1497)
        .unwrap();
    lab.near.i_am_from(254, Some((3, &mac(9))), 900);
    settle().await;
    let device = client.device("3:1001").await.unwrap();
    let silent = DeviceAddress::new(3, &mac(9)).unwrap();
    let silent = client.device(silent).await.unwrap();
    let (pem, files) = (certificate(1), files_at(device.address()));
    let read = requests(&lab.sent, READ, 254);
    let (staged, ()) = tokio::join!(
        async {
            let staged = device.stage_sc_certificate(&files, SLOT, &pem).await;
            assert_eq!(requests(&lab.sent, READ, 254), read, "one came between");
            staged
        },
        async {
            // File_Size 0 is out, and the read waits for the path.
            tokio::task::yield_now().await;
            assert_eq!(requests(&lab.sent, WRITE, 254), 1);
            assert_eq!(requests(&lab.sent, AWF, 254), 0);
            assert!(name_of(&silent).await.unwrap_err().timed_out());
        }
    );
    assert_eq!(staged.unwrap().device, device.address());
    assert_eq!(requests(&lab.sent, AWF, 254), 1);
    assert_eq!(requests(&lab.sent, READ, 254), read + 1);
    lab.stop().await;
}

/// A read through another handle moves the place while File_Size 0 waits
/// for its turn: the port was read at the old address, so nothing is sent.
#[tokio::test(start_paused = true)]
async fn a_stage_whose_device_moves_while_it_waits_sends_nothing() {
    let bus = Bus::new();
    let (client, sent, servers, device) = placed(&bus).await;
    let (pem, files) = (certificate(1), files_at(at(3)));
    let busy = client.limits().turn(&at(3)).await.unwrap();
    let (staged, ()) = tokio::join!(device.stage_sc_certificate(&files, SLOT, &pem), async {
        settle().await;
        bus.unsilence(2);
        let super::Pin::Follows { at: place, .. } = &device.pin else {
            panic!("it follows");
        };
        client.move_to(client.key(None, N), place, &at(3), at(2));
        drop(busy);
    });
    let error = staged.unwrap_err();
    assert!(
        matches!(&error, OpsError::ScPort(ScPortFault::OtherDevice { read_at, sends_to })
            if (read_at, sends_to) == (&at(3), &at(2))),
        "{error:?}"
    );
    assert_eq!(writes(&sent), 0);
    stop(servers).await;
}
