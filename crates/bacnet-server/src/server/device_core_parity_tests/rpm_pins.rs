//! The exact ReadPropertyMultiple answers for a spread of requests (#2918):
//! ALL, REQUIRED and OPTIONAL, several objects, arrays read whole and by
//! index, every kind of error row, a Group's Present_Value, the byte limit
//! met exactly and passed by one octet, a reply too long for the requester
//! and a request that doesn't decode.
//!
//! Each answer is pinned octet for octet, from the server and the core's
//! `Responder` alike, and, for the requests the Device's served view doesn't
//! change, from the two handlers, unbounded and within a budget. They pin
//! what goes on the wire, not how the ACK is built: a change to the encoder
//! must leave them alone.
use super::*;
use crate::handlers::{
    handle_read_property_multiple, handle_rpm_budgeted, handle_rpm_budgeted_observed,
};
use bacnet_device_core::read::ReadFailure;
use bacnet_objects::trend::TrendLogObject;

/// The parity fixture with a Trend Log, whose Log_Buffer a read refuses.
fn pin_database(identity: &bacnet_objects::DeviceIdentity) -> ObjectDatabase {
    database_with(
        identity,
        vec![Box::new(TrendLogObject::new(1, "TL-1", 4).unwrap())],
    )
}

fn ai(instance: u32) -> ObjectIdentifier {
    oid(ObjectType::ANALOG_INPUT, instance)
}

fn hex(octets: &[u8]) -> String {
    octets.iter().map(|octet| format!("{octet:02x}")).collect()
}

/// What a request reads: per object, each property and its array index.
type Specs = Vec<(ObjectIdentifier, Vec<(P, Option<u32>)>)>;

/// One pinned request: its name, the references it reads, and whether the
/// handlers, which serve the Device without the executor's view, answer it
/// as the server does.
struct Case {
    name: &'static str,
    specs: Specs,
    handlers: bool,
}

impl Case {
    fn body(&self) -> BytesMut {
        let specs: Vec<Spec<'_>> = self
            .specs
            .iter()
            .map(|(object, references)| (*object, &references[..]))
            .collect();
        rpm_body(&specs)
    }
}

fn cases() -> Vec<Case> {
    let device = oid(ObjectType::DEVICE, DEVICE);
    let msv = oid(ObjectType::MULTI_STATE_VALUE, 1);
    let bv = oid(ObjectType::BINARY_VALUE, 1);
    let group = oid(ObjectType::GROUP, 1);
    let trend = oid(ObjectType::TREND_LOG, 1);
    let unknown = P::from_raw(9999);
    let case = |name, specs, handlers| Case {
        name,
        specs,
        handlers,
    };
    vec![
        case("AI ALL", vec![(ai(1), vec![(P::ALL, None)])], true),
        case(
            "AI REQUIRED",
            vec![(ai(1), vec![(P::REQUIRED, None)])],
            true,
        ),
        case(
            "AI OPTIONAL",
            vec![(ai(1), vec![(P::OPTIONAL, None)])],
            true,
        ),
        case("Device ALL", vec![(device, vec![(P::ALL, None)])], false),
        case(
            "several objects",
            vec![
                (
                    ai(1),
                    vec![
                        (P::PRESENT_VALUE, None),
                        (P::OBJECT_NAME, None),
                        (P::UNITS, None),
                    ],
                ),
                (bv, vec![(P::PRESENT_VALUE, None), (P::STATUS_FLAGS, None)]),
                (
                    msv,
                    vec![(P::PRESENT_VALUE, None), (P::NUMBER_OF_STATES, None)],
                ),
            ],
            true,
        ),
        case(
            "arrays",
            vec![(
                msv,
                vec![
                    (P::STATE_TEXT, None),
                    (P::STATE_TEXT, Some(0)),
                    (P::STATE_TEXT, Some(2)),
                    (P::PRIORITY_ARRAY, Some(16)),
                ],
            )],
            true,
        ),
        case(
            "Device arrays",
            vec![(
                device,
                vec![
                    (P::OBJECT_LIST, None),
                    (P::OBJECT_LIST, Some(0)),
                    (P::OBJECT_LIST, Some(2)),
                    (P::OBJECT_LIST, Some(99)),
                ],
            )],
            false,
        ),
        case(
            "errors",
            vec![
                (ai(99), vec![(P::PRESENT_VALUE, None)]),
                (ai(1), vec![(unknown, None), (P::PRESENT_VALUE, Some(1))]),
                (msv, vec![(P::STATE_TEXT, Some(9))]),
                (trend, vec![(P::LOG_BUFFER, None)]),
            ],
            true,
        ),
        case("mixed", mixed(), true),
        case(
            "group",
            vec![(group, vec![(P::PRESENT_VALUE, None), (P::ALL, None)])],
            true,
        ),
        case(
            "wildcards",
            vec![
                (
                    oid(ObjectType::DEVICE, 4_194_303),
                    vec![(P::OBJECT_IDENTIFIER, None), (P::OBJECT_NAME, None)],
                ),
                (
                    oid(ObjectType::NETWORK_PORT, 4_194_303),
                    vec![(P::OBJECT_NAME, None)],
                ),
            ],
            false,
        ),
    ]
}

