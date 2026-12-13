//! Changes to a BACnet/SC port, between a request's two passes and under
//! its guard (#2852, design note §6.4, §6.5 and §6.11): what is held
//! while the policy is asked, what a change that reaches the guard with
//! no decision gets, what a refused activation leaves, and what the Audit
//! Reporter hears of each.
use super::*;
use bacnet_services::device_mgmt::DeviceCommunicationControlRequest;
use bacnet_types::enums::EnableDisable;
use std::future::Future;
use std::sync::mpsc;
use std::task::Poll;

const WRONG_TYPE: (ErrorClass, ErrorCode) = (ErrorClass::PROPERTY, ErrorCode::INVALID_DATA_TYPE);

/// The far end of a policy that waits over the changes it was made for.
struct Held {
    entered: mpsc::Receiver<()>,
    release: mpsc::Sender<()>,
}

/// A policy that allows everything, and waits to be released before it
/// answers a change `holds` picks.
fn held(holds: fn(&ScPortChangeContext) -> bool) -> (FnPolicy, Held) {
    let (entered_tx, entered) = mpsc::channel();
    let (release, release_rx) = mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(release_rx);
    let policy = policy(move |context| {
        if holds(context) {
            entered_tx.send(()).unwrap();
            let waiting = release_rx
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            waiting.recv().unwrap();
        }
        true
    });
    (policy, Held { entered, release })
}

impl Held {
    /// Resolves once the policy is being asked, and waits.
    async fn entered(&self) {
        for _ in 0..20_000 {
            if self.entered.try_recv().is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_micros(200));
            tokio::task::yield_now().await;
        }
        panic!("the policy was never asked");
    }

    fn release(&self) {
        self.release.send(()).unwrap();
    }
}

/// Run `future` for a while beside whatever else is going on: its output,
/// or `None` if it is still held up.
async fn finishes<F: Future>(future: F) -> Option<F::Output> {
    tokio::pin!(future);
    for _ in 0..5_000 {
        let polled = std::future::poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await;
        if let Poll::Ready(output) = polled {
            return Some(output);
        }
        std::thread::sleep(Duration::from_micros(200));
        tokio::task::yield_now().await;
    }
    None
}

fn disable_initiation() -> Bytes {
    let mut data = BytesMut::new();
    DeviceCommunicationControlRequest {
        time_duration: Some(1),
        enable_disable: EnableDisable::DISABLE_INITIATION,
        password: None,
    }
    .encode(&mut data)
    .unwrap();
    data.freeze()
}

/// A WritePropertyMultiple of `elements` to the port.
fn write_multiple(elements: Vec<BACnetPropertyValue>) -> Bytes {
    let mut request = BytesMut::new();
    WritePropertyMultipleRequest {
        list_of_write_access_specs: vec![WriteAccessSpecification {
            object_identifier: port(),
            list_of_properties: elements,
        }],
    }
    .encode(&mut request)
    .unwrap();
    request.freeze()
}

impl Site {
    async fn write_multiple(
        &self,
        elements: Vec<BACnetPropertyValue>,
    ) -> Option<(ErrorClass, ErrorCode)> {
        let service = ConfirmedServiceChoice::WRITE_PROPERTY_MULTIPLE;
        code(&dispatch(&self.f.server, service, write_multiple(elements)).await)
    }

    /// Whether nothing of the server's is locked that a waiting policy
    /// must not hold up: the database and the communication-control timer.
    fn nothing_held(&self) -> bool {
        self.f.server.db.try_write().is_ok() && self.f.server.dcc_timer.try_lock().is_ok()
    }
}

/// The policy decides a write with no database guard held, and nothing of
/// DeviceCommunicationControl's: a policy may take its time.
#[tokio::test]
async fn a_write_is_decided_with_nothing_held() {
    let (policy, held) = held(|context| context.kind == Kind::DirectInitiate);
    let site = site(Some(policy)).await;
    let looks = async {
        held.entered().await;
        let free = site.nothing_held();
        held.release();
        free
    };
    let (written, free) = tokio::join!(site.write(INITIATE, off()), looks);
    assert!(free, "the policy was asked under a lock");
    assert_eq!(written, None);
    site.stop().await;
}

