//! Command and Command_Validation_Result on B/IP and B/IPv6 ports that take
//! changes (#3014; Addendum 135-2020cc, Clauses 12.56.14 and 12.56.Y28).

use super::*;
use crate::clock::{ClockFrame, ClockReader};
use crate::database::ObjectDatabase;
use crate::host::NetworkPorts;
use crate::property_metadata::PropertyWriteCapability;
use bacnet_encoding::constructed::{decode_health, encode_host_n_port};
use bacnet_types::bip_port::{
    BbmdChanges, BbmdTables, BipPortMode, ForeignDeviceChanges, ForeignRegistration, IpMulticast,
};
use bacnet_types::constructed::{
    BACnetBDTEntry, BACnetFDTEntry, BACnetHealth, BACnetHostAddress, BACnetHostNPort,
    UNSPECIFIED_DATE_TIME,
};
use bacnet_types::enums::{
    ErrorClass, ErrorCode, NetworkPortCommand as C, PropertyIdentifier as P,
};
use bacnet_types::error::RemoteError;
use bacnet_types::primitives::{Date, Time};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const SUCCESS: (ErrorClass, ErrorCode) = (ErrorClass::OBJECT, ErrorCode::SUCCESS);
const OUT_OF_RANGE: (ErrorClass, ErrorCode) = (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE);
const UNSUPPORTED: (ErrorClass, ErrorCode) = (
    ErrorClass::PROPERTY,
    ErrorCode::OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED,
);
/// What [`Link`] refuses a set of values with: nothing else here answers
/// it, so a verdict that carries it carries the link's own error.
const REFUSAL: (ErrorClass, ErrorCode) = (ErrorClass::PROPERTY, ErrorCode::DUPLICATE_ENTRY);

/// A transport's live view in any mode: it takes each value written, and
/// refuses the values waiting while `refuse` is set. It takes no change at
/// all while `fixed` is set, and a BBMD's group with its rows when `grouped`
/// is.
#[derive(Default)]
struct Link {
    fixed: bool,
    grouped: bool,
    refuse: AtomicBool,
    activated: AtomicUsize,
}