/// Success and error rows mixed, in several objects.
fn mixed() -> Specs {
    vec![
        (
            ai(1),
            vec![
                (P::PRESENT_VALUE, None),
                (P::from_raw(9999), None),
                (P::UNITS, None),
                (P::PRESENT_VALUE, Some(1)),
            ],
        ),
        (
            ai(99),
            vec![(P::PRESENT_VALUE, None), (P::OBJECT_NAME, None)],
        ),
        (
            oid(ObjectType::TREND_LOG, 1),
            vec![(P::OBJECT_NAME, None), (P::LOG_BUFFER, None)],
        ),
        (oid(ObjectType::GROUP, 1), vec![(P::PRESENT_VALUE, None)]),
        (
            oid(ObjectType::MULTI_STATE_VALUE, 1),
            vec![(P::STATE_TEXT, Some(2)), (P::STATE_TEXT, Some(9))],
        ),
    ]
}

/// The pinned reply APDU of each case, by name, as lowercase hex, taken
/// from dev before #2918. The ComplexACK's first three octets are its
/// header; the rest is the ReadPropertyMultiple-ACK.
const PINS: &[(&str, &str)] = &[
    (
        "AI ALL",
        concat!(
            "30010e0c000000011e294b4ec4000000014f294d4e75050041492d314f291c4e71004f29",
            "4f4e91004f29554e4441ac00004f296f4e8204004f29244e91004f2a01614e114f29514e",
            "104f29754e913e4f29164e44000000004f292d4e4442c800004f293b4e44000000004f29",
            "194e443f8000004f29344e8206004f29234e8205004f29484e91004f29114e21004f2971",
            "4e21004f2a01644e21004f29674e91004f2a01654e104f29004e8205e04f29824e190019",
            "0019004f2a015f4e7100710071004f2a01604e7100710071004f2a01634e0c017fffff19",
            "554f2a01624e104f1f",
        ),
    ),
    (
        "AI REQUIRED",
        concat!(
            "30020e0c000000011e294b4ec4000000014f294d4e75050041492d314f294f4e91004f29",
            "554e4441ac00004f296f4e8204004f29244e91004f2a01614e114f29514e104f29754e91",
            "3e4f29164e44000000004f292d4e4442c800004f293b4e44000000004f29194e443f8000",
            "004f29344e8206004f29234e8205004f29484e91004f29114e21004f29714e21004f2900",
            "4e8205e04f29824e1900190019004f1f",
        ),
    ),
    (
        "AI OPTIONAL",
        concat!(
            "30030e0c000000011e291c4e71004f2a01644e21004f29674e91004f2a01654e104f2a01",
            "5f4e7100710071004f2a01604e7100710071004f2a01634e0c017fffff19554f2a01624e",
            "104f1f",
        ),
    ),
    (
        "Device ALL",
        concat!(
            "30040e0c020010e11e290b4e2217704f290c4e",
            "{version}",
            "4f29184e104f291c4e71004f291e4e4f292c4e",
            "{version}",
            "4f29384ea47e0a1e054f29394eb40c0000004f293e4e2205c44f29464e750d0072757374",
            "792d6261636e65744f29494e21034f294b4ec4020010e14f294c4ec4020010e1c4000000",
            "01c401400001c404c00001c402c00001c4050000014f294d4e750e007061726974792d64",
            "65766963654f294f4e91084f29604e850901fffffffffdfffffe4f29614e850807bffbd8",
            "05ffce004f29624e21014f296b4e91034f29704e91004f29774e31004f29784e2201054f",
            "29794e750d005275737479204241436e65744f298b4e21164f29984e4f299b4e21064f29",
            "c44e91004f2a01e14e4f2a01fb4e6510000000000000000000000000000000004f1f",
        ),
    ),
    (
        "several objects",
        concat!(
            "30050e0c000000011e29554e4441ac00004f294d4e75050041492d314f29754e913e4f1f",
            "0c014000011e29554e91004f296f4e8204004f1f0c04c000011e29554e21014f294a4e21",
            "034f1f",
        ),
    ),
    (
        "arrays",
        concat!(
            "30060e0c04c000011e296e4e750800537461746520317508005374617465203275080053",
            "7461746520334f296e39004e21034f296e39024e750800537461746520324f295739104e",
            "004f1f",
        ),
    ),
    (
        "Device arrays",
        concat!(
            "30070e0c020010e11e294c4ec4020010e1c400000001c401400001c404c00001c402c000",
            "01c4050000014f294c39004e21064f294c39024ec4000000014f294c39635e9102912a5f",
            "1f",
        ),
    ),
    (
        "errors",
        concat!(
            "30080e0c000000631e29555e9101911f5f1f0c000000011e2a270f5e910291205f29555e",
            "910291325f1f0c04c000011e296e39095e9102912a5f1f0c050000011e29835e9102911b",
            "5f1f",
        ),
    ),
    (
        "mixed",
        concat!(
            "30090e0c000000011e29554e4441ac00004f2a270f5e910291205f29754e913e4f29555e",
            "910291325f1f0c000000631e29555e9101911f5f294d5e9101911f5f1f0c050000011e29",
            "4d4e750500544c2d314f29835e9102911b5f1f0c02c000011e29554e0c000000011e2955",
            "4e4441ac00004f1f0c014000011e29554e91004f1f4f1f0c04c000011e296e39024e7508",
            "00537461746520324f296e39095e9102912a5f1f",
        ),
    ),
    (
        "group",
        concat!(
            "300a0e0c02c000011e29554e0c000000011e29554e4441ac00004f1f0c014000011e2955",
            "4e91004f1f4f294b4ec402c000014f294d4e75080047726f75702d314f291c4e71004f29",
            "4f4e910b4f29354e0c000000011e09551f0c014000011e09551f4f29554e0c000000011e",
            "29554e4441ac00004f1f0c014000011e29554e91004f1f4f1f",
        ),
    ),
    (
        "wildcards",
        concat!(
            "300b0e0c020010e11e294b4ec4020010e14f294d4e750e007061726974792d6465766963",
            "654f1f0c0e3fffff1e294d5e9101911f5f1f",
        ),
    ),
    ("mixed, one octet over", "710901"),
    ("mixed, over max_reply", "710904"),
    ("malformed", "600a05"),
];

