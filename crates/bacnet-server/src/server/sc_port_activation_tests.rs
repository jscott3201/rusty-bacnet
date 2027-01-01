//! An activation's storage (#2852, design note §6.5 and §6.6), through the
//! server's request path: what goes into effect is saved first, with no
//! guard held; a refusal at any step after the save puts storage back to
//! the values in effect before the reply; a reply never says an
//! activation took while storage and the values in effect differ; and a
//! link's checks and storage calls run with no database guard held.
use super::*;
use crate::server::reinitialize::{Answered, Requester, ScPorts, checked, guarded};
use crate::server::sc_port_activation::SAVES_WAIT_AT_STOP;
use bacnet_objects::host::{ScPortChangeSteps, ScPortPublication, ScPortReads};
use bacnet_objects::network_port::ScPortSnapshot;
use bacnet_transport::port::TransportProvenance;

const OTHER: (ErrorClass, ErrorCode) = (ErrorClass::SERVICES, ErrorCode::OTHER);
const INVALID: (ErrorClass, ErrorCode) =
    (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA);
const REFUSED_BY_HANDLER: (ErrorClass, ErrorCode) =
    (ErrorClass::DEVICE, ErrorCode::CONFIGURATION_IN_PROGRESS);

impl Site {
    /// What a start would load for port 2, and what is in effect on it.
    async fn storage_and_effect(&self) -> (Option<ScPortSnapshot>, ScPortSnapshot) {
        let db = self.f.server.db.read().await;
        let in_effect = db.sc_port_snapshot(&port()).unwrap();
        (self.store.stored(port()), in_effect)
    }

    /// Storage holds exactly the values in effect, as a start would load
    /// them.
    async fn assert_in_step(&self) {
        let (stored, in_effect) = self.storage_and_effect().await;
        if self.store.saves() == 0 {
            assert_eq!(stored, None, "nothing was saved");
        } else {
            assert_eq!(
                stored,
                Some(in_effect),
                "storage and the values in effect differ"
            );
        }
    }

    /// Refuse every ReinitializeDevice from now, as the application may.
    fn refuse_restarts(&mut self) {
        self.f.server.config_mut().on_reinitialize = Some(Arc::new(|_, _| {
            let (class, code) = REFUSED_BY_HANDLER;
            Err(Error::protocol(class, code))
        }));
    }

    /// An ACTIVATE_CHANGES with the right password, answered under its
    /// guard and not yet settled, for a test that acts between the two.
    async fn answered(&self) -> Answered<'_> {
        let mut data = BytesMut::new();
        ReinitializeDeviceRequest {
            reinitialized_state: State::ACTIVATE_CHANGES,
            password: Some(PASSWORD.into()),
        }
        .encode(&mut data)
        .unwrap();
        let request = ConfirmedRequestPdu {
            segmented: false,
            more_follows: false,
            segmented_response_accepted: false,
            max_segments: None,
            max_apdu_length: 1476,
            invoke_id: 3,
            sequence_number: None,
            proposed_window_size: None,
            service_choice: ConfirmedServiceChoice::REINITIALIZE_DEVICE,
            service_request: data.freeze(),
        };
        let server = &self.f.server;
        let requester = || Requester::new(&[10, 0, 0, 7], None, TransportProvenance::unverified());
        let sc = ScPorts {
            gate: &server.sc_ports,
            config: &server.config,
        };
        let (db, handler) = (&server.db, server.config.on_reinitialize.as_ref());
        let first = checked(db, &request, |_, _| Ok(()), handler, &requester(), sc).await;
        guarded(db, &request, first, handler, requester(), sc, |_, _| {}).await
    }

    /// An activation left with its save running: storage holds its saves
    /// until the returned value lets them go, and the request is dropped
    /// once a save has begun, as stop's abort drops one.
    async fn abort_during_the_save(&self) -> store::Releases {
        self.store.hold();
        let held = store::Releases(Arc::clone(&self.store));
        tokio::select! {
            reply = self.reinitialize(State::ACTIVATE_CHANGES) => panic!("answered: {reply:?}"),
            () = self.store.begun() => {}
        }
        held
    }

    /// The values in effect read as they were: initiate on.
    async fn assert_nothing_in_effect(&self) {
        assert_eq!(self.read(PENDING).await, PropertyValue::Boolean(true));
        let in_effect = self.storage_and_effect().await.1;
        assert!(in_effect.direct_initiate, "{in_effect:?}");
        assert_eq!(self.link.activated.load(Ordering::SeqCst), 0);
        assert_eq!(self.link.reconnected.load(Ordering::SeqCst), 0);
    }
}