impl Link {
    fn judge(&self) -> Result<(), Error> {
        match self.refuse.load(Ordering::SeqCst) {
            true => Err(Error::protocol(REFUSAL.0, REFUSAL.1)),
            false => Ok(()),
        }
    }
    fn take(&self) -> Result<(), Error> {
        self.judge()?;
        self.activated.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn unset() -> BACnetHostNPort {
    BACnetHostNPort {
        host: BACnetHostAddress::None,
        port: 0,
    }
}

impl BbmdTables for Link {
    fn broadcast_distribution_table(&self) -> Vec<BACnetBDTEntry> {
        Vec::new()
    }
    fn accepts_foreign_device_registrations(&self) -> bool {
        false
    }
    fn foreign_device_table(&self) -> Vec<BACnetFDTEntry> {
        Vec::new()
    }
    fn check_value(&self, _: &BbmdChanges) -> Result<(), Error> {
        Ok(())
    }
    fn check(&self, _: &BbmdChanges) -> Result<(), Error> {
        self.judge()
    }
    fn activate(&self, _: &BbmdChanges) -> Result<(), Error> {
        self.take()
    }
    fn can_change(&self) -> bool {
        !self.fixed
    }
    fn changes_multicast_group(&self) -> bool {
        self.grouped
    }
    fn nat_traversal(&self) -> Option<bool> {
        Some(false)
    }
    fn global_address(&self) -> Option<BACnetHostNPort> {
        Some(unset())
    }
}

impl ForeignRegistration for Link {
    fn bbmd(&self) -> BACnetHostNPort {
        unset()
    }
    fn subscription_lifetime(&self) -> u16 {
        60
    }
    fn check(&self, _: &ForeignDeviceChanges) -> Result<(), Error> {
        self.judge()
    }
    fn activate(&self, _: &ForeignDeviceChanges) -> Result<(), Error> {
        self.take()
    }
    fn can_change(&self) -> bool {
        !self.fixed
    }
}

impl IpMulticast for Link {
    fn group(&self) -> [u8; 4] {
        [239, 255, 94, 1]
    }
    fn check(&self, _: [u8; 4]) -> Result<(), Error> {
        self.judge()
    }
    fn activate(&self, _: [u8; 4]) -> Result<(), Error> {
        self.take()
    }
    fn can_change(&self) -> bool {
        !self.fixed
    }
}

/// The ports that take changes, by the rows that do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// A NORMAL B/IP port whose multicast group can change.
    Group,
    Bbmd,
    /// A BBMD whose group waits with its rows.
    BbmdGroup,
    Foreign,
    /// A foreign device on B/IPv6.
    Foreign6,
}

const KINDS: [Kind; 5] = [
    Kind::Group,
    Kind::Bbmd,
    Kind::BbmdGroup,
    Kind::Foreign,
    Kind::Foreign6,
];

impl Kind {
    /// The rows of the port that wait for activation, each with a value
    /// other than the one in use.
    fn changes(self) -> Vec<(P, PropertyValue)> {
        let mut octets = bytes::BytesMut::new();
        let address = BACnetHostNPort {
            host: BACnetHostAddress::Ip([10, 0, 0, 2].into()),
            port: 47809,
        };
        encode_host_n_port(&mut octets, &address).unwrap();
        let address = PropertyValue::ApplicationData(octets.to_vec());
        let row = BACnetBDTEntry {
            bbmd_address: BACnetHostNPort {
                host: BACnetHostAddress::Ip([10, 0, 0, 3].into()),
                port: 47808,
            },
            broadcast_mask: Some([0xFF; 4]),
        };
        let group = (
            P::BACNET_IP_MULTICAST_ADDRESS,
            PropertyValue::OctetString(vec![239, 255, 94, 2]),
        );
        let bbmd = [
            (
                P::BBMD_BROADCAST_DISTRIBUTION_TABLE,
                super::bip_mode::bdt_value(&[row]).unwrap(),
            ),
            (
                P::BBMD_ACCEPT_FD_REGISTRATIONS,
                PropertyValue::Boolean(true),
            ),
            (P::BACNET_IP_NAT_TRAVERSAL, PropertyValue::Boolean(true)),
            (P::BACNET_IP_GLOBAL_ADDRESS, address.clone()),
        ];
        match self {
            Self::Group => vec![group],
            Self::Bbmd => bbmd.to_vec(),
            Self::BbmdGroup => bbmd.into_iter().chain([group]).collect(),
            Self::Foreign | Self::Foreign6 => vec![
                (P::FD_BBMD_ADDRESS, address),
                (P::FD_SUBSCRIPTION_LIFETIME, PropertyValue::Unsigned(120)),
            ],
        }
    }
}

/// A port in a database claiming `revision`, over `link`, whose owner
/// activates changes when `activation` says so.
struct Port {
    db: ObjectDatabase,
    link: Arc<Link>,
    lease: Option<Arc<()>>,
}

fn oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1).unwrap()
}

impl Port {
    fn new(kind: Kind, revision: u16, activation: bool) -> Self {
        Self::over(kind, revision, activation, false)
    }

    /// A port whose transport takes no change while `fixed`.
    fn over(kind: Kind, revision: u16, activation: bool, fixed: bool) -> Self {
        let claimed = ProtocolRevision::new(revision).unwrap();
        let mut db = ObjectDatabase::with_protocol_revision(claimed);
        let link = Arc::new(Link {
            fixed,
            grouped: kind == Kind::BbmdGroup,
            ..Default::default()
        });
        let mode = match kind {
            Kind::Group => BipPortMode::Normal,
            Kind::Bbmd | Kind::BbmdGroup => BipPortMode::Bbmd {
                tables: Some(link.clone()),
            },
            Kind::Foreign | Kind::Foreign6 => BipPortMode::Foreign {
                registration: link.clone(),
            },
        };
        let lease = if kind == Kind::Foreign6 {
            let ip = std::net::Ipv6Addr::LOCALHOST.octets();
            let config = Bip6PortConfig {
                ip_address: ip,
                ..Default::default()
            };
            let port = NetworkPortObject::new_bip6(1, "NP", config).unwrap();
            db.add(Box::new(port)).unwrap();
            let (config, lease) = db.reserve_bip6_port(oid(), ip, 47808).unwrap();
            let group = config.multicast_address;
            db.publish_bip6_port(oid(), ip, 47808, [0, 0, 1], group, 1476, mode)
                .unwrap();
            lease
        } else {
            add_bip_port(&mut db, oid(), mode)
        };
        if matches!(kind, Kind::Group | Kind::BbmdGroup) {
            db.set_network_port_multicast(oid(), Some(link.clone()))
                .unwrap();
        }
        db.set_network_port_activation(oid(), activation).unwrap();
        Self {
            db,
            link,
            lease: Some(lease),
        }
    }