/// The pinned APDU for `name`, if there is one. `{version}` stands for the
/// crate version's encoding, which the Device reports twice.
fn pinned(name: &str) -> Option<String> {
    let mut version = BytesMut::new();
    encode_property_value(
        &mut version,
        &PropertyValue::CharacterString(env!("CARGO_PKG_VERSION").into()),
    )
    .unwrap();
    PINS.iter()
        .find(|(pinned, _)| *pinned == name)
        .map(|(_, pin)| pin.replace("{version}", &hex(&version)))
}

/// Collects every answer that differs from its pin, so one run reports
/// them all.
#[derive(Default)]
struct Mismatches(Vec<String>);

impl Mismatches {
    fn check(&mut self, name: &str, answer: &[u8]) {
        let answer = hex(answer);
        if pinned(name).as_ref() != Some(&answer) {
            self.0.push(format!("(\"{name}\", \"{answer}\"),"));
        }
    }

    fn assert_none(self) {
        assert!(
            self.0.is_empty(),
            "answers that differ from their pins:\n{}",
            self.0.join("\n")
        );
    }
}

/// The ComplexACK's ReadPropertyMultiple-ACK, after its three-octet header.
fn service_ack(apdu: &[u8]) -> &[u8] {
    assert_eq!(apdu[0] >> 4, 3, "a ComplexACK: {apdu:02x?}");
    &apdu[3..]
}

/// Every case through the server and the core, and through both handlers
/// where they answer as the server does.
#[tokio::test(start_paused = true)]
async fn rpm_answers_are_pinned() {
    let mut parity = Parity::start_from(
        ReadPropertyMultipleBudget::default(),
        Segmentation::NO_SEGMENTATION,
        pin_database,
    )
    .await;
    let mut mismatches = Mismatches::default();
    for (n, case) in cases().iter().enumerate() {
        let body = case.body();
        let invoke_id = u8::try_from(n + 1).unwrap();
        let apdu = confirmed(
            invoke_id,
            ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE,
            &body,
            1476,
        );
        let (server, core) = parity.exchange(apdu, 1476).await;
        assert_eq!(server, core, "{}: server, then core", case.name);
        let server = server.unwrap();
        mismatches.check(case.name, &server);
        if !case.handlers {
            continue;
        }
        let mut unbounded = BytesMut::new();
        handle_read_property_multiple(&parity.db, &body, &mut unbounded).unwrap();
        assert_eq!(
            hex(&unbounded),
            hex(service_ack(&server)),
            "{}: the unbounded handler",
            case.name
        );
        let mut budgeted = BytesMut::new();
        handle_rpm_budgeted(
            &parity.db,
            &body,
            &mut budgeted,
            ReadPropertyMultipleBudget::default(),
        )
        .unwrap();
        assert_eq!(budgeted, unbounded, "{}: the budgeted handler", case.name);
    }
    mismatches.assert_none();
    parity.server.stop().await.unwrap();
}

