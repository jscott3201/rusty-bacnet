//! Accepted differences between our tables and ASHRAE's XD data-types file,
//! read by `xd_crosscheck.rs` (#2435).
//!
//! The file calls itself protocol revision 24, but it is a mix: it already
//! holds some later addenda's values (Addendum cn's units, ci's and cp's
//! error codes) and not others (bx's, cj's and cp's properties, cp's
//! service). Step 2 of #2435 named the later values and #2848 took the
//! later names, so no `later-addition` or `later-rename` entry is left; the
//! categories stay so that a new difference can be recorded. Our
//! identifiers follow the newest published names (#2848), so where a later
//! addendum renamed a value and the file keeps the earlier name, an
//! `older-name` entry records it.
//! A value we name that its table marks as added after 2020 (`=> <revision>`,
//! #2848) and that the file names nowhere in that table, at any value, is
//! excused without an entry: the file lacks that addendum's values. One the
//! file names at another value is a difference, and needs an entry.
//!
//! One entry per line: `<category> <table> <value>[..<last>] [<ours> <file's>] | <reason>`.
//! `<table>` is our type name, or the file's table path for a file table with
//! no counterpart. A range covers every value the relevant side names in it,
//! and each of those must still differ. The reason is in our own words.
//!
//! - `later-addition`: the file names values that 135-2020 doesn't, and we don't name them yet.
//! - `older-name`: our identifier follows a later addendum; the file keeps an earlier name.
//! - `file-spelling`: the file spells the name differently from the addendum that gives it; we
//!   follow the addendum, the normative text.
//! - `later-rename`: our identifier is the 2020 name; the file carries a later rename we have
//!   not taken yet.
//! - `ours-only`: we name values the file doesn't.
//! - `file-duplicate`: the file gives one value two names, so we leave it unnamed.
//! - `file-error`: the file also gives `<value>` a name that belongs to another value; we name
//!   both values as corrected, so the file's stray name is excused at its other value too.
//! - `unmatched-type`: a table with no counterpart on the other side (value 0, no names).

use core::ops::RangeInclusive;

pub(super) const ALLOWED: &str = "
file-spelling EngineeringUnits 141 WATTS_PER_SQUARE_METER_KELVIN watts-per-square-meter-per-kelvin | Addendum cn strikes only degree, with no per before kelvin (189 has both per)
older-name EngineeringUnits 203 WATT_REACTIVE_HOURS watt-hours-reactive | Addendum cn moves reactive ahead of hours; the file keeps the 2020 order
older-name EngineeringUnits 204 KILOWATT_REACTIVE_HOURS kilowatt-hours-reactive | Addendum cn moves reactive ahead of hours; the file keeps the 2020 order
older-name EngineeringUnits 205 MEGAWATT_REACTIVE_HOURS megawatt-hours-reactive | Addendum cn moves reactive ahead of hours; the file keeps the 2020 order
older-name EngineeringUnits 242 VOLT_AMPERE_REACTIVE_HOURS volt-ampere-hours-reactive | Addendum cn moves reactive ahead of hours; the file keeps the 2020 order
older-name EngineeringUnits 243 KILOVOLT_AMPERE_REACTIVE_HOURS kilovolt-ampere-hours-reactive | Addendum cn moves reactive ahead of hours; the file keeps the 2020 order
older-name EngineeringUnits 244 MEGAVOLT_AMPERE_REACTIVE_HOURS megavolt-ampere-hours-reactive | Addendum cn moves reactive ahead of hours; the file keeps the 2020 order