/// The `Activate` decision is made with nothing held either: while the
/// policy takes its time another peer's DeviceCommunicationControl is
/// answered, and a DISABLE_INITIATION timer that runs out enables
/// initiation again.
#[tokio::test(start_paused = true)]
async fn an_activation_being_decided_holds_up_no_communication_control() {
    let (policy, held) = held(|context| context.kind == Kind::Activate);
    let mut site = site(Some(policy)).await;
    site.f.server.config_mut().dcc_policy = DccPolicy::LegacyPermissive;
    assert_eq!(site.write(INITIATE, off()).await, None);
    let service = ConfirmedServiceChoice::DEVICE_COMMUNICATION_CONTROL;
    let meanwhile = async {
        held.entered().await;
        let free = site.nothing_held();
        let disabled = finishes(dispatch(&site.f.server, service, disable_initiation())).await;
        let state = site.f.server.comm_state();
        tokio::time::advance(Duration::from_secs(60)).await;
        settle().await;
        let expired = site.f.server.comm_state();
        held.release();
        (free, disabled, state, expired)
    };
    let (reply, (free, disabled, state, expired)) =
        tokio::join!(site.reinitialize(State::ACTIVATE_CHANGES), meanwhile);
    assert!(free, "the policy was asked under a lock");
    assert!(
        matches!(disabled, Some(Apdu::SimpleAck(_))),
        "DeviceCommunicationControl waited on the policy: {disabled:?}"
    );
    assert_eq!(state, DccState::DisableInitiation);
    assert_eq!(expired, DccState::Enable, "the timer waited on the policy");
    assert_eq!(reply, None);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    site.stop().await;
}

/// §6.4: a WriteProperty the handler reaches with no decision made for it
/// is refused at the target, not asked about under the guard. The port
/// begins to take changes between the write's first pass, which saw
/// nothing to decide, and its guard.
#[tokio::test]
async fn a_write_that_reaches_the_guard_undecided_is_refused() {
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let site = site(Some(policy(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        true
    })))
    .await;
    site.link.fixed.store(true, Ordering::SeqCst);
    let pause = &site.f.server.sc_ports.after_recognition;
    pause.arm();
    let begins = async {
        pause.reached().await;
        site.link.fixed.store(false, Ordering::SeqCst);
        pause.resume();
    };
    let (reply, ()) = tokio::join!(site.write(INITIATE, off()), begins);
    assert_eq!(reply, Some(DENIED));
    assert_eq!(asked.load(Ordering::SeqCst), 0, "nobody was asked");
    let counters = site.f.server.sc_port_decision_counters().direct_initiate;
    assert_eq!((counters.allow_total, counters.deny_total), (0, 1));
    site.assert_untouched().await;
    let records = site.records().await;
    let record = records.last().expect("the refused write is recorded");
    assert_eq!(record.operation, AuditOperation::WRITE);
    assert_eq!(record.target_object, Some(port()));
    assert_eq!(record.result, Some(DENIED));
    site.stop().await;
}

/// The same for a WritePropertyMultiple element.
#[tokio::test]
async fn a_write_property_multiple_element_that_reaches_the_guard_undecided_is_refused() {
    let site = site(Some(policy(|_| true))).await;
    site.link.fixed.store(true, Ordering::SeqCst);
    let pause = &site.f.server.sc_ports.after_recognition;
    pause.arm();
    let begins = async {
        pause.reached().await;
        site.link.fixed.store(false, Ordering::SeqCst);
        pause.resume();
    };
    let elements = vec![element(ACCEPT, encoded(&off()))];
    let (reply, ()) = tokio::join!(site.write_multiple(elements), begins);
    assert_eq!(reply, Some(DENIED));
    let counters = site.f.server.sc_port_decision_counters().direct_accept;
    assert_eq!((counters.allow_total, counters.deny_total), (0, 1));
    site.assert_untouched().await;
    site.stop().await;
}

/// The policy is asked about no BACnet/SC change past the first element
/// `authorize_mutation` refused: the handler stops there, so the answer
/// would decide nothing.
#[tokio::test]
async fn no_sc_change_is_asked_about_past_a_refused_mutation() {
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let refuses_accept = |context: &crate::mutation::MutationAuthorizationContext| {
        !matches!(&context.target, crate::mutation::MutationTarget::WritePropertyMultiple(attempt)
            if attempt.reference.property_identifier == ACCEPT.to_raw())
    };
    let policy = FnPolicy::new()
        .mutation(refuses_accept)
        .sc_port_change(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            true
        });
    let site = site(Some(policy)).await;
    let elements = vec![
        element(ACCEPT, encoded(&off())),
        element(INITIATE, encoded(&off())),
    ];
    assert_eq!(site.write_multiple(elements).await, Some(DENIED));
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    site.assert_untouched().await;
    // Allowed, the first element is asked about, and the second after it.
    let elements = vec![
        element(INITIATE, encoded(&off())),
        element(ACCEPT, encoded(&off())),
    ];
    assert_eq!(site.write_multiple(elements).await, Some(DENIED));
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(site.read(INITIATE).await, off());
    site.stop().await;
}

