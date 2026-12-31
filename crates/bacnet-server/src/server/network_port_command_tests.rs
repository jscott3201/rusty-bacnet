//! VALIDATE_CHANGES and DISCARD_CHANGES written to a registered B/IP port's
//! Command at claim 24 (#3014, Addendum 135-2020cc, Clauses 12.56.14 and
//! 12.56.Y28), on a real `BipTransport` BBMD: the verdict reads back over
//! the wire, with the BBMD's tables, the pending values and a later
//! activation as they would be without it, and a discarded set no longer
//! keeps ReinitializeDevice refused.

use super::network_port_activation_tests::{FALSE, TRUE, reinitialize, wp};
use super::network_port_mode_tests::{host, port_oid, property_list, rp};
use super::*;
use bacnet_encoding::constructed::{decode_health, encode_bdt_entry_list, encode_host_n_port};
use bacnet_objects::DeviceIdentity;
use bacnet_objects::command::CommandObject;
use bacnet_test_support::wait_until;
use bacnet_transport::bbmd::BdtEntry;
use bacnet_types::constructed::{
    BACnetActionCommand, BACnetActionList, BACnetBDTEntry, BACnetHealth, BACnetHostNPort,
    UNSPECIFIED_DATE_TIME,
};
use bacnet_types::enums::{NetworkPortCommand, PropertyIdentifier as P, ReinitializedState};
use bacnet_types::protocol_revision::ProtocolRevision;

const SUCCESS: (ErrorClass, ErrorCode) = (ErrorClass::OBJECT, ErrorCode::SUCCESS);

/// A BBMD server on loopback claiming `revision`, its port registered, that
/// accepts every ReinitializeDevice.
async fn bbmd_server(revision: ProtocolRevision) -> BACnetServer<BipTransport> {
    bbmd_server_with(revision, |_| ()).await
}

/// [`bbmd_server`] with what `add` puts into the database.
async fn bbmd_server_with(
    revision: ProtocolRevision,
    add: impl FnOnce(&mut ObjectDatabase),
) -> BACnetServer<BipTransport> {
    let mut db = ObjectDatabase::with_protocol_revision(revision);
    add(&mut db);
    let config = BipPortConfig {
        ip_address: [127, 0, 0, 1],
        udp_port: 0,
        ..Default::default()
    };
    db.add(Box::new(
        NetworkPortObject::new_bip(1, "bbmd", config).unwrap(),
    ))
    .unwrap();
    let mut transport =
        BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::new(127, 255, 255, 255));
    transport.enable_bbmd(Vec::new());
    let device = DeviceIdentity::new(3014, 0).unwrap();
    let config = ServerConfig {
        device: device.with_protocol_revision(revision),
        registered_network_port: Some(port_oid()),
        on_reinitialize: Some(Arc::new(|_: &_, _: &mut _| Ok(())) as ReinitializeHandler),
        ..Default::default()
    };
    BACnetServer::start(config, db, transport).await.unwrap()
}

async fn command(
    server: &BACnetServer<BipTransport>,
    command: NetworkPortCommand,
) -> Result<(), (ErrorClass, ErrorCode)> {
    wp(server, P::COMMAND, vec![0x91, command.to_raw() as u8]).await
}

async fn validate(server: &BACnetServer<BipTransport>) {
    command(server, NetworkPortCommand::VALIDATE_CHANGES)
        .await
        .unwrap();
    assert_eq!(rp(server, P::COMMAND).await.unwrap(), [0x91, 0]);
}

async fn verdict(server: &BACnetServer<BipTransport>) -> BACnetHealth {
    let octets = rp(server, P::COMMAND_VALIDATION_RESULT).await.unwrap();
    let (health, end) = decode_health(&octets, 0).unwrap();
    assert_eq!(end, octets.len());
    health
}

/// What the BBMD runs on: its BDT, and whether it is behind NAT.
fn in_use(server: &BACnetServer<BipTransport>) -> (Vec<BdtEntry>, bool) {
    let transport = server.test_network().transport();
    let state = transport.bbmd_state().unwrap().lock().unwrap();
    (state.bdt().to_vec(), state.nat_traversal())
}

fn bdt_octets(rows: &[BACnetHostNPort]) -> Vec<u8> {
    let rows: Vec<_> = (rows.iter().cloned())
        .map(|bbmd_address| BACnetBDTEntry {
            bbmd_address,
            broadcast_mask: Some([0xFF; 4]),
        })
        .collect();
    let mut octets = BytesMut::new();
    encode_bdt_entry_list(&mut octets, &rows).unwrap();
    octets.to_vec()
}

