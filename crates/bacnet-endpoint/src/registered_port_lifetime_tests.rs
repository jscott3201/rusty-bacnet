//! Controlled real B/IP cleanup proves leases outlive cancelled caller waiters.
use super::*;
use crate::{Node, read_only_server};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::{
    bip::BipTransport,
    test_transport::{SendMode, TestTransport, TestTransportBuilder},
};
use std::future::Future;
use std::{
    net::Ipv4Addr,
    sync::{
        Mutex as SyncMutex, Weak,
        atomic::{AtomicBool, AtomicU8},
    },
    time::Duration,
};
use tokio::sync::{Notify, Semaphore};

struct Control {
    stop_entered: Notify,
    stop_finished: Notify,
    release: Semaphore,
    started: Notify,
    start_release: Semaphore,
    hold_start: AtomicBool,
    mismatch: AtomicBool,
    stop_outcome: AtomicU8,
    lease: SyncMutex<Weak<()>>,
}
impl Control {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            stop_entered: Notify::new(),
            stop_finished: Notify::new(),
            release: Semaphore::new(0),
            started: Notify::new(),
            start_release: Semaphore::new(0),
            hold_start: AtomicBool::new(false),
            mismatch: AtomicBool::new(false),
            stop_outcome: AtomicU8::new(0),
            lease: SyncMutex::new(Weak::new()),
        })
    }
    fn alive(&self) -> bool {
        self.lease.lock().unwrap().strong_count() != 0
    }
}
/// A real B/IP link whose lease, start and stop `control` holds and
/// observes, and whose Network Port goes missing once started, when
/// `control.mismatch` says. Its egress limit is asymmetric on purpose: port
/// publication must use the local 1476.
fn controlled(control: Arc<Control>) -> TestTransport {
    controlled_builder(control).build()
}