    fn read(&self, property: P) -> Result<PropertyValue, Error> {
        self.db.get(&oid()).unwrap().read_property(property, None)
    }

    fn write(&mut self, property: P, value: PropertyValue) -> Result<(), Error> {
        let object = self.db.get_mut(&oid()).unwrap();
        object.write_property(property, None, value, None)
    }

    /// Write every one of `rows`, checking that each reads back and waits.
    fn write_all(&mut self, rows: &[(P, PropertyValue)]) {
        for (row, value) in rows {
            assert_ne!(&self.read(*row).unwrap(), value, "{row}");
            self.write(*row, value.clone()).unwrap();
        }
        assert_eq!(self.read_all(rows), rows);
        assert!(self.pending());
    }

    /// What each of `rows` reads now.
    fn read_all(&self, rows: &[(P, PropertyValue)]) -> Vec<(P, PropertyValue)> {
        rows.iter()
            .map(|(row, _)| (*row, self.read(*row).unwrap()))
            .collect()
    }

    /// Write `command`: the error class and code of a refusal.
    fn command(&mut self, command: C) -> Option<(ErrorClass, ErrorCode)> {
        let value = PropertyValue::Enumerated(command.to_raw());
        self.write(P::COMMAND, value).err().map(code)
    }

    fn verdict(&self) -> BACnetHealth {
        let Ok(PropertyValue::ApplicationData(octets)) = self.read(P::COMMAND_VALIDATION_RESULT)
        else {
            panic!("an encoded BACnetHealth");
        };
        let (health, end) = decode_health(&octets, 0).unwrap();
        assert_eq!(end, octets.len());
        health
    }

    fn pending(&self) -> bool {
        self.read(P::CHANGES_PENDING).unwrap() == PropertyValue::Boolean(true)
    }

    fn activated(&self) -> usize {
        self.link.activated.load(Ordering::SeqCst)
    }

    fn refuse(&self, refuse: bool) {
        self.link.refuse.store(refuse, Ordering::SeqCst);
    }
}

/// Add a B/IP port at `oid` and publish it in `mode`; it stays registered
/// while the lease is held.
fn add_bip_port(db: &mut ObjectDatabase, oid: ObjectIdentifier, mode: BipPortMode) -> Arc<()> {
    let ip = [127, 0, 0, 1];
    let config = BipPortConfig {
        ip_address: ip,
        ..Default::default()
    };
    let instance = oid.instance_number();
    let port = NetworkPortObject::new_bip(instance, format!("NP-{instance}"), config).unwrap();
    db.add(Box::new(port)).unwrap();
    let (_, lease) = db.reserve_bip_port(oid, ip, 47808).unwrap();
    db.publish_bip_port(oid, ip, 47808, 1476, mode).unwrap();
    lease
}

fn code(error: Error) -> (ErrorClass, ErrorCode) {
    match error {
        Error::Remote(RemoteError::Error { class, code }) => (class, code),
        other => panic!("a protocol error: {other:?}"),
    }
}

/// The verdict of a device with no clock.
fn undated(result: (ErrorClass, ErrorCode)) -> BACnetHealth {
    BACnetHealth {
        timestamp: UNSPECIFIED_DATE_TIME,
        result,
        property: None,
        details: None,
    }
}

const ROWS: [P; 2] = [P::COMMAND, P::COMMAND_VALIDATION_RESULT];