/// §6.5 and §6.6: an activation saves what goes into effect, once, with no
/// guard held, before the swap; the link prepares with no guard held and
/// swaps under the guard; the link reconnects once the reply is out; and
/// storage holds the values in effect.
#[tokio::test]
async fn an_activation_saves_what_goes_into_effect() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    assert_eq!(site.link.reconnected.load(Ordering::SeqCst), 1);
    assert_eq!(site.store.saves(), 1);
    site.assert_in_step().await;
    assert!(!site.store.stored(port()).unwrap().direct_initiate);
    assert_eq!(
        site.store.guards.seen("save"),
        [true],
        "a save under a guard"
    );
    assert_eq!(
        site.link.guards.seen("prepare"),
        [true],
        "prepared under a guard"
    );
    assert_eq!(
        site.link.guards.seen("swap"),
        [false],
        "the swap is made under the guard"
    );
    assert_eq!(site.link.guards.order(), ["prepare", "save", "swap"]);
    // Nothing waiting: nothing is saved again, and no link reconnects.
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    assert_eq!(site.store.saves(), 1);
    assert_eq!(site.link.reconnected.load(Ordering::SeqCst), 1);
    site.stop().await;
}

/// §6.5 step 4: a save that fails refuses the request with the storage's
/// error, before the handler, and storage goes back to the values in
/// effect: nothing changes, on the port, in the link or in storage.
#[tokio::test]
async fn a_failed_save_refuses_the_activation_and_changes_nothing() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    site.store.fail(&[1]);
    assert_eq!(
        site.reinitialize(State::ACTIVATE_CHANGES).await,
        Some(OTHER)
    );
    assert_eq!(site.restarts.load(Ordering::SeqCst), 0);
    site.assert_nothing_in_effect().await;
    // The failed save is put back too: it may have left the new values.
    assert_eq!(site.store.saves(), 2);
    site.assert_in_step().await;
    site.stop().await;
}

/// §6.5 step 5: a refusal in the hold, after the save, answers an Error,
/// puts nothing into effect, and puts storage back to the values in effect
/// before the reply: the application's handler refusing, the link refusing
/// what it prepared, and a write landing after the save.
#[tokio::test]
async fn a_refusal_after_the_save_puts_storage_back() {
    let mut handler = site(Some(policy(|_| true))).await;
    assert_eq!(handler.write(INITIATE, off()).await, None);
    handler.refuse_restarts();
    let refused = handler.reinitialize(State::ACTIVATE_CHANGES).await;
    assert_eq!(refused, Some(REFUSED_BY_HANDLER));
    handler.assert_nothing_in_effect().await;
    assert_eq!(handler.store.saves(), 2, "saved, then put back");
    handler.assert_in_step().await;
    handler.stop().await;

    let link = site(Some(policy(|_| true))).await;
    assert_eq!(link.write(INITIATE, off()).await, None);
    link.link.refuse_swap.store(true, Ordering::SeqCst);
    assert_eq!(
        link.reinitialize(State::ACTIVATE_CHANGES).await,
        Some(INVALID)
    );
    link.assert_nothing_in_effect().await;
    assert_eq!(link.store.saves(), 2);
    link.assert_in_step().await;
    link.stop().await;

    let moved = site(Some(policy(|_| true))).await;
    assert_eq!(moved.write(INITIATE, off()).await, None);
    let pause = &moved.f.server.sc_ports.after_save;
    pause.arm();
    let lands_after_the_save = async {
        pause.reached().await;
        let written = moved.write(ACCEPT, off()).await;
        pause.resume();
        written
    };
    let (reply, written) = tokio::join!(
        moved.reinitialize(State::ACTIVATE_CHANGES),
        lands_after_the_save
    );
    assert_eq!(written, None);
    assert_eq!(reply, Some(DENIED));
    moved.assert_nothing_in_effect().await;
    assert_eq!(moved.store.saves(), 2);
    moved.assert_in_step().await;
    moved.stop().await;
}

