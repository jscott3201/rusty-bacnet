//! Every revision mark #2848 put on the enum tables, by the addendum that
//! adds the values: a wrong mark, a mark outside these rows, or a value
//! named or dropped inside one fails here.
//!
//! Where each revision number comes from:
//! - the addendum's own text: ca and cc (24), cn (26);
//! - only the revision table of the tracking issue, #2864, since the
//!   addendum doesn't state it: bv (24), cf (25), bx and ci (27), cj (28),
//!   cp (29);
//! - unknown: units 47968-47981 are in ASHRAE's data types file and in no
//!   addendum this crate's sources hold.

use super::tests::xd_crosscheck::marked_tables;

/// Where an addendum's revision number comes from.
#[derive(Clone, Copy, Debug)]
enum Source {
    /// The addendum's own text.
    Text,
    /// Only the tracking issue's table.
    Issue,
    /// No addendum at hand.
    Unknown,
}

/// One run of values an addendum adds to a table: its mark, and how many of
/// `first..=last` the table names.
struct Pin {
    addendum: &'static str,
    source: Source,
    revision: Option<u16>,
    table: &'static str,
    first: u32,
    last: u32,
    named: usize,
}

const fn pin(
    addendum: &'static str,
    source: Source,
    revision: Option<u16>,
    table: &'static str,
    (first, last): (u32, u32),
    named: usize,
) -> Pin {
    Pin {
        addendum,
        source,
        revision,
        table,
        first,
        last,
        named,
    }
}

use Source::{Issue, Text, Unknown};

const PINS: &[Pin] = &[
    // Addendum ca: the colour objects and Lighting Output trims.
    pin("ca", Text, Some(24), "ObjectType", (63, 64), 2),
    pin(
        "ca",
        Text,
        Some(24),
        "PropertyIdentifier",
        (4194328, 4194332),
        5,
    ),
    pin(
        "ca",
        Text,
        Some(24),
        "PropertyIdentifier",
        (4194334, 4194337),
        4,
    ),
    pin("ca", Text, Some(24), "LightingInProgress", (5, 5), 1),
    pin("ca", Text, Some(24), "ColorOperation", (0, 6), 7),
    pin("ca", Text, Some(24), "ColorOperationInProgress", (0, 4), 5),
    pin("ca", Text, Some(24), "ColorTransition", (0, 2), 3),
    // Addendum cc: BACnet/SC.
    pin("cc", Text, Some(24), "PropertyIdentifier", (508, 511), 4),
    pin(
        "cc",
        Text,
        Some(24),
        "PropertyIdentifier",
        (4194304, 4194327),
        24,
    ),
    pin("cc", Text, Some(24), "NetworkType", (11, 11), 1),
    pin("cc", Text, Some(24), "NetworkPortCommand", (8, 9), 2),
    pin("cc", Text, Some(24), "ScConnectionState", (0, 3), 4),
    pin("cc", Text, Some(24), "ScHubConnectorState", (0, 2), 3),
    pin("cc", Text, Some(24), "ErrorCode", (200, 205), 6),
    // Addendum bv: a Schedule property.
    pin(
        "bv",
        Issue,
        Some(24),
        "PropertyIdentifier",
        (4194333, 4194333),
        1,
    ),
    // Addendum cf: an abort reason.
    pin("cf", Issue, Some(25), "AbortReason", (12, 12), 1),
    // Addendum cn: units; 47957 is a gap it leaves.
    pin(
        "cn",
        Text,
        Some(26),
        "EngineeringUnits",
        (47823, 47967),
        144,
    ),
    pin("-", Unknown, None, "EngineeringUnits", (47968, 47981), 14),
    // Addendum bx: device address proxying.
    pin("bx", Issue, Some(27), "NetworkPortCommand", (10, 10), 1),
    pin(
        "bx",
        Issue,
        Some(27),
        "PropertyIdentifier",
        (4194338, 4194340),
        3,
    ),
    pin(
        "bx",
        Issue,
        Some(27),
        "PropertyIdentifier",
        (4194349, 4194349),
        1,
    ),
    // Addendum ci: two error codes.
    pin("ci", Issue, Some(27), "ErrorCode", (206, 206), 1),
    pin("ci", Issue, Some(27), "ErrorCode", (227, 227), 1),
    // Addendum cj: lighting on values and toggles.
    pin(
        "cj",
        Issue,
        Some(28),
        "PropertyIdentifier",
        (4194341, 4194342),
        2,
    ),
    pin("cj", Issue, Some(28), "LightingOperation", (11, 14), 4),
    pin("cj", Issue, Some(28), "BinaryLightingPV", (6, 6), 1),
    // Addendum cp: authorization.
    pin(
        "cp",
        Issue,
        Some(29),
        "PropertyIdentifier",
        (4194343, 4194348),
        6,
    ),
    pin("cp", Issue, Some(29), "ConfirmedServiceChoice", (34, 34), 1),
    pin("cp", Issue, Some(29), "ServiceSupported", (49, 49), 1),
    pin("cp", Issue, Some(29), "ErrorCode", (207, 226), 20),
    pin("cp", Issue, Some(29), "ErrorCode", (228, 229), 2),
];

/// Each row's values carry its mark, and it names as many as it says.
#[test]
fn each_addendums_values_carry_its_revision() {
    let tables = marked_tables();
    for pin in PINS {
        let members = &tables
            .iter()
            .find(|(table, _)| *table == pin.table)
            .unwrap_or_else(|| panic!("no table {}", pin.table))
            .1;
        let inside: Vec<_> = members
            .iter()
            .filter(|(_, value, _)| (pin.first..=pin.last).contains(value))
            .collect();
        assert_eq!(
            inside.len(),
            pin.named,
            "{} {}..={} ({}, {:?})",
            pin.table,
            pin.first,
            pin.last,
            pin.addendum,
            pin.source
        );
        for (name, value, revision) in inside {
            assert_eq!(
                *revision, pin.revision,
                "{}::{name} ({value}), Addendum {} ({:?})",
                pin.table, pin.addendum, pin.source
            );
        }
    }
}

/// Every member marked other than 22 falls in a row, so a new mark needs
/// one.
#[test]
fn every_later_mark_has_a_row() {
    for (table, members) in marked_tables() {
        for (name, value, revision) in members {
            if revision == Some(22) {
                continue;
            }
            assert!(
                PINS.iter()
                    .any(|p| p.table == table && (p.first..=p.last).contains(&value)),
                "{table}::{name} ({value}) is marked {revision:?} and has no row"
            );
        }
    }
}