/// The rows come with claim 24, an owner that activates changes and a
/// transport that takes them, on every kind of port with a row that waits,
/// and read as unknown without any of the three.
#[test]
fn the_rows_are_served_from_24_where_changes_can_wait() {
    for kind in KINDS {
        for (revision, activation, fixed) in [
            (24, true, false),
            (24, false, false),
            (24, true, true),
            (23, true, false),
            (22, true, false),
        ] {
            let mut port = Port::over(kind, revision, activation, fixed);
            let what = format!("{kind:?} at {revision}, activation {activation}, fixed {fixed}");
            let served = revision == 24 && activation && !fixed;
            let rows = port
                .db
                .get(&oid())
                .unwrap()
                .property_metadata()
                .into_owned();
            let capability = |property: P| {
                (rows.iter().find(|row| row.property_identifier == property))
                    .map(|row| row.write_capability)
            };
            if served {
                assert_eq!(
                    capability(P::COMMAND),
                    Some(PropertyWriteCapability::Always)
                );
                assert_eq!(
                    capability(P::COMMAND_VALIDATION_RESULT),
                    Some(PropertyWriteCapability::ReadOnly)
                );
                assert_eq!(port.read(P::COMMAND).unwrap(), PropertyValue::Enumerated(0));
                assert_eq!(port.verdict(), undated(SUCCESS), "{what}");
                let commands: &[C] = &[C::DISCARD_CHANGES, C::VALIDATE_CHANGES];
                assert_eq!(port.db.network_port_commands(), [(oid(), commands)]);
                continue;
            }
            let unknown = (ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY);
            for row in ROWS {
                assert_eq!(capability(row), None, "{what}");
                assert_eq!(code(port.read(row).unwrap_err()), unknown, "{what}");
            }
            assert_eq!(port.command(C::VALIDATE_CHANGES), Some(unknown), "{what}");
            assert_eq!(port.db.network_port_commands(), [], "{what}");
        }
    }
}

/// VALIDATE_CHANGES gives the check's own verdict on what waits, and
/// leaves it waiting, whichever way it went; an activation then takes a
/// valid set as if nobody had asked.
#[test]
fn validation_keeps_the_verdict_and_changes_nothing() {
    for kind in KINDS {
        let mut port = Port::new(kind, 24, true);
        // Nothing waits: nothing is wrong.
        assert_eq!(port.command(C::VALIDATE_CHANGES), None);
        assert_eq!(port.verdict(), undated(SUCCESS));
        assert!(!port.pending());

        let rows = kind.changes();
        port.write_all(&rows);
        for (refuse, expected) in [(true, REFUSAL), (false, SUCCESS)] {
            port.refuse(refuse);
            assert_eq!(port.command(C::VALIDATE_CHANGES), None, "{kind:?}");
            assert_eq!(port.verdict(), undated(expected), "{kind:?}");
            assert_eq!(port.read(P::COMMAND).unwrap(), PropertyValue::Enumerated(0));
            assert!(port.pending(), "{kind:?}");
            assert_eq!(port.read_all(&rows), rows, "{kind:?}");
            assert_eq!(port.activated(), 0, "{kind:?}");
        }

        assert_eq!(port.db.activate_network_port_changes().unwrap(), 1);
        assert_eq!(port.activated(), 1);
        assert!(!port.pending());
    }
}

/// DISCARD_CHANGES drops every value that waits: the rows read what is in
/// use again and nothing is left to activate, also when the set would have
/// been refused. A Description, which took effect when written, and the
/// last verdict stay.
#[test]
fn discarding_drops_what_waits_and_nothing_else() {
    for kind in KINDS {
        let mut port = Port::new(kind, 24, true);
        let rows = kind.changes();
        let in_use = port.read_all(&rows);
        // Nothing waits: nothing to do.
        assert_eq!(port.command(C::DISCARD_CHANGES), None, "{kind:?}");
        assert_eq!(port.read_all(&rows), in_use, "{kind:?}");
        assert!(!port.pending());

        let label = PropertyValue::CharacterString("uplink".into());
        port.write(P::DESCRIPTION, label.clone()).unwrap();
        port.write_all(&rows);
        port.refuse(true);
        assert_eq!(port.command(C::VALIDATE_CHANGES), None);
        port.db.check_network_port_changes().unwrap_err();

        assert_eq!(port.command(C::DISCARD_CHANGES), None, "{kind:?}");
        assert!(!port.pending(), "{kind:?}");
        assert_eq!(port.read_all(&rows), in_use, "{kind:?}");
        assert_eq!(port.read(P::COMMAND).unwrap(), PropertyValue::Enumerated(0));
        assert_eq!(port.read(P::DESCRIPTION).unwrap(), label);
        assert_eq!(port.verdict(), undated(REFUSAL), "{kind:?}");
        port.db.check_network_port_changes().unwrap();
        assert_eq!(port.db.activate_network_port_changes().unwrap(), 0);
        assert_eq!(port.activated(), 0, "{kind:?}");
    }
}