/// §6.5: a roll-back save that fails is logged at warn and counted, and
/// storage then holds the refused activation's values, which passed the
/// link's checks and the `Activate` decision: the next start would run
/// them. The request is still refused.
#[tokio::test]
async fn a_roll_back_that_fails_is_logged_and_counted() {
    let (spy, _guard) = crate::server::warn_spy::WarnSpy::install();
    let mut site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    let decided = {
        let db = site.f.server.db.read().await;
        db.sc_ports_pending()[0].stored().clone()
    };
    site.refuse_restarts();
    site.store.fail(&[2]);
    let refused = site.reinitialize(State::ACTIVATE_CHANGES).await;
    assert_eq!(refused, Some(REFUSED_BY_HANDLER));
    site.assert_nothing_in_effect().await;
    assert_eq!(site.store.stored(port()), Some(decided));
    let counters = site.f.server.sc_port_decision_counters();
    assert_eq!(counters.storage_rollback_failures, 1);
    let warned = spy.warnings();
    assert!(
        warned
            .iter()
            .any(|warning| warning.message.contains("could not be put back")),
        "{warned:?}"
    );
    site.stop().await;
}

/// What a stop part way leaves (the module docs of `sc_port_activation`):
/// a request dropped after its save and before its guard leaves storage
/// holding the values it saved, decided and prepared for, with nothing in
/// effect. The next activation puts storage and the values in effect back
/// in step.
#[tokio::test]
async fn a_request_dropped_after_its_save_leaves_the_decided_values_stored() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    let pause = &site.f.server.sc_ports.after_save;
    pause.arm();
    tokio::select! {
        reply = site.reinitialize(State::ACTIVATE_CHANGES) => panic!("answered: {reply:?}"),
        () = pause.reached() => {}
    }
    site.assert_nothing_in_effect().await;
    assert!(!site.store.stored(port()).unwrap().direct_initiate);
    // The turn went with the request: the next one runs.
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    site.assert_in_step().await;
    site.stop().await;
}

/// One activation at a time saves: a second, decided while the first
/// holds its turn, waits, saving nothing, until the first has settled,
/// and is then refused for a generation that moved. (The paused clock
/// moves on only while no save runs.)
#[tokio::test(start_paused = true)]
async fn activations_take_their_turns() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    let pause = &site.f.server.sc_ports.after_save;
    pause.arm();
    let first = site.reinitialize(State::ACTIVATE_CHANGES);
    let second = async {
        pause.reached().await;
        let second = site.reinitialize(State::ACTIVATE_CHANGES);
        tokio::pin!(second);
        tokio::select! {
            reply = &mut second => panic!("answered during the first's turn: {reply:?}"),
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        let saves = site.store.saves();
        pause.resume();
        (second.await, saves)
    };
    let (first, (second, saves_meanwhile)) = tokio::join!(first, second);
    assert_eq!(
        saves_meanwhile, 1,
        "the second saved during the first's turn"
    );
    assert_eq!(
        site.link.guards.seen("prepare").len(),
        2,
        "both were prepared"
    );
    assert_eq!(first, None);
    assert_eq!(second, Some(DENIED));
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    assert_eq!(site.store.saves(), 1);
    site.assert_in_step().await;
    site.stop().await;
}

/// No guard is held across a save: while storage holds the save up,
/// another request reads and writes the database.
#[tokio::test]
async fn a_save_holds_no_guard() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    site.store.hold();
    let meanwhile = async {
        site.store.begun().await;
        // The server's own tasks may hold a guard for a moment; one held
        // across the save is held all the while.
        let began = tokio::time::Instant::now();
        let mut free = site.f.server.db.try_write().is_ok();
        while !free && began.elapsed() < store::FREE_WITHIN {
            tokio::time::sleep(Duration::from_millis(1)).await;
            free = site.f.server.db.try_write().is_ok();
        }
        let read = site.read(INITIATE).await;
        site.store.release();
        (free, read)
    };
    let (reply, (free, read)) = tokio::join!(site.reinitialize(State::ACTIVATE_CHANGES), meanwhile);
    assert!(free, "a guard was held across the save");
    assert_eq!(read, off());
    assert_eq!(reply, None);
    site.assert_in_step().await;
    site.stop().await;
}