ours-only ConfirmedServiceChoice 13 | revision 12 removed ReadPropertyConditional, retained for old captures
ours-only ConfirmedServiceChoice 24..25 | revision 11 removed Authenticate and RequestKey, retained for old captures
ours-only EnableDisable 1 | deprecated before 2020; kept to decode older requests
ours-only ErrorCode 1 | network security, which 2020 already removed
ours-only ErrorCode 6 | network security, which 2020 already removed
ours-only ErrorCode 12 | network security, which 2020 already removed
ours-only ErrorCode 15 | network security, which 2020 already removed
ours-only ErrorCode 28 | network security, which 2020 already removed
ours-only ErrorCode 90..94 | network security, which 2020 already removed
ours-only ErrorCode 98..100 | network security, which 2020 already removed
ours-only ErrorCode 102 | network security, which 2020 already removed
ours-only ErrorCode 105 | network security, which 2020 already removed
ours-only ErrorCode 107..109 | network security, which 2020 already removed
ours-only NetworkType 8 | withdrawn by revision 18, before 2020
ours-only ObjectType 38 | network security, which 2020 already removed
ours-only ObjectTypesSupported 38 | network security, which 2020 already removed
ours-only PropertyIdentifier 327..337 | network security, which 2020 already removed
ours-only ServiceSupported 13 | revision 12 removed ReadPropertyConditional, retained for older devices' strings
ours-only ServiceSupported 24..25 | revision 11 removed Authenticate and RequestKey, retained for older devices' strings

file-error EngineeringUnits 47910 MILLISIEMENS_PER_CENTIMETER active-energy-pulse-value | the file lists the pulse-value name here as well; we keep that name at 47918
ours-only EngineeringUnits 47918 | Addendum cn's unit list gives this name 47910, already millisiemens-per-centimeter, and its index 47918; the file follows the list, we the index

unmatched-type PduType 0 | the file describes PDUs as a choice of sequences, not an enumeration
unmatched-type 0-BACnetAccumulatorRecord/accumulator-status 0 | no table of ours yet
unmatched-type 0-BACnetPriorityFilter 0 | BACnetPriorityFilter has no per-bit names (bit N is priority N+1)
unmatched-type 0-BACnetResultFlags 0 | ReadRange result flags are three booleans in bacnet-services
unmatched-type 0-BACnetRouterEntry/status 0 | no table of ours; nothing reports a router entry status
";

/// Why a difference is accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Category {
    LaterAddition,
    OlderName,
    FileSpelling,
    LaterRename,
    OursOnly,
    FileDuplicate,
    FileError,
    UnmatchedType,
}

/// One accepted difference, or a run of them over `values`.
#[derive(Debug)]
pub(super) struct Allowed {
    pub category: Category,
    pub table: &'static str,
    pub values: RangeInclusive<u32>,
    /// For a name difference: our identifier and the file's name.
    pub ours: &'static str,
    pub xd: &'static str,
    pub why: &'static str,
}

/// Parse [`ALLOWED`], panicking on a malformed line.
pub(super) fn allowed() -> Vec<Allowed> {
    let mut entries = Vec::new();
    for line in ALLOWED.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (fields, why) = line
            .split_once(" | ")
            .unwrap_or_else(|| panic!("no reason: {line}"));
        let fields: Vec<&'static str> = fields.split(' ').collect();
        let category = match fields[0] {
            "later-addition" => Category::LaterAddition,
            "older-name" => Category::OlderName,
            "file-spelling" => Category::FileSpelling,
            "later-rename" => Category::LaterRename,
            "ours-only" => Category::OursOnly,
            "file-duplicate" => Category::FileDuplicate,
            "file-error" => Category::FileError,
            "unmatched-type" => Category::UnmatchedType,
            other => panic!("unknown category {other}: {line}"),
        };
        let names = matches!(
            category,
            Category::OlderName
                | Category::FileSpelling
                | Category::LaterRename
                | Category::FileError
        );
        assert_eq!(
            fields.len(),
            if names { 5 } else { 3 },
            "field count: {line}"
        );
        let number = |s: &str| {
            s.parse::<u32>()
                .unwrap_or_else(|_| panic!("number {s}: {line}"))
        };
        let values = match fields[2].split_once("..") {
            Some((lo, hi)) => number(lo)..=number(hi),
            None => number(fields[2])..=number(fields[2]),
        };
        assert!(!values.is_empty(), "empty range: {line}");
        entries.push(Allowed {
            category,
            table: fields[1],
            values,
            ours: if names { fields[3] } else { "" },
            xd: if names { fields[4] } else { "" },
            why: why.trim(),
        });
    }
    entries
}