/// One port's DISCARD_CHANGES leaves another's values waiting. A database
/// has one registered owner at a time: the first port's has gone when the
/// second registers, and its values still wait.
#[test]
fn discarding_leaves_another_port_alone() {
    let mut port = Port::new(Kind::Foreign, 24, true);
    let other = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap();
    let registration = port.link.clone();
    let mode = BipPortMode::Foreign { registration };
    port.write_all(&Kind::Foreign.changes());
    port.lease = None;
    let _lease = add_bip_port(&mut port.db, other, mode);
    port.db.set_network_port_activation(other, true).unwrap();
    let lifetime = P::FD_SUBSCRIPTION_LIFETIME;
    let object = port.db.get_mut(&other).unwrap();
    object
        .write_property(lifetime, None, PropertyValue::Unsigned(90), None)
        .unwrap();

    assert_eq!(port.command(C::DISCARD_CHANGES), None);
    assert!(!port.pending());
    let object = port.db.get(&other).unwrap();
    for (property, value) in [
        (P::CHANGES_PENDING, PropertyValue::Boolean(true)),
        (lifetime, PropertyValue::Unsigned(90)),
    ] {
        assert_eq!(object.read_property(property, None).unwrap(), value);
    }
}

/// Every other value is refused, with changes waiting or not, and leaves
/// the verdict and what waits as they were.
#[test]
fn every_other_command_is_refused() {
    for kind in KINDS {
        let foreign = matches!(kind, Kind::Foreign | Kind::Foreign6);
        let renewal = if foreign { UNSUPPORTED } else { OUT_OF_RANGE };
        let mut port = Port::new(kind, 24, true);
        for waiting in [false, true] {
            if waiting {
                port.write_all(&kind.changes());
            }
            for (command, expected) in [
                (C::IDLE, OUT_OF_RANGE),
                (C::RENEW_FD_REGISTRATION, renewal),
                (C::RESTART_SUBORDINATE_DISCOVERY, OUT_OF_RANGE),
                (C::RENEW_DHCP, UNSUPPORTED),
                (C::RESTART_AUTONEGOTIATION, UNSUPPORTED),
                (C::DISCONNECT, OUT_OF_RANGE),
                (C::RESTART_PORT, UNSUPPORTED),
                (C::GENERATE_CSR_FILE, UNSUPPORTED),
                (C::RESTART_DEVICE_DISCOVERY, OUT_OF_RANGE),
                (C::from_raw(11), OUT_OF_RANGE),
                (C::from_raw(700), OUT_OF_RANGE),
            ] {
                let answer = port.command(command);
                assert_eq!(answer, Some(expected), "{kind:?} {command:?} {waiting}");
            }
            assert_eq!(port.pending(), waiting);
            assert_eq!(port.verdict(), undated(SUCCESS));
            assert_eq!(port.activated(), 0);
        }
    }
}