/// §6.6: a port takes changes only on a server that can keep what it
/// activates. With no storage, the server answers ReinitializeDevice but
/// the port's rows are read-only, so a write is refused whatever the
/// policy says, and Command is not served.
#[tokio::test]
async fn a_server_without_storage_takes_no_changes() {
    let mut site = site(Some(policy(|_| true))).await;
    site.f.server.config_mut().sc_port_persistence = None;
    // The lease goes with the gate that holds it.
    site.f.server.sc_ports = Arc::default();
    site.f.server.own_sc_ports_for_test().await;
    let read_only = (ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED);
    assert_eq!(site.write(INITIATE, off()).await, Some(read_only));
    let db = site.f.server.db.read().await;
    let rows = db.get(&port()).unwrap().property_metadata();
    assert!(
        rows.iter()
            .all(|row| row.property_identifier != PropertyIdentifier::COMMAND)
    );
    drop(db);
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    site.assert_untouched().await;
    assert_eq!(site.store.saves(), 0);
    site.stop().await;
}

/// §6.5 step 6: the links swapped reconnect only once the request lets
/// go of their reconnect: not while it settles, however long that takes,
/// and, when the reply is never handed off, two seconds after it is
/// dropped, once.
#[tokio::test(start_paused = true)]
async fn a_reconnect_runs_two_seconds_after_it_is_dropped_and_never_before_the_settle() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    let answered = site.answered().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        site.link.reconnected.load(Ordering::SeqCst),
        0,
        "reconnected before the settle"
    );
    let (reply, after) = answered.settle().await;
    assert!(matches!(reply, Apdu::SimpleAck(_)), "{reply:?}");
    drop(after);
    tokio::time::sleep(Duration::from_millis(1_999)).await;
    assert_eq!(site.link.reconnected.load(Ordering::SeqCst), 0);
    tokio::time::sleep(Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(site.link.reconnected.load(Ordering::SeqCst), 1);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(site.link.reconnected.load(Ordering::SeqCst), 1);
    site.assert_in_step().await;
    site.stop().await;
}

/// A link published again after the guard and before the settle, as a
/// link started again publishes it, reaches storage through no settle: a
/// port swapped keeps the set it activated in storage, saved once.
#[tokio::test]
async fn a_link_published_again_before_the_settle_leaves_the_activated_set_stored() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    let answered = site.answered().await;
    {
        let mut db = site.f.server.db.write().await;
        let view: Arc<dyn ScPortStatus> = site.link.clone();
        db.publish_sc_ports(Some(view), &Default::default(), [0; 16])
            .unwrap();
        let republished = db.sc_port_snapshot(&port()).unwrap();
        assert!(
            republished.direct_initiate,
            "the publication changed nothing"
        );
    }
    let (reply, after) = answered.settle().await;
    assert!(matches!(reply, Apdu::SimpleAck(_)), "{reply:?}");
    after.run();
    assert_eq!(site.store.saves(), 1, "saved again after the guard");
    let stored = site.store.stored(port()).unwrap();
    assert!(!stored.direct_initiate, "the activated set was overwritten");
    site.stop().await;
}

/// A request aborted while its save runs leaves the save on the blocking
/// pool. Stop waits for it, so storage holds what that save left when
/// stop returns and nothing lands after.
#[tokio::test]
async fn stop_waits_for_a_save_an_aborted_activation_left_running() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    let held = site.abort_during_the_save().await;
    let store = Arc::clone(&site.store);
    let stopping = site.stop();
    tokio::pin!(stopping);
    tokio::select! {
        () = &mut stopping => panic!("stop returned while a save was running"),
        () = tokio::time::sleep(Duration::from_millis(300)) => {}
    }
    assert_eq!(store.saves(), 0);
    drop(held);
    stopping.await;
    assert_eq!(store.saves(), 1, "stop returned before the save landed");
    assert!(!store.stored(port()).unwrap().direct_initiate);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(store.saves(), 1, "a save landed after stop returned");
}