fn controlled_builder(control: Arc<Control>) -> TestTransportBuilder {
    let bound = Arc::new(AtomicBool::new(false));
    let (port_control, lease_control, started_control, start_control, stop_control, after_control) = (
        control.clone(),
        control.clone(),
        control.clone(),
        control.clone(),
        control.clone(),
        control,
    );
    let started = Arc::clone(&bound);
    TestTransport::builder()
        .inner(BipTransport::new(
            Ipv4Addr::LOCALHOST,
            0,
            Ipv4Addr::BROADCAST,
        ))
        .unicast(SendMode::Forward)
        .broadcast(SendMode::Forward)
        .egress_limit(480)
        .on_bip_port(move |port| {
            if bound.load(Ordering::SeqCst) && port_control.mismatch.load(Ordering::SeqCst) {
                None
            } else {
                port
            }
        })
        .on_retain_lease(move |lease| *lease_control.lease.lock().unwrap() = Arc::downgrade(lease))
        .on_started(move |_| {
            started.store(true, Ordering::SeqCst);
            started_control.started.notify_one();
        })
        .after_start(move || {
            let control = start_control.clone();
            async move {
                if control.hold_start.load(Ordering::SeqCst) {
                    control.start_release.acquire().await.unwrap().forget();
                }
                Ok(())
            }
        })
        .before_stop(move || {
            let control = stop_control.clone();
            async move {
                control.stop_entered.notify_one();
                control.release.acquire().await.unwrap().forget();
                match control.stop_outcome.load(Ordering::SeqCst) {
                    1 => {
                        return Err(Error::Transport(std::io::Error::other(
                            "injected registered stop failure",
                        )));
                    }
                    2 => panic!("injected registered stop panic"),
                    _ => {}
                }
                Ok(())
            }
        })
        .after_stop(move || {
            after_control.stop_finished.notify_one();
            async { Ok(()) }
        })
}
fn port() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1).unwrap()
}
fn identity() -> crate::DeviceIdentity {
    crate::DeviceIdentity::new(785, 555)
        .unwrap()
        .with_bip_port(1, 0, Ipv4Addr::LOCALHOST, 0)
        .unwrap()
}
async fn wait(notify: &Notify) {
    tokio::time::timeout(Duration::from_secs(3), notify.notified())
        .await
        .unwrap();
}
async fn assert_protected(db: &Arc<RwLock<ObjectDatabase>>) {
    let mut db = db.write().await;
    assert!(db.remove(&port()).is_err());
    assert!(
        db.with_object_adapter(&port(), |_| panic!("protected callback"))
            .is_err()
    );
    let replacement = bacnet_objects::network_port::NetworkPortObject::new_bip(
        1,
        "replacement",
        Default::default(),
    )
    .unwrap();
    assert!(db.add(Box::new(replacement)).is_err());
    assert!(
        db.get_mut(&port())
            .unwrap()
            .write_property(
                PropertyIdentifier::OUT_OF_SERVICE,
                None,
                PropertyValue::Boolean(true),
                None
            )
            .is_err()
    );
}
async fn server(control: Arc<Control>) -> bacnet_server::server::BACnetServer<TestTransport> {
    let id = identity();
    let mut config = crate::identity::server_config(&id);
    config.registered_network_port = Some(port());
    bacnet_server::server::BACnetServer::start(
        config,
        id.build_database().unwrap(),
        controlled(control),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn registered_port_server_cancelled_stop_then_drop_retains_cleanup_lease() {
    let control = Control::new();
    let mut server = server(control.clone()).await;
    let db = server.database().clone();
    {
        let stop = server.stop();
        tokio::pin!(stop);
        tokio::select! { result = &mut stop => panic!("cleanup unexpectedly ended: {result:?}"), _ = wait(&control.stop_entered) => {} }
    }
    assert_protected(&db).await;
    drop(server);
    assert_protected(&db).await;
    assert!(control.alive());
    control.release.add_permits(1);
    wait(&control.stop_finished).await;
    assert!(!control.alive());
    assert!(db.write().await.remove(&port()).unwrap().is_some());
}

#[tokio::test]
async fn registered_port_server_cleanup_error_keeps_lease_for_retry() {
    let control = Control::new();
    let mut server = server(control.clone()).await;
    let db = server.database().clone();
    control.stop_outcome.store(1, Ordering::SeqCst);
    control.release.add_permits(1);
    assert!(server.stop().await.is_err());
    assert_protected(&db).await;
    assert!(control.alive());
    control.stop_outcome.store(0, Ordering::SeqCst);
    control.release.add_permits(1);
    server.stop().await.unwrap();
    assert!(!control.alive());
    assert!(db.write().await.remove(&port()).unwrap().is_some());
}

#[tokio::test]
async fn registered_port_failed_postbind_start_cleanup_survives_caller_cancel() {
    let control = Control::new();
    control.mismatch.store(true, Ordering::SeqCst);
    let id = identity();
    let mut config = crate::identity::server_config(&id);
    config.registered_network_port = Some(port());
    let task = tokio::spawn(bacnet_server::server::BACnetServer::start(
        config,
        id.build_database().unwrap(),
        controlled(control.clone()),
    ));
    wait(&control.stop_entered).await;
    assert!(control.alive());
    task.abort();
    assert!(matches!(task.await, Err(error) if error.is_cancelled()));
    assert!(control.alive());
    control.release.add_permits(1);
    wait(&control.stop_finished).await;
    assert!(!control.alive());
}

#[tokio::test]
async fn registered_port_endpoint_cancelled_start_and_stop_join_same_cleanup() {
    let control = Control::new();
    control.hold_start.store(true, Ordering::SeqCst);
    let id = identity();
    let mut session = Node::builder(Prebuilt::new(controlled(control.clone())))
        .database(id.build_database().unwrap())
        .device(id)
        .registered_network_port(port())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    let db = session.database.as_ref().unwrap().clone();
    {
        let start = session.start();
        tokio::pin!(start);
        tokio::select! { result = &mut start => panic!("held start returned: {result:?}"), _ = wait(&control.started) => {} }
    }
    assert!(session.bip_local_address().is_none());
    assert_protected(&db).await;
    {
        let stop = session.stop();
        tokio::pin!(stop);
        tokio::select! { result = &mut stop => panic!("held stop returned: {result:?}"), _ = wait(&control.stop_entered) => {} }
    }
    assert_protected(&db).await;
    control.release.add_permits(1);
    session.stop().await.unwrap();
    assert!(!control.alive());
    assert!(db.write().await.remove(&port()).unwrap().is_some());
}

#[tokio::test]
async fn registered_port_endpoint_cleanup_error_is_reported() {
    let control = Control::new();
    let id = identity();
    let mut session = Node::builder(Prebuilt::new(controlled(control.clone())))
        .database(id.build_database().unwrap())
        .device(id)
        .registered_network_port(port())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    control.stop_outcome.store(1, Ordering::SeqCst);
    control.release.add_permits(1);
    assert!(session.stop().await.is_err());
    assert!(session.bip_local_address().is_none());
    tokio::time::timeout(Duration::from_secs(3), async {
        while control.alive() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        session
            .database
            .as_ref()
            .unwrap()
            .write()
            .await
            .remove(&port())
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn registered_port_server_cleanup_panic_releases_only_with_final_abort() {
    let control = Control::new();
    let mut server = server(control.clone()).await;
    let db = server.database().clone();
    control.stop_outcome.store(2, Ordering::SeqCst);
    control.release.add_permits(1);
    assert!(server.stop().await.is_err());
    assert!(server.stop().await.is_err());
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let Some(hold) = control.lease.lock().unwrap().upgrade() else {
                break;
            };
            assert_protected(&db).await;
            drop(hold);
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(db.write().await.remove(&port()).unwrap().is_some());
}

#[tokio::test]
async fn registered_port_active_endpoint_cancelled_stop_retains_and_then_releases() {
    let control = Control::new();
    let id = identity();
    let mut session = Node::builder(Prebuilt::new(controlled(control.clone())))
        .database(id.build_database().unwrap())
        .device(id)
        .registered_network_port(port())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    let db = session.database.as_ref().unwrap().clone();
    {
        let stop = session.stop();
        tokio::pin!(stop);
        tokio::select! { result=&mut stop => panic!("held stop returned: {result:?}"), _=wait(&control.stop_entered)=>{} }
    }
    assert!(session.bip_local_address().is_none());
    assert_protected(&db).await;
    control.release.add_permits(1);
    session.stop().await.unwrap();
    assert!(!control.alive());
    assert!(db.write().await.remove(&port()).unwrap().is_some());
}

#[tokio::test]
async fn both_registered_bip_snapshots_use_local_capacity_not_smaller_egress() {
    let control = Control::new();
    let mut full = server(control.clone()).await;
    assert_eq!(
        full.database()
            .read()
            .await
            .get(&port())
            .unwrap()
            .read_property(PropertyIdentifier::APDU_LENGTH, None)
            .unwrap(),
        PropertyValue::Unsigned(1476)
    );
    control.release.add_permits(1);
    full.stop().await.unwrap();

    let control = Control::new();
    let id = identity();
    let mut session = Node::builder(Prebuilt::new(controlled(control.clone())))
        .database(id.build_database().unwrap())
        .device(id)
        .registered_network_port(port())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    assert_eq!(
        session
            .database
            .as_ref()
            .unwrap()
            .read()
            .await
            .get(&port())
            .unwrap()
            .read_property(PropertyIdentifier::APDU_LENGTH, None)
            .unwrap(),
        PropertyValue::Unsigned(1476)
    );
    control.release.add_permits(1);
    session.stop().await.unwrap();
}

/// A session over a registered port, its stop not held.
async fn registered(link: TestTransport) -> Node<TestTransport> {
    let id = identity();
    Node::builder(Prebuilt::new(link))
        .database(id.build_database().unwrap())
        .device(id)
        .registered_network_port(port())
        .server(read_only_server())
        .build()
        .await
        .unwrap()
}

/// Whether the session's database is marked served.
async fn served(session: &Node<TestTransport>) -> bool {
    let db = session.database.as_ref().expect("the session's database");
    db.read().await.is_served()
}

/// A task queued on the database's write lock while the start's preflight
/// holds it (here, as the preflight hands the port's lease over) neither
/// refuses the start nor wedges it (#2846): the session marked the
/// database served under the preflight's own guard, so nothing after the
/// reservation asks for the lock without waiting. The writer gets its turn
/// as the link starts, and the start goes on.
#[tokio::test]
async fn a_writer_queued_during_the_preflight_does_not_refuse_the_start() {
    let control = Control::new();
    control.release.add_permits(1);
    let shared: Arc<SyncMutex<Option<Arc<RwLock<ObjectDatabase>>>>> = Arc::default();
    let wrote = Arc::new(AtomicBool::new(false));
    let (hook_db, hook_wrote) = (Arc::clone(&shared), Arc::clone(&wrote));
    let link = controlled_builder(control)
        .on_retain_lease(move |_| {
            let db = hook_db.lock().unwrap().take().expect("one reservation");
            // Queue the writer now, behind the preflight's guard, and let
            // a task finish it once the start yields.
            let mut writer = Box::pin(db.write_owned());
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(
                writer.as_mut().poll(&mut context).is_pending(),
                "the preflight holds the guard"
            );
            let wrote = Arc::clone(&hook_wrote);
            tokio::spawn(async move {
                let guard = writer.await;
                wrote.store(true, Ordering::SeqCst);
                drop(guard);
            });
        })
        // The writer's turn, before the session builds its server.
        .after_start(|| async {
            tokio::task::yield_now().await;
            Ok(())
        })
        .build();
    let mut session = registered(link).await;
    *shared.lock().unwrap() = session.database.clone();
    tokio::time::timeout(Duration::from_secs(3), session.start())
        .await
        .expect("the start is not wedged")
        .expect("the start is not refused");
    assert!(wrote.load(Ordering::SeqCst), "the writer had its turn");
    assert!(served(&session).await);
    session.stop().await.unwrap();
}

/// A start the preflight refuses after it bound the Device and marked the
/// database served (here the link reports no B/IP port to register)
/// leaves nothing behind: no mark and no reservation, so the same session
/// starts once the cause is gone.
#[tokio::test]
async fn a_start_refused_late_in_the_preflight_can_be_retried() {
    let control = Control::new();
    control.release.add_permits(1);
    let absent = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&absent);
    let link = controlled_builder(control)
        .on_bip_port(move |port| (!flag.load(Ordering::SeqCst)).then_some(port).flatten())
        .build();
    let mut session = registered(link).await;
    let refused = session.start().await.unwrap_err();
    assert!(refused.database().is_none(), "{refused}");
    assert!(session.can_start());
    assert!(!served(&session).await);
    absent.store(false, Ordering::SeqCst);
    session.start().await.unwrap();
    assert!(served(&session).await);
    session.stop().await.unwrap();
}