/// Clause 12.56.7: out of service, a port refuses every command but three
/// as out of range, VALIDATE_CHANGES included; the three keep the answer
/// they have in service, so DISCARD_CHANGES works. A registered port refuses
/// Out_Of_Service, so it is written once the owner has gone. The datatype
/// is judged first.
#[test]
fn a_port_out_of_service_discards_and_validates_nothing() {
    for kind in KINDS {
        let mut port = Port::new(kind, 24, true);
        port.write_all(&kind.changes());
        port.refuse(true);
        port.lease = None;
        port.write(P::OUT_OF_SERVICE, PropertyValue::Boolean(true))
            .unwrap();
        for (command, expected) in [
            (C::VALIDATE_CHANGES, OUT_OF_RANGE),
            (C::GENERATE_CSR_FILE, OUT_OF_RANGE),
            (C::RENEW_DHCP, OUT_OF_RANGE),
            (C::RENEW_FD_REGISTRATION, OUT_OF_RANGE),
            (C::IDLE, OUT_OF_RANGE),
            (C::DISCONNECT, OUT_OF_RANGE),
            (C::RESTART_PORT, UNSUPPORTED),
        ] {
            assert_eq!(
                port.command(command),
                Some(expected),
                "{kind:?} {command:?}"
            );
        }
        assert_eq!(port.verdict(), undated(SUCCESS));
        assert!(port.pending());
        assert_eq!(port.command(C::DISCARD_CHANGES), None, "{kind:?}");
        assert!(!port.pending());
        let wrong = port.write(P::COMMAND, PropertyValue::Unsigned(9));
        assert_eq!(
            code(wrong.unwrap_err()),
            (ErrorClass::PROPERTY, ErrorCode::INVALID_DATA_TYPE)
        );
        port.write(P::OUT_OF_SERVICE, PropertyValue::Boolean(false))
            .unwrap();
        assert_eq!(port.command(C::VALIDATE_CHANGES), None);
    }
}

/// A write no command can come of: another datatype, an array index, and
/// the verdict itself, which only the port writes.
#[test]
fn malformed_command_writes_are_refused() {
    let mut port = Port::new(Kind::Bbmd, 24, true);
    let command = PropertyValue::Enumerated(C::VALIDATE_CHANGES.to_raw());
    for value in [PropertyValue::Unsigned(9), PropertyValue::Null] {
        let refused = port.write(P::COMMAND, value).unwrap_err();
        assert_eq!(
            code(refused),
            (ErrorClass::PROPERTY, ErrorCode::INVALID_DATA_TYPE)
        );
    }
    let object = port.db.get_mut(&oid()).unwrap();
    let indexed = object.write_property(P::COMMAND, Some(1), command.clone(), None);
    assert_eq!(
        code(indexed.unwrap_err()),
        (ErrorClass::PROPERTY, ErrorCode::PROPERTY_IS_NOT_AN_ARRAY)
    );
    let verdict = port.write(P::COMMAND_VALIDATION_RESULT, command);
    assert_eq!(
        code(verdict.unwrap_err()),
        (ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED)
    );
}

const DATE: Date = Date {
    year: 126,
    month: 12,
    day: 31,
    day_of_week: 4,
};
const TIME: Time = Time {
    hour: 9,
    minute: 30,
    second: 0,
    hundredths: 0,
};

struct TestClock;
impl ClockReader for TestClock {
    fn read_clock(&self) -> Option<ClockFrame> {
        Some(ClockFrame {
            local_date: DATE,
            local_time: TIME,
            utc_offset: 0,
            daylight_savings_status: false,
        })
    }
}

/// The verdict carries the Device's local time, once there has been one,
/// and a new owner of the port starts without it.
#[test]
fn a_verdict_is_dated_by_the_device_clock_and_ends_with_its_owner() {
    let mut port = Port::new(Kind::Foreign, 24, true);
    port.db.set_clock_reader(Some(Arc::new(TestClock)));
    assert_eq!(port.verdict(), undated(SUCCESS));
    port.write_all(&Kind::Foreign.changes());
    port.refuse(true);
    assert_eq!(port.command(C::VALIDATE_CHANGES), None);
    let dated = BACnetHealth {
        timestamp: (DATE, TIME),
        ..undated(REFUSAL)
    };
    assert_eq!(port.verdict(), dated);

    port.lease = None;
    let ip = [127, 0, 0, 1];
    let (_, _lease) = port.db.reserve_bip_port(oid(), ip, 47808).unwrap();
    let registration = port.link.clone();
    let mode = BipPortMode::Foreign { registration };
    port.db
        .publish_bip_port(oid(), ip, 47808, 1476, mode)
        .unwrap();
    port.db.set_network_port_activation(oid(), true).unwrap();
    assert_eq!(port.verdict(), undated(SUCCESS));
}