/// §6.5: an activation is decided for one change generation, and a
/// decision whose generation moved refuses the request before anything
/// runs, even when nothing waits any longer. An allowed peer writes the
/// value in effect back after the decision: the handler does not run and
/// nothing goes into effect on any port.
#[tokio::test]
async fn a_decided_activation_whose_values_were_written_back_runs_nothing() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    let pause = &site.f.server.sc_ports.after_decision;
    pause.arm();
    let written_back = async {
        pause.reached().await;
        let written = site.write(INITIATE, PropertyValue::Boolean(true)).await;
        pause.resume();
        written
    };
    let (reply, written) = tokio::join!(site.reinitialize(State::WARMSTART), written_back);
    assert_eq!(written, None);
    assert_eq!(reply, Some(DENIED));
    assert_eq!(site.restarts.load(Ordering::SeqCst), 0, "the handler ran");
    let counters = site.f.server.sc_port_decision_counters().activate;
    assert_eq!((counters.allow_total, counters.deny_total), (1, 1));
    site.assert_untouched().await;
    // With nothing waiting and nothing decided, the restart goes ahead.
    assert_eq!(site.reinitialize(State::WARMSTART).await, None);
    assert_eq!(site.restarts.load(Ordering::SeqCst), 1);
    site.stop().await;
}

/// One link runs on one set of values and each port keeps its own, so
/// two ports on one link take no change (design note §6.14): every write
/// to either port's rows, Command or certificate Files is refused as a
/// write to a read-only row, with the policy unasked; their Files read
/// Read_Only TRUE; nothing waits, and an activation has nothing to put
/// into effect.
#[tokio::test]
async fn two_ports_on_one_link_take_no_changes() {
    use bacnet_services::file::{AtomicWriteFileRequest, FileWriteAccessMethod};
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let policy = policy(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        true
    });
    let site = site_with(Some(policy), true).await;
    let third = oid(ObjectType::NETWORK_PORT, 3);
    let read_only = (ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED);
    let file_denied = (ErrorClass::SERVICES, ErrorCode::FILE_ACCESS_DENIED);
    let pem = b"-----BEGIN CERTIFICATE-----\nbmV3\n-----END CERTIFICATE-----\n";
    let [first, second, last, _] =
        bacnet_objects::network_port::ScCertificateFiles::DEFAULT.instances();
    for (port, files) in [(port(), [first, second, last]), (third, [3000, 3001, 3002])] {
        for row in [INITIATE, ACCEPT] {
            assert_eq!(site.write_to(port, row, off()).await, Some(read_only));
        }
        let validate = PropertyValue::Enumerated(Command::VALIDATE_CHANGES.to_raw());
        let refused = site.write_to(port, PropertyIdentifier::COMMAND, validate);
        assert!(refused.await.is_some());
        for instance in files {
            let file = oid(ObjectType::FILE, instance);
            let zero = PropertyValue::Unsigned(0);
            let size = PropertyIdentifier::FILE_SIZE;
            assert_eq!(site.write_to(file, size, zero).await, Some(read_only));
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
            assert_eq!(code(&reply), Some(file_denied), "File {instance}");
            let db = site.f.server.db.read().await;
            let object = db.get(&file).unwrap();
            let flag = object.read_property(PropertyIdentifier::READ_ONLY, None);
            assert_eq!(flag.unwrap(), PropertyValue::Boolean(true));
            assert!(
                object
                    .file_storage()
                    .unwrap()
                    .read_stream(0, 9)
                    .unwrap()
                    .data
                    .is_empty()
            );
        }
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0, "the policy is not asked");
    assert!(
        site.f
            .server
            .db
            .read()
            .await
            .sc_ports_pending_internal()
            .is_empty()
    );
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    site.stop().await;
}

