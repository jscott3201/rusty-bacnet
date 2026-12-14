//! The application's own changes to a BACnet/SC port (#2852, design note
//! §6.4), through `BACnetServer::sc_port`: no policy is asked, and
//! everything else is a peer's request's. A staged value waits and is
//! audited as a write, an activation takes the gate's turn and the one
//! counted save, puts storage back after a refusal, and is recorded as a
//! ReinitializeDevice's is; a call that would do nothing is refused, and
//! so is every call once stop has begun.
use super::*;
use crate::sc_port_change::{ScPortActivation, ScPortApiError, ScPortStage};
use bacnet_types::constructed::BACnetHealth;
use std::task::Poll;

const SUCCESS: (ErrorClass, ErrorCode) = (ErrorClass::OBJECT, ErrorCode::SUCCESS);

impl Site {
    /// The application's hold on port 2.
    pub(super) fn api(
        &self,
    ) -> crate::server::ScPortControl<'_, crate::server::test_transport::TestTransport> {
        self.f.server.sc_port(2)
    }

    /// Whether direct initiate is on in the copy in effect (the row reads
    /// what waits).
    async fn initiates(&self) -> bool {
        let db = self.f.server.db.read().await;
        db.sc_port_snapshot_internal(&port())
            .unwrap()
            .direct_initiate
    }

    /// The decisions counted on the policy's account, every kind.
    fn policy_decisions(&self) -> u64 {
        let counters = self.f.server.sc_port_decision_counters();
        [
            counters.direct_initiate,
            counters.direct_accept,
            counters.operational_certificate,
            counters.issuer_certificate,
            counters.command,
            counters.activate,
        ]
        .iter()
        .map(|kind| kind.allow_total + kind.deny_total)
        .sum()
    }
}

fn result(health: &BACnetHealth) -> (ErrorClass, ErrorCode) {
    health.result
}

/// The application stages, validates and activates with no policy at all:
/// nothing is asked or counted as a policy's decision, the value waits
/// until the activation, which saves once, swaps, reconnects and leaves
/// the handler for restarts unrun; each call is audited from the local
/// device, the activation as a GENERAL record naming what is in effect.
#[tokio::test]
async fn the_application_stages_validates_and_activates_without_a_policy() {
    let site = site(None).await;
    site.api()
        .stage(ScPortStage::DirectInitiate(false))
        .await
        .unwrap();
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(true));
    assert!(site.initiates().await);
    let health = site.api().validate().await.unwrap();
    assert_eq!(result(&health), SUCCESS);
    assert_eq!(site.store.saves(), 0, "a validation saves nothing");
    site.api().activate().await.unwrap();
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    assert_eq!(site.link.reconnected.load(Ordering::SeqCst), 1);
    assert_eq!(site.store.saves(), 1);
    assert!(!site.store.stored(port()).unwrap().direct_initiate);
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(false));
    assert!(!site.initiates().await);
    assert_eq!(site.restarts.load(Ordering::SeqCst), 0);
    assert_eq!(site.policy_decisions(), 0);

    let records = site.records().await;
    assert_eq!(records.len(), 3, "{records:?}");
    let device = crate::local_device::initiating_device(&site.f.server.config.device);
    for record in &records {
        // From the local device, with no request's invoke ID.
        assert_eq!(record.source_device, BACnetRecipient::Device(device));
        assert_eq!(record.target_device, record.source_device);
        assert_eq!(record.invoke_id, None);
        assert_eq!(record.target_object, Some(port()));
        assert_eq!(record.result, None);
    }
    let [staged, validated, activated] = &records[..] else {
        unreachable!()
    };
    assert_eq!(staged.operation, AuditOperation::WRITE);
    assert_eq!(
        staged.target_property.as_ref().unwrap().property_identifier,
        INITIATE
    );
    assert_eq!(validated.operation, AuditOperation::WRITE);
    let command = validated
        .target_property
        .as_ref()
        .unwrap()
        .property_identifier;
    assert_eq!(command, PropertyIdentifier::COMMAND);
    assert_eq!(activated.operation, AuditOperation::GENERAL);
    let comment = activated.target_comment.as_deref().unwrap();
    assert!(comment.contains("Network Port 2"), "{comment}");
    assert!(
        comment.contains("operational -, issuer 1 -, issuer 2 -"),
        "{comment}"
    );
    site.stop().await;
}