/// Storage that hangs holds stop up for 5 s at most: stop then warns and
/// returns, and the save lands when storage lets it. (Real time: a save
/// running holds a paused clock still.)
#[tokio::test]
async fn storage_that_hangs_holds_stop_up_for_five_seconds_at_most() {
    let (spy, _guard) = crate::server::warn_spy::WarnSpy::install();
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    let held = site.abort_during_the_save().await;
    let store = Arc::clone(&site.store);
    let began = std::time::Instant::now();
    site.stop().await;
    let waited = began.elapsed();
    assert!(waited >= SAVES_WAIT_AT_STOP, "{waited:?}");
    assert!(waited < SAVES_WAIT_AT_STOP * 4, "{waited:?}");
    assert_eq!(store.saves(), 0);
    let warned = spy.warnings();
    let named = |warning: &crate::server::warn_spy::Warning| {
        warning.message.contains("BACnet/SC port storage")
    };
    assert!(warned.iter().any(named), "{warned:?}");
    drop(held);
    while store.saves() == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// §6.14: VALIDATE_CHANGES has the link check a copy with no guard held,
/// and the verdict is recorded only for the change generation it was made
/// on. A WritePropertyMultiple that writes a value and then validates in
/// one request validates the copy made before its writes, so the verdict
/// is refused with OBJECT / BUSY and nothing is recorded.
#[tokio::test]
async fn a_validation_is_made_with_no_guard_held_for_one_generation() {
    let site = site(Some(policy(|_| true))).await;
    let result = || site.read(PropertyIdentifier::COMMAND_VALIDATION_RESULT);
    let never = result().await;
    site.link.refuse.store(true, Ordering::SeqCst);
    assert_eq!(site.command(Command::VALIDATE_CHANGES).await, None);
    assert_eq!(
        site.link.guards.seen("check"),
        [true],
        "checked under a guard"
    );
    let validated = result().await;
    assert_ne!(validated, never, "the link's refusal is recorded");
    // The verdict on the copy made ahead of the write would pass.
    site.link.refuse.store(false, Ordering::SeqCst);

    let validate = PropertyValue::Enumerated(Command::VALIDATE_CHANGES.to_raw());
    let mut request = BytesMut::new();
    WritePropertyMultipleRequest {
        list_of_write_access_specs: vec![WriteAccessSpecification {
            object_identifier: port(),
            list_of_properties: vec![
                element(ACCEPT, encoded(&off())),
                element(PropertyIdentifier::COMMAND, encoded(&validate)),
            ],
        }],
    }
    .encode(&mut request)
    .unwrap();
    let service = ConfirmedServiceChoice::WRITE_PROPERTY_MULTIPLE;
    let reply = dispatch(&site.f.server, service, request.freeze()).await;
    let Apdu::Error(error) = &reply else {
        panic!("an Error, not {reply:?}");
    };
    assert_eq!(
        (error.error_class, error.error_code),
        (ErrorClass::OBJECT, ErrorCode::BUSY)
    );
    assert_eq!(site.read(ACCEPT).await, off(), "the write before it took");
    assert_eq!(result().await, validated, "a stale verdict was recorded");
    assert!(site.link.guards.seen("check").iter().all(|free| *free));
    site.stop().await;
}

/// Two shapes the request path's instruction counts depend on
/// (`perf-counts`, #2852): a request's decisions on BACnet/SC port changes
/// have nothing to drop, since the audit every WriteProperty builds drops
/// what it carries; and the after-reply work every confirmed request's
/// future holds stays one vector, with an activation's reconnect as its
/// first hook.
#[test]
fn what_every_request_holds_keeps_its_shape() {
    use crate::server::reinitialize::AfterReply;
    use crate::server::sc_port_gate::Decided;
    assert!(!std::mem::needs_drop::<Decided>());
    assert_eq!(size_of::<AfterReply>(), size_of::<Vec<()>>());
}

/// §6.5: a link that refuses the waiting values at the check refuses the
/// request as a B/IP port's check does, before the handler, and the
/// values keep waiting.
#[tokio::test]
async fn a_failed_check_activates_nothing() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(ACCEPT, off()).await, None);
    site.link.refuse.store(true, Ordering::SeqCst);
    let invalid = (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA);
    assert_eq!(site.reinitialize(State::WARMSTART).await, Some(invalid));
    assert_eq!(site.restarts.load(Ordering::SeqCst), 0);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(true));
    assert_eq!(site.read(ACCEPT).await, off());
    site.stop().await;
}

/// The fallback runs on the runtime the activation ran on, whose handle
/// the reconnect took when it was made: dropped on a thread outside that
/// runtime, it still runs two seconds later there, not at the drop.
#[tokio::test(start_paused = true)]
async fn a_reconnect_dropped_off_its_runtime_still_waits_out_the_fallback_on_it() {
    use crate::server::sc_port_activation::{RECONNECT_FALLBACK, Reconnect};
    let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&ran);
    let reconnect = Reconnect::new(vec![ScPortReconnect::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    })])
    .unwrap();
    std::thread::spawn(move || drop(reconnect)).join().unwrap();
    assert_eq!(ran.load(Ordering::SeqCst), 0, "ran at the drop");
    tokio::time::sleep(RECONNECT_FALLBACK - Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(ran.load(Ordering::SeqCst), 0, "ran before the fallback");
    tokio::time::sleep(Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(ran.load(Ordering::SeqCst), 1);
}