/// The length of the mixed request's ReadPropertyMultiple-ACK.
fn mixed_ack_len(body: &[u8]) -> usize {
    let mut ack = BytesMut::new();
    handle_read_property_multiple(&pin_database(&identity()), body, &mut ack).unwrap();
    ack.len()
}

fn mixed_body() -> BytesMut {
    Case {
        name: "mixed",
        specs: mixed(),
        handlers: true,
    }
    .body()
}

/// The mixed request within a byte limit of exactly its ACK is answered as
/// without one; one octet less draws BUFFER_OVERFLOW, from the server and the
/// core alike. A reply longer than the requester takes is aborted, and a
/// request that doesn't decode is rejected.
#[tokio::test(start_paused = true)]
async fn rpm_limits_are_pinned() {
    let body = mixed_body();
    let ack = mixed_ack_len(&body);
    // The invoke ID the mixed case has in `rpm_answers_are_pinned`.
    let invoke_id = 9;
    let mut mismatches = Mismatches::default();
    for (name, limit) in [("mixed", ack), ("mixed, one octet over", ack - 1)] {
        let budget = ReadPropertyMultipleBudget {
            max_service_ack_bytes: limit,
            ..ReadPropertyMultipleBudget::default()
        };
        let mut parity =
            Parity::start_from(budget, Segmentation::NO_SEGMENTATION, pin_database).await;
        let apdu = confirmed(
            invoke_id,
            ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE,
            &body,
            1476,
        );
        let (server, core) = parity.exchange(apdu, 1476).await;
        assert_eq!(server, core, "{name}: server, then core");
        mismatches.check(name, &server.unwrap());
        parity.server.stop().await.unwrap();
    }
    let mut parity = Parity::start_from(
        ReadPropertyMultipleBudget::default(),
        Segmentation::NO_SEGMENTATION,
        pin_database,
    )
    .await;
    let name = "mixed, over max_reply";
    let apdu = confirmed(
        invoke_id,
        ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE,
        &body,
        50,
    );
    let (server, core) = parity.exchange(apdu, 50).await;
    assert_eq!(server, core, "{name}: server, then core");
    mismatches.check(name, &server.unwrap());
    // An object identifier, then no list of references.
    let name = "malformed";
    let apdu = confirmed(
        10,
        ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE,
        &[0x0C, 0x00, 0x00, 0x00, 0x01],
        1476,
    );
    let (server, core) = parity.exchange(apdu, 1476).await;
    assert_eq!(server, core, "{name}: server, then core");
    mismatches.check(name, &server.unwrap());
    mismatches.assert_none();
    parity.server.stop().await.unwrap();
}

/// The budgeted handler on the mixed request at every byte limit: below its
/// ACK's length it fails with the byte limit and leaves the caller's buffer
/// as it was, having reported a prefix of the rows the unbounded read
/// reports; at the length it answers as the unbounded handler does.
#[test]
fn rpm_byte_limit_sweep_is_pinned() {
    let db = pin_database(&identity());
    let body = mixed_body();
    let read = |limit: usize| {
        let mut buf = BytesMut::from(&b"prefix"[..]);
        let mut rows = Vec::new();
        let result = handle_rpm_budgeted_observed(
            &db,
            &body,
            &mut buf,
            ReadPropertyMultipleBudget {
                max_service_ack_bytes: limit,
                ..ReadPropertyMultipleBudget::default()
            },
            |oid, property, index, error| rows.push((oid, property, index, error)),
        );
        (result, buf, rows)
    };
    let (result, full, every_row) = read(usize::MAX);
    result.unwrap();
    let ack = &full[b"prefix".len()..];
    assert_eq!(every_row.len(), 11);
    // How many rows each limit reports before the one that passes it.
    let mut reported = Vec::new();
    for limit in 0..ack.len() {
        let (result, buf, rows) = read(limit);
        assert!(
            matches!(result, Err(ReadFailure::Bytes)),
            "{limit}: {result:?}"
        );
        assert_eq!(&buf[..], b"prefix", "{limit}: the caller's buffer");
        assert_eq!(rows, every_row[..rows.len()], "{limit}");
        reported.push(rows.len());
    }
    let (result, buf, rows) = read(ack.len());
    result.unwrap();
    assert_eq!(buf, full);
    assert_eq!(rows, every_row);
    // The least limit at which each row is reported: the row, and the
    // closing tag of its object, fit within it.
    let first_fits: Vec<usize> = (1..=every_row.len())
        .map(|rows| {
            reported
                .iter()
                .position(|&n| n >= rows)
                .unwrap_or(ack.len())
        })
        .collect();
    assert_eq!(
        first_fits,
        [16, 25, 31, 39, 54, 62, 80, 88, 128, 151, 161],
        "{}",
        hex(ack)
    );
}