/// A call that would be taken and then do nothing is refused (#2886):
/// an instance with no BACnet/SC port, a port that takes no changes, and
/// an activation with nothing waiting, which saves nothing.
#[tokio::test]
async fn a_call_that_would_do_nothing_is_refused() {
    let site = site(None).await;
    let unknown = site
        .f
        .server
        .sc_port(9)
        .stage(ScPortStage::DirectAccept(false));
    let unknown = unknown.await.unwrap_err();
    assert!(
        matches!(unknown, ScPortApiError::UnknownPort { instance: 9 }),
        "{unknown:?}"
    );
    let beyond = site
        .f
        .server
        .sc_port(u32::MAX)
        .activate()
        .await
        .unwrap_err();
    assert!(
        matches!(beyond, ScPortApiError::UnknownPort { .. }),
        "{beyond:?}"
    );
    let idle = site.api().activate().await.unwrap_err();
    assert!(
        matches!(idle, ScPortApiError::NothingWaits { instance: 2 }),
        "{idle:?}"
    );
    assert_eq!(site.store.saves(), 0);
    site.assert_untouched().await;
    // A port has two issuer slots.
    let slot = ScPortStage::IssuerCertificate {
        slot: 3,
        pem: Vec::new(),
    };
    let ScPortApiError::Refused(slot) = site.api().stage(slot).await.unwrap_err() else {
        panic!("refused as out of range");
    };
    let range = (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE);
    assert_eq!(bacnet_device_core::reply::error_fields(&slot), range);
    site.stop().await;

    // Two ports on one link: neither takes a change.
    let shared = site_with(None, true).await;
    let calls = [
        shared.api().stage(ScPortStage::DirectInitiate(false)).await,
        shared.api().validate().await.map(drop),
        shared.api().activate().await,
    ];
    for call in calls {
        let refused = call.unwrap_err();
        assert!(
            matches!(refused, ScPortApiError::TakesNoChanges { instance: 2 }),
            "{refused:?}"
        );
    }
    shared.assert_untouched().await;
    shared.stop().await;
}

/// The one rule decides: a server whose start says no change can be
/// activated (here, no storage) refuses every call with that reason, and
/// nothing is left waiting that could never take effect.
#[tokio::test]
async fn activation_off_refuses_every_call() {
    let mut site = site(None).await;
    site.f.server.config_mut().sc_port_persistence = None;
    site.f.server.own_sc_ports_for_test().await;
    assert_eq!(
        site.f.server.sc_port_activation(),
        ScPortActivation::NotConfigured
    );
    let calls = [
        site.api().stage(ScPortStage::DirectInitiate(false)).await,
        site.api().validate().await.map(drop),
        site.api().activate().await,
    ];
    for call in calls {
        let refused = call.unwrap_err();
        let off = ScPortApiError::ActivationOff(ScPortActivation::NotConfigured);
        assert_eq!(refused.to_string(), off.to_string());
    }
    site.assert_untouched().await;
    assert!(site.records().await.is_empty());
    site.stop().await;
}

/// Once stop has begun every call is refused, and nothing changes.
#[tokio::test]
async fn a_call_after_stop_is_refused() {
    let mut site = site(None).await;
    site.f.server.stop().await.unwrap();
    let calls = [
        site.api().stage(ScPortStage::DirectInitiate(false)).await,
        site.api().validate().await.map(drop),
        site.api().activate().await,
    ];
    for call in calls {
        let refused = call.unwrap_err();
        assert!(matches!(refused, ScPortApiError::Stopped), "{refused:?}");
    }
    site.assert_untouched().await;
}

/// The activation is for the values the link prepared: a peer's write
/// that lands before the save, or after it, moves the generation, and the
/// activation is refused as a ReinitializeDevice's would be, with neither
/// value in effect; refused after the save, storage is put back.
#[tokio::test]
async fn an_activation_overtaken_by_a_write_is_refused() {
    for (after_save, saves) in [(false, 0), (true, 2)] {
        let site = site(Some(policy(|_| true))).await;
        site.api()
            .stage(ScPortStage::DirectInitiate(false))
            .await
            .unwrap();
        let gate = &site.f.server.sc_ports;
        let pause = match after_save {
            false => &gate.after_decision,
            true => &gate.after_save,
        };
        pause.arm();
        let lands_between = async {
            pause.reached().await;
            let written = site.write(ACCEPT, off()).await;
            pause.resume();
            written
        };
        let (activated, written) = tokio::join!(site.api().activate(), lands_between);
        assert_eq!(written, None);
        let ScPortApiError::Refused(refused) = activated.unwrap_err() else {
            panic!("refused as undecided");
        };
        assert_eq!(bacnet_device_core::reply::error_fields(&refused), DENIED);
        // No policy was asked, but a refusal for want of a decision counts.
        let activate = site.f.server.sc_port_decision_counters().activate;
        assert_eq!((activate.allow_total, activate.deny_total), (0, 1));
        assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
        assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(true));
        assert!(site.initiates().await);
        assert_eq!(site.store.saves(), saves, "after the save: {after_save}");
        let stored = site
            .store
            .stored(port())
            .map(|stored| stored.direct_initiate);
        assert_ne!(stored, Some(false), "storage holds what is in effect");
        // Asked again, both go in.
        site.api().activate().await.unwrap();
        let db = site.f.server.db.read().await;
        let in_effect = db.sc_port_snapshot_internal(&port()).unwrap();
        assert!(!in_effect.direct_initiate && !in_effect.direct_accept);
        drop(db);
        site.stop().await;
    }
}

