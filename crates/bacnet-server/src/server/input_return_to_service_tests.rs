//! An Input that a client returns to service with WriteProperty serves its
//! application's latest value, and the server reports that value as it
//! reports any write's: to COV subscribers, and through intrinsic reporting
//! (#3156).

use super::*;
use bacnet_objects::binary::BinaryInputObject;

const OOS: PropertyIdentifier = PropertyIdentifier::OUT_OF_SERVICE;

fn bi1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::BINARY_INPUT, 1).unwrap()
}

fn msi1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::MULTI_STATE_INPUT, 1).unwrap()
}

/// AI-1 alarming outside 20 to 80, BI-1 alarming on ACTIVE and MSI-1 on
/// state 3, each reporting every transition.
async fn inputs() -> Gap {
    Gap::start_with(|db| {
        let mut ai = AnalogInputObject::new(1, "AI-1", EngineeringUnits::DEGREES_CELSIUS).unwrap();
        let both_limits = PropertyValue::BitString {
            unused_bits: 6,
            data: vec![0xC0],
        };
        for (property, value) in [
            (PropertyIdentifier::HIGH_LIMIT, PropertyValue::Real(80.0)),
            (PropertyIdentifier::LOW_LIMIT, PropertyValue::Real(20.0)),
            (PropertyIdentifier::LIMIT_ENABLE, both_limits),
        ] {
            ai.write_property(property, None, value, None).unwrap();
        }
        ai.set_present_value(50.0);
        let mut msi = MultiStateInputObject::new(1, "MSI-1", 3).unwrap();
        msi.set_alarm_values(vec![3]).unwrap();
        let objects: [Box<dyn BACnetObject>; 3] = [
            Box::new(ai),
            Box::new(BinaryInputObject::new(1, "BI-1").unwrap()),
            Box::new(msi),
        ];
        for mut object in objects {
            object
                .write_property(
                    PropertyIdentifier::EVENT_ENABLE,
                    None,
                    all_transitions(),
                    None,
                )
                .unwrap();
            db.add(object).unwrap();
        }
    })
    .await
}

impl Gap {
    /// The client's WriteProperty, acknowledged.
    async fn client_writes(
        &self,
        oid: ObjectIdentifier,
        property: PropertyIdentifier,
        value: PropertyValue,
    ) {
        let id = self.send_write(&WRITER, oid, property, value).await;
        self.acknowledged(&WRITER, id).await;
    }

    async fn present_value(&self, oid: ObjectIdentifier) -> PropertyValue {
        self.server.read_local(&oid, PV, None).await.unwrap()
    }

    /// A SubscribeCOVProperty on Present_Value alone, which Status_Flags'
    /// change by itself doesn't fire.
    async fn subscribe_present_value(&self, oid: ObjectIdentifier) {
        let mut table = self.server.cov_table.write().await;
        table
            .subscribe(CovSubscription {
                subscriber_mac: MacAddr::from_slice(&SUBSCRIBER),
                subscriber_network: None,
                subscriber_process_identifier: 1,
                monitored_object_identifier: oid,
                issue_confirmed_notifications: false,
                expires_at: None,
                last_notified_observation: None,
                monitored_property: Some(PV),
                monitored_property_array_index: None,
                cov_increment: None,
                notification_kind: CovNotificationKind::Single,
                timestamped: false,
            })
            .unwrap();
    }

    /// The Present_Value of each COV notification the subscriber got since
    /// the log was last cleared, encoded, once the server has settled.
    async fn notified_values(&self) -> Vec<Vec<u8>> {
        tokio::time::sleep(Duration::from_millis(20)).await;
        self.sent
            .unicasts()
            .into_iter()
            .filter(|frame| frame.mac.as_slice() == SUBSCRIBER)
            .map(|frame| {
                let Apdu::UnconfirmedRequest(request) = frame.apdu() else {
                    panic!("the subscriber gets notifications only");
                };
                let report = CovNotificationRequest::decode(&request.service_request).unwrap();
                let value = report
                    .list_of_values
                    .iter()
                    .find(|value| value.property_identifier == PV);
                value.expect("Present_Value reported").value.clone()
            })
            .collect()
    }
}

