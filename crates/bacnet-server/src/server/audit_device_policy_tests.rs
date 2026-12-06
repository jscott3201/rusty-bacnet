//! The Device's own Audit_Level and Auditable_Operations, served beside its
//! recipient, govern the records of writes to the Device, and a change of
//! its Audit_Level is itself recorded (Clause 19.6.3, #2960).
use super::*;

#[tokio::test]
async fn the_devices_audit_level_governs_its_write_records() {
    let mut f = server(reporter()).await;
    let device = oid(ObjectType::DEVICE, 10);
    f.server
        .db
        .write()
        .await
        .get_mut(&device)
        .unwrap()
        .device_authority_internal()
        .unwrap()
        .set_audit_policy(ObjectAuditPolicy {
            level: Some(AuditLevel::NONE),
            ..Default::default()
        });
    let write = |property, value: PropertyValue| {
        dispatch(
            &f.server,
            ConfirmedServiceChoice::WRITE_PROPERTY,
            wp(device, property, encoded(&value), None),
        )
    };
    let description = PropertyIdentifier::DESCRIPTION;
    let text = |text: &str| PropertyValue::CharacterString(text.into());
    assert!(matches!(
        write(description, text("quiet")).await,
        Apdu::SimpleAck(_)
    ));
    settle().await;
    assert_eq!(count(&f), 0, "level NONE records nothing");
    let level = PropertyIdentifier::AUDIT_LEVEL;
    let all = PropertyValue::Enumerated(AuditLevel::AUDIT_ALL.to_raw());
    assert!(matches!(
        write(level, all.clone()).await,
        Apdu::SimpleAck(_)
    ));
    settle().await;
    assert_eq!(count(&f), 1, "the level change is recorded");
    assert!(matches!(
        write(description, text("heard")).await,
        Apdu::SimpleAck(_)
    ));
    settle().await;
    let records = notifications(&f.transport.sent);
    assert_eq!(records.len(), 2);
    let targets: Vec<_> = records
        .iter()
        .map(|request| {
            let record = &request.notifications[0];
            (
                record.target_object,
                record
                    .target_property
                    .as_ref()
                    .map(|p| p.property_identifier),
            )
        })
        .collect();
    assert_eq!(
        targets,
        [
            (Some(device), Some(level)),
            (Some(device), Some(description))
        ]
    );
    assert_eq!(
        f.server
            .db
            .read()
            .await
            .get(&device)
            .unwrap()
            .read_property(level, None)
            .unwrap(),
        all
    );
    f.server.stop().await.unwrap();
}