#[tokio::test]
async fn validate_changes_judges_the_pending_bdt_and_activates_nothing() {
    let mut server = bbmd_server(ProtocolRevision::R24).await;
    let list = property_list(&server).await;
    assert!(list.contains(&P::COMMAND) && list.contains(&P::COMMAND_VALIDATION_RESULT));
    let before = in_use(&server);
    // Before any command: no error found, at no time.
    let first = verdict(&server).await;
    assert_eq!(
        (first.timestamp, first.result),
        (UNSPECIFIED_DATE_TIME, SUCCESS)
    );
    assert_eq!((first.property, first.details), (None, None));

    // A BBMD behind NAT whose BDT leaves out its global address: each value
    // is taken alone, and the set is refused.
    let global = host([203, 0, 113, 1], 47809);
    let peer = host([198, 51, 100, 2], 47809);
    let mut global_octets = BytesMut::new();
    encode_host_n_port(&mut global_octets, &global).unwrap();
    let invalid = bdt_octets(std::slice::from_ref(&peer));
    for (property, octets) in [
        (P::BACNET_IP_NAT_TRAVERSAL, TRUE.to_vec()),
        (P::BACNET_IP_GLOBAL_ADDRESS, global_octets.to_vec()),
        (P::BBMD_BROADCAST_DISTRIBUTION_TABLE, invalid.clone()),
    ] {
        wp(&server, property, octets).await.unwrap();
    }
    validate(&server).await;
    let refused = verdict(&server).await;
    // The port's own error; the activation has its one answer for them all.
    assert_eq!(
        refused.result,
        (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE)
    );
    assert_ne!(refused.timestamp, UNSPECIFIED_DATE_TIME);
    assert_eq!(refused.property, None);
    let table = P::BBMD_BROADCAST_DISTRIBUTION_TABLE;
    assert_eq!(rp(&server, table).await.unwrap(), invalid);
    assert_eq!(rp(&server, P::CHANGES_PENDING).await.unwrap(), TRUE);
    assert_eq!(in_use(&server), before);
    let Apdu::Error(error) = reinitialize(&server, ReinitializedState::ACTIVATE_CHANGES).await
    else {
        panic!("an invalid set is not activated");
    };
    assert_eq!(error.error_code, ErrorCode::INVALID_CONFIGURATION_DATA);

    // With the global address in the BDT the set is good, and still waits.
    let valid = bdt_octets(&[global, peer]);
    wp(&server, table, valid.clone()).await.unwrap();
    validate(&server).await;
    assert_eq!(verdict(&server).await.result, SUCCESS);
    assert_eq!(rp(&server, table).await.unwrap(), valid);
    assert_eq!(rp(&server, P::CHANGES_PENDING).await.unwrap(), TRUE);
    assert_eq!(in_use(&server), before);

    assert!(matches!(
        reinitialize(&server, ReinitializedState::ACTIVATE_CHANGES).await,
        Apdu::SimpleAck(_)
    ));
    let (rows, nat) = in_use(&server);
    assert!(nat && rows.len() == 2, "{rows:?}");
    server.stop().await.unwrap();
}

/// NAT traversal turned on alone is taken, fits no global address, and
/// keeps every ReinitializeDevice that activates refused; discarding it
/// opens the way again and leaves the BBMD as it was.
#[tokio::test]
async fn discard_changes_is_the_way_out_of_a_set_no_activation_takes() {
    let states = [
        ReinitializedState::ACTIVATE_CHANGES,
        ReinitializedState::WARMSTART,
    ];
    let mut server = bbmd_server(ProtocolRevision::R24).await;
    let before = in_use(&server);
    let nat = P::BACNET_IP_NAT_TRAVERSAL;
    wp(&server, nat, TRUE.to_vec()).await.unwrap();
    for state in states {
        let Apdu::Error(error) = reinitialize(&server, state).await else {
            panic!("{state} takes an invalid set");
        };
        assert_eq!(error.error_code, ErrorCode::INVALID_CONFIGURATION_DATA);
    }
    validate(&server).await;
    let refused = verdict(&server).await;
    assert_eq!(refused.result.0, ErrorClass::PROPERTY);

    command(&server, NetworkPortCommand::DISCARD_CHANGES)
        .await
        .unwrap();
    assert_eq!(rp(&server, nat).await.unwrap(), FALSE);
    assert_eq!(rp(&server, P::CHANGES_PENDING).await.unwrap(), FALSE);
    assert_eq!(verdict(&server).await, refused, "the last verdict stays");
    for state in states {
        let reply = reinitialize(&server, state).await;
        assert!(matches!(reply, Apdu::SimpleAck(_)), "{state}: {reply:?}");
    }
    assert_eq!(in_use(&server), before);
    server.stop().await.unwrap();
}