/// §6.9 and §6.10: a value Command can never hold is refused as the wrong
/// datatype under the guard, so the Audit Reporter records the attempt,
/// in a WriteProperty and in a WritePropertyMultiple alike.
#[tokio::test]
async fn a_wrong_type_written_to_command_is_refused_and_recorded() {
    let site = site(Some(policy(|_| true))).await;
    let command = PropertyIdentifier::COMMAND;
    let before = site.records().await.len();
    let wrong = PropertyValue::Unsigned(1);
    assert_eq!(site.write(command, wrong.clone()).await, Some(WRONG_TYPE));
    let records = site.records().await;
    assert_eq!(records.len(), before + 1, "the attempt is recorded");
    let record = records.last().unwrap();
    assert_eq!(record.operation, AuditOperation::WRITE);
    assert_eq!(record.target_object, Some(port()));
    assert_eq!(record.result, Some(WRONG_TYPE));

    let elements = vec![element(command, encoded(&wrong))];
    assert_eq!(site.write_multiple(elements).await, Some(WRONG_TYPE));
    let records = site.records().await;
    assert_eq!(records.len(), before + 2);
    assert_eq!(records.last().unwrap().result, Some(WRONG_TYPE));
    site.assert_untouched().await;
    site.stop().await;
}

/// A NULL written to Command is never acknowledged: answered as the
/// wrong datatype it would pass as a write that leaves the property as it
/// was, with nobody asked. It is refused as a change nobody decided on,
/// whatever the policy allows, and a WritePropertyMultiple stops there.
#[tokio::test]
async fn a_null_written_to_command_is_refused_not_acknowledged() {
    let command = PropertyIdentifier::COMMAND;
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(command, PropertyValue::Null).await, Some(DENIED));
    let elements = vec![
        element(command, encoded(&PropertyValue::Null)),
        element(INITIATE, encoded(&off())),
    ];
    assert_eq!(site.write_multiple(elements).await, Some(DENIED));
    site.assert_untouched().await;
    let records = site.records().await;
    assert_eq!(records.last().unwrap().result, Some(DENIED));
    site.stop().await;

    let site = super::site(None).await;
    assert_eq!(site.write(command, PropertyValue::Null).await, Some(DENIED));
    site.stop().await;
}

/// §6.4: nothing that holds the database can take the ports from the
/// server that serves them. A ReinitializeDevice handler that asks for
/// them gets nothing, and the server's own activation goes ahead.
#[tokio::test]
async fn a_handler_cannot_take_the_ports_from_the_server() {
    let mut site = site(Some(policy(|_| true))).await;
    let took = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&took);
    site.f.server.config_mut().on_reinitialize = Some(Arc::new(move |_, db| {
        let lease = db.own_sc_ports_internal(true);
        seen.store(lease.is_some(), Ordering::SeqCst);
        Ok(())
    }));
    assert_eq!(site.write(INITIATE, off()).await, None);
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    assert!(!took.load(Ordering::SeqCst), "the handler took the ports");
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    assert_eq!(site.read(INITIATE).await, off());
    site.stop().await;
}

/// §6.4's test on every WriteProperty: a request whose first parameter is
/// a Network Port or a File identifier matches, whatever the instance, and
/// no other object type, tag or shorter request does.
#[test]
fn the_write_test_matches_network_port_and_file_identifiers_only() {
    let names = |oid: ObjectIdentifier| {
        let request = WritePropertyRequest {
            object_identifier: oid,
            property_identifier: PropertyIdentifier::DESCRIPTION,
            property_array_index: None,
            property_value: vec![0x00],
            priority: None,
        };
        let mut octets = BytesMut::new();
        request.encode(&mut octets).unwrap();
        sc_port_gate::names_sc_target(&octets)
    };
    let oid =
        |kind: u32, instance| ObjectIdentifier::new(ObjectType::from_raw(kind), instance).unwrap();
    let wanted = [ObjectType::NETWORK_PORT, ObjectType::FILE].map(ObjectType::to_raw);
    for kind in 0..1024 {
        for instance in [0, 1, 0x3F_FFFF] {
            assert_eq!(names(oid(kind, instance)), wanted.contains(&kind), "{kind}");
        }
    }
    // Another tag ahead of the same octets, and requests too short to
    // hold an identifier.
    for head in [[0x0E, 0x00], [0x02, 0x80]] {
        assert!(sc_port_gate::names_sc_target(&[
            0x0C, head[0], head[1], 0, 1
        ]));
        assert!(!sc_port_gate::names_sc_target(&[
            0x1C, head[0], head[1], 0, 1
        ]));
        assert!(!sc_port_gate::names_sc_target(&[0x0C, head[0], head[1]]));
    }
    assert!(!sc_port_gate::names_sc_target(&[]));
}