/// For each type: the value given meanwhile changes nothing a subscriber is
/// told of, and the return notifies it.
#[tokio::test(start_paused = true)]
async fn a_subscriber_hears_the_value_the_return_brings_back() {
    let site = inputs().await;
    for (oid, simulated, given) in [
        (ai(1), PropertyValue::Real(60.0), PropertyValue::Real(30.0)),
        (
            bi1(),
            PropertyValue::Enumerated(1),
            PropertyValue::Enumerated(0),
        ),
        (
            msi1(),
            PropertyValue::Unsigned(1),
            PropertyValue::Unsigned(2),
        ),
    ] {
        site.client_writes(oid, OOS, PropertyValue::Boolean(true))
            .await;
        site.client_writes(oid, PV, simulated.clone()).await;
        site.subscribe_present_value(oid).await;
        // The first report after subscribing sets what the next compare to.
        site.sent.clear();
        site.server
            .set_present_value_local(&oid, given.clone())
            .await
            .unwrap();
        assert_eq!(site.present_value(oid).await, simulated);
        let told = site.notified_values().await;
        assert!(
            told.iter()
                .all(|value| *value == encoded(simulated.clone())),
            "{oid:?}: {told:?}"
        );

        site.sent.clear();
        site.client_writes(oid, OOS, PropertyValue::Boolean(false))
            .await;
        assert_eq!(site.present_value(oid).await, given);
        assert_eq!(site.notified_values().await, [encoded(given)], "{oid:?}");
    }
}

/// The value the return brings back is in alarm, the client's was not: the
/// return commits the transition and sends its notification.
#[tokio::test(start_paused = true)]
async fn the_return_alarms_on_the_value_it_brings_back() {
    let site = inputs().await;
    for (oid, simulated, given, state) in [
        (
            ai(1),
            PropertyValue::Real(60.0),
            PropertyValue::Real(90.0),
            EventState::HIGH_LIMIT,
        ),
        (
            bi1(),
            PropertyValue::Enumerated(0),
            PropertyValue::Enumerated(1),
            EventState::OFFNORMAL,
        ),
        (
            msi1(),
            PropertyValue::Unsigned(1),
            PropertyValue::Unsigned(3),
            EventState::OFFNORMAL,
        ),
    ] {
        site.sent.clear();
        site.client_writes(oid, OOS, PropertyValue::Boolean(true))
            .await;
        site.client_writes(oid, PV, simulated).await;
        site.server
            .set_present_value_local(&oid, given)
            .await
            .unwrap();
        assert_eq!(site.event_state(oid).await, EventState::NORMAL.to_raw());
        assert_eq!(site.events(), []);

        site.client_writes(oid, OOS, PropertyValue::Boolean(false))
            .await;
        assert_eq!(site.event_state(oid).await, state.to_raw());
        assert_eq!(site.wait_for_events(1).await, [(oid, state)]);
    }
}

/// A client's simulated alarm ends with the return: the value given before
/// is normal again.
#[tokio::test(start_paused = true)]
async fn the_return_ends_a_simulated_alarm() {
    let site = inputs().await;
    let oid = ai(1);
    site.server
        .set_present_value_local(&oid, PropertyValue::Real(30.0))
        .await
        .unwrap();
    site.client_writes(oid, OOS, PropertyValue::Boolean(true))
        .await;
    site.client_writes(oid, PV, PropertyValue::Real(99.0)).await;
    assert_eq!(
        site.wait_for_events(1).await,
        [(oid, EventState::HIGH_LIMIT)]
    );
    site.client_writes(oid, OOS, PropertyValue::Boolean(false))
        .await;
    assert_eq!(site.present_value(oid).await, PropertyValue::Real(30.0));
    assert_eq!(
        site.wait_for_events(2).await,
        [(oid, EventState::HIGH_LIMIT), (oid, EventState::NORMAL)]
    );
}

/// The Binary Input's physical route: the state read meanwhile reaches the
/// subscriber through Polarity on the return.
#[tokio::test(start_paused = true)]
async fn a_physical_state_read_meanwhile_is_reported_on_the_return() {
    let site = inputs().await;
    let oid = bi1();
    site.client_writes(oid, OOS, PropertyValue::Boolean(true))
        .await;
    let reverse = bacnet_types::enums::Polarity::REVERSE;
    site.server.set_polarity_local(&oid, reverse).await.unwrap();
    site.subscribe_present_value(oid).await;
    site.server
        .set_physical_input_local(&oid, false)
        .await
        .unwrap();
    assert_eq!(site.present_value(oid).await, PropertyValue::Enumerated(0));

    site.notified_values().await;
    site.sent.clear();
    site.client_writes(oid, OOS, PropertyValue::Boolean(false))
        .await;
    let active = PropertyValue::Enumerated(1);
    assert_eq!(site.notified_values().await, [encoded(active)]);
    assert_eq!(
        site.wait_for_events(1).await,
        [(oid, EventState::OFFNORMAL)]
    );
}