/// A Command object's write is answered as its write to a row that waits
/// is: both are made.
#[tokio::test]
async fn another_object_writes_the_command_as_it_writes_a_row() {
    let write = |property, value| BACnetActionCommand {
        device_identifier: None,
        object_identifier: port_oid(),
        property_identifier: property,
        property_array_index: None,
        property_value: value,
        priority: None,
        post_delay: None,
        quit_on_failure: true,
        write_successful: false,
    };
    let validate = PropertyValue::Enumerated(NetworkPortCommand::VALIDATE_CHANGES.to_raw());
    let mut writer = CommandObject::new(1, "writer").unwrap();
    writer
        .set_action(vec![BACnetActionList {
            commands: vec![
                write(
                    P::BBMD_ACCEPT_FD_REGISTRATIONS,
                    PropertyValue::Boolean(true),
                ),
                write(P::COMMAND, validate),
            ],
        }])
        .unwrap();
    let oid = ObjectIdentifier::new(ObjectType::COMMAND, 1).unwrap();
    let mut server = bbmd_server_with(ProtocolRevision::R24, |db| {
        db.add(Box::new(writer)).unwrap();
    })
    .await;
    server
        .write_local(
            &oid,
            P::PRESENT_VALUE,
            None,
            PropertyValue::Unsigned(1),
            None,
            crate::LocalCommandSource::ServerDevice,
        )
        .await
        .unwrap();
    wait_until("the verdict of the Command object's write", async || {
        verdict(&server).await.timestamp != UNSPECIFIED_DATE_TIME
    })
    .await;
    assert_eq!(verdict(&server).await.result, SUCCESS);
    assert_eq!(rp(&server, P::CHANGES_PENDING).await.unwrap(), TRUE);
    server.stop().await.unwrap();
}

/// Refusals reach the peer as they are, and below 24 the port has no
/// Command to write.
#[tokio::test]
async fn other_commands_and_lower_claims_are_refused_on_the_wire() {
    let mut server = bbmd_server(ProtocolRevision::R24).await;
    for (value, code) in [
        (NetworkPortCommand::IDLE, ErrorCode::VALUE_OUT_OF_RANGE),
        (
            NetworkPortCommand::RESTART_PORT,
            ErrorCode::OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED,
        ),
    ] {
        assert_eq!(
            command(&server, value).await,
            Err((ErrorClass::PROPERTY, code))
        );
    }
    server.stop().await.unwrap();

    let mut server = bbmd_server(ProtocolRevision::R23).await;
    let unknown = (ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY);
    let written = command(&server, NetworkPortCommand::VALIDATE_CHANGES).await;
    assert_eq!(written, Err(unknown));
    for property in [P::COMMAND, P::COMMAND_VALIDATION_RESULT] {
        assert_eq!(rp(&server, property).await, Err(unknown), "{property}");
    }
    server.stop().await.unwrap();
}

/// A Command write is a mutation like any other: a policy that refuses it
/// leaves no verdict behind.
#[tokio::test]
async fn a_denying_policy_refuses_the_command() {
    let mut server = bbmd_server(ProtocolRevision::R24).await;
    let deny_command = crate::FnPolicy::new().mutation(|context| {
        !matches!(&context.target, crate::mutation::MutationTarget::WriteProperty(request)
            if request.property_identifier == P::COMMAND)
    });
    server.config_mut().policy = Some(Arc::new(deny_command));
    wp(&server, P::BBMD_ACCEPT_FD_REGISTRATIONS, TRUE.to_vec())
        .await
        .unwrap();
    let refused = command(&server, NetworkPortCommand::VALIDATE_CHANGES).await;
    assert_eq!(
        refused,
        Err((ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED))
    );
    assert_eq!(verdict(&server).await.timestamp, UNSPECIFIED_DATE_TIME);

    server.config_mut().policy = None;
    validate(&server).await;
    assert_ne!(verdict(&server).await.timestamp, UNSPECIFIED_DATE_TIME);
    server.stop().await.unwrap();
}