/// A refusal after the save puts storage back, as a request's does; a
/// roll-back save that fails is counted, and the count reads through the
/// API. The refusal is recorded on the port with its Result.
#[tokio::test]
async fn a_roll_back_that_fails_counts_through_the_api() {
    let site = site(None).await;
    site.api()
        .stage(ScPortStage::DirectInitiate(false))
        .await
        .unwrap();
    site.link.refuse_swap.store(true, Ordering::SeqCst);
    site.store.fail(&[2]);
    let refused = site.api().activate().await.unwrap_err();
    assert!(matches!(refused, ScPortApiError::Refused(_)), "{refused:?}");
    assert_eq!(site.store.saves(), 2, "the save, then the roll-back");
    assert_eq!(site.api().storage_rollback_failures(), 1);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(true));
    assert!(site.initiates().await);
    let records = site.records().await;
    let record = records.last().unwrap();
    assert_eq!(record.operation, AuditOperation::GENERAL);
    assert!(record.result.is_some(), "{record:?}");

    // A roll-back that lands leaves storage as it was before.
    site.store.fail(&[]);
    let before = site.store.stored(port());
    assert!(site.api().activate().await.is_err());
    assert_eq!(site.store.saves(), 4);
    assert_eq!(site.api().storage_rollback_failures(), 1);
    let in_effect = {
        let db = site.f.server.db.read().await;
        db.sc_port_snapshot_internal(&port())
    };
    assert_eq!(site.store.stored(port()), in_effect);
    assert_ne!(site.store.stored(port()), before);
    site.stop().await;
}

/// The activation's save is the counted one: a caller that stops polling
/// leaves its task running, stop aborts the task as it aborts a request,
/// finds the save counted and waits for it to land.
#[tokio::test]
async fn stop_waits_for_a_save_an_api_activation_left_running() {
    let site = site(None).await;
    site.api()
        .stage(ScPortStage::DirectInitiate(false))
        .await
        .unwrap();
    site.store.hold();
    let held = store::Releases(Arc::clone(&site.store));
    tokio::select! {
        done = site.api().activate() => panic!("activated: {done:?}"),
        () = site.store.begun() => {}
    }
    let (store, saves) = (
        Arc::clone(&site.store),
        Arc::clone(&site.f.server.sc_ports.saves),
    );
    saves.at_stop.arm();
    let stopping = site.stop();
    tokio::pin!(stopping);
    tokio::select! {
        () = &mut stopping => panic!("stop returned without waiting for the save"),
        () = saves.at_stop.reached() => {}
    }
    saves.at_stop.resume();
    let polled = std::future::poll_fn(|context| Poll::Ready(stopping.as_mut().poll(context)));
    assert!(
        polled.await.is_pending(),
        "stop returned while the save was held"
    );
    assert_eq!(store.saves(), 0);
    drop(held);
    stopping.await;
    assert_eq!(store.saves(), 1, "stop returned before the save landed");
}

/// A call whose task panics (here the link's check) is refused, not
/// reported as a stop, and the server goes on taking calls.
#[tokio::test]
async fn a_call_that_panics_is_refused_not_stopped() {
    let site = site(None).await;
    site.link.panics.store(true, Ordering::SeqCst);
    let refused = site.api().validate().await.unwrap_err();
    let ScPortApiError::Refused(refused) = refused else {
        panic!("{refused:?}");
    };
    let other = (ErrorClass::SERVICES, ErrorCode::OTHER);
    assert_eq!(bacnet_device_core::reply::error_fields(&refused), other);
    site.link.panics.store(false, Ordering::SeqCst);
    assert_eq!(result(&site.api().validate().await.unwrap()), SUCCESS);
    site.stop().await;
}
