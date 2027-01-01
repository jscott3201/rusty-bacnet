//! Each rule of the [reserve](super) at the table, by the paused clock the
//! table ages by.

use bacnet_types::MacAddr;
use bacnet_types::enums::{ObjectType, Segmentation};
use bacnet_types::primitives::ObjectIdentifier;
use tokio::time::advance;

use super::super::{Change, DiscoveredDevice};
use super::*;

const SECOND: Duration = Duration::from_secs(1);
/// The device looked for.
const N: u32 = 1_001;

/// A device that announces `instance` now, at local address `at`.
fn device(at: usize, instance: u32) -> DiscoveredDevice {
    DiscoveredDevice {
        object_identifier: ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap(),
        mac_address: MacAddr::from_slice(&(at as u32).to_be_bytes()),
        max_apdu_length: 1476,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        max_segments_accepted: None,
        vendor_id: 42,
        last_seen: now(),
        last_announced: Some(now()),
        source_network: None,
        source_address: None,
    }
}

/// Whether an I-Am for `instance` from address `at` got a row.
fn hears(table: &mut DeviceTable, at: usize, instance: u32) -> bool {
    match table.heard(device(at, instance)).change {
        Change::Inserted => true,
        Change::NoRoom => false,
        other => panic!("address {at} is new to the table: {other:?}"),
    }
}

/// A table whose ordinary rows one station took, at addresses 0 to 4,095
/// for the instances from 100,000.
fn filled() -> DeviceTable {
    let mut table = DeviceTable::new();
    for at in 0..MAX_DEVICE_TABLE_ENTRIES {
        assert!(!table.is_full());
        assert!(hears(&mut table, at, 100_000 + at as u32));
    }
    assert!(table.is_full());
    table
}

/// New addresses, past those [`filled`] uses.
fn fresh() -> impl Iterator<Item = usize> {
    1_000_000..
}

/// [`filled`], with every row of the reserve taken too, by the answers to
/// 256 lookups for the instances from 200,000.
fn filled_whole() -> DeviceTable {
    let mut table = filled();
    let mut at = 500_000;
    for instance in 200_000..200_000 + MAX_LOOKUPS as u32 {
        table.asked_for(instance);
        for _ in 0..ROWS_PER_LOOKUP {
            assert!(hears(&mut table, at, instance));
            at += 1;
        }
    }
    assert_eq!(table.len(), MAX_ROWS);
    table
}

/// The bounds the design gives, as numbers.
#[test]
fn the_reserve_is_1024_rows_for_256_lookups_of_four() {
    assert_eq!(MAX_DEVICE_TABLE_ENTRIES, 4_096);
    assert_eq!(MAX_ROWS, 5_120);
    assert_eq!((MAX_LOOKUPS, ROWS_PER_LOOKUP), (256, 4));
}

/// With the ordinary rows taken, an I-Am nobody asked for is dropped, also
/// while a lookup for another instance is open, and so is a registration
/// by hand, even of the instance looked for: only the answer gets a row.
#[tokio::test(start_paused = true)]
async fn only_the_instance_asked_for_takes_a_reserved_row() {
    let mut table = filled();
    let mut at = fresh();
    assert!(!hears(&mut table, at.next().unwrap(), N), "nobody asked");
    let asked = now();
    table.asked_for(N);
    for other in [N - 1, N + 1, 0, 4_194_303] {
        assert!(!hears(&mut table, at.next().unwrap(), other), "{other}");
    }
    // A registration is no answer to the lookup, and hears so (#3248).
    let mut new = || device(at.next().unwrap(), N);
    assert_eq!(table.register(new()), Change::NoRoom);
    assert_eq!(table.register_by_number(new()), Change::NoRoom);
    assert_eq!(table.register_placeholder(new()), Change::NoRoom);
    assert_eq!(table.len(), MAX_DEVICE_TABLE_ENTRIES);
    assert!(!table.is_full_for(N, asked), "none of its answers dropped");
    assert!(table.is_full_for(N + 1, asked), "never asked for");

    let here = at.next().unwrap();
    assert!(hears(&mut table, here, N));
    assert_eq!(table.len(), MAX_DEVICE_TABLE_ENTRIES + 1);
    let row = table.find(N).unwrap().expect("the device asked for");
    assert_eq!(row.mac_address, device(here, N).mac_address);
    assert!(!table.is_full_for(N, asked));
}

/// A relayed I-Am from the client's own network, stored by that number
/// alone (#2572), answers a lookup as a direct one does.
#[tokio::test(start_paused = true)]
async fn a_relayed_answer_from_this_network_takes_one_too() {
    let mut table = filled();
    table.asked_for(N);
    let heard = table.heard_by_number(device(1_000_000, N));
    assert_eq!(heard.change, Change::Inserted);
}

/// Four new addresses that answer one Who-Is take a row each and a fifth
/// none, which the lookup that sent it learns; an address with a row is
/// refreshed all the same, and takes none.
#[tokio::test(start_paused = true)]
async fn a_fifth_address_for_one_lookup_takes_none() {
    let mut table = filled();
    let mut at = fresh();
    let asked = now();
    table.asked_for(N);
    let four: Vec<usize> = at.by_ref().take(ROWS_PER_LOOKUP).collect();
    for &here in &four {
        assert!(hears(&mut table, here, N));
        let again = table.heard(device(here, N));
        assert_eq!(again.change, Change::Updated, "not counted twice");
    }
    assert!(!table.is_full_for(N, asked), "four, and none dropped");
    advance(SECOND).await;
    let dropped = now();
    assert!(!hears(&mut table, at.next().unwrap(), N));
    assert_eq!(table.claiming(N).count(), ROWS_PER_LOOKUP);
    assert_eq!(table.len(), MAX_DEVICE_TABLE_ENTRIES + ROWS_PER_LOOKUP);
    assert!(table.is_full_for(N, asked));
    assert!(table.is_full_for(N, dropped), "dropped at that very moment");
    assert!(
        !table.is_full_for(N, dropped + SECOND),
        "before this lookup"
    );
}

/// Another Who-Is for an instance still noted starts its count of four and
/// its time again. The lookup before it still learns what it lost, and the
/// new one doesn't pay for that.
#[tokio::test(start_paused = true)]
async fn another_who_is_starts_the_count_and_the_time_again() {
    let mut table = filled();
    let mut at = fresh();
    let first = now();
    table.asked_for(N);
    for here in at.by_ref().take(ROWS_PER_LOOKUP) {
        assert!(hears(&mut table, here, N));
    }
    assert!(!hears(&mut table, at.next().unwrap(), N));
    advance(NOTED_FOR - SECOND).await;
    let second = now();
    table.asked_for(N);
    assert!(table.is_full_for(N, first));
    assert!(!table.is_full_for(N, second));
    advance(NOTED_FOR - SECOND).await;
    for here in at.by_ref().take(ROWS_PER_LOOKUP) {
        assert!(hears(&mut table, here, N), "its own four");
    }
    assert!(!hears(&mut table, at.next().unwrap(), N), "and no more");
    assert!(table.is_full_for(N, second));
}

/// A note ends 30 seconds after its Who-Is, whatever is heard meanwhile: a
/// station that announces the instance all the time, from addresses the
/// table holds and from new ones, can't keep it open.
#[tokio::test(start_paused = true)]
async fn i_ams_dont_keep_an_instance_noted() {
    let mut table = filled();
    let mut at = fresh();
    let asked = now();
    table.asked_for(N);
    let known = at.next().unwrap();
    assert!(hears(&mut table, known, N));
    for second in 1..30 {
        advance(SECOND).await;
        table.heard(device(known, N));
        table.heard(device(0, N));
        if second % 9 == 0 {
            assert!(hears(&mut table, at.next().unwrap(), N), "{second} s");
        }
        assert!(!table.is_full_for(N, asked), "{second} s");
    }
    advance(SECOND).await;
    assert!(table.is_full_for(N, asked), "30 seconds later");
    assert!(!hears(&mut table, at.next().unwrap(), N));
    // The rows it has are refreshed as ever.
    assert_eq!(table.heard(device(known, N)).change, Change::Updated);
}

/// 256 instances are noted at once. One more isn't, so its answers have no
/// right to a row and its lookup learns it; one noted already is noted
/// again; and one whose time is over makes room.
#[tokio::test(start_paused = true)]
async fn a_257th_lookup_has_no_reserved_row() {
    let mut table = filled();
    let mut at = fresh();
    let asked = now();
    table.asked_for(0);
    advance(SECOND).await;
    for instance in 1..MAX_LOOKUPS as u32 {
        table.asked_for(instance);
    }
    table.asked_for(N);
    assert!(table.is_full_for(N, asked));
    assert!(!hears(&mut table, at.next().unwrap(), N));
    // Noted already: refreshed with the notes full.
    table.asked_for(1);
    assert!(!table.is_full_for(0, asked) && !table.is_full_for(255, asked));
    // The first one's time is over: one instance more, and only one.
    advance(NOTED_FOR - SECOND).await;
    table.asked_for(N);
    table.asked_for(N + 1);
    assert!(hears(&mut table, at.next().unwrap(), N));
    assert!(!hears(&mut table, at.next().unwrap(), N + 1));
    assert!(!hears(&mut table, at.next().unwrap(), 0));
    assert!(hears(&mut table, at.next().unwrap(), 255));
}

/// A lookup that went out unnoted, as 256 others were, and lost its answer
/// still learns it once another lookup notes the instance: there was no
/// note to remember the drop. The other, and one noted all along, learn of
/// no drop of theirs.
#[tokio::test(start_paused = true)]
async fn an_unnoted_lookup_learns_of_its_drop_from_no_later_note() {
    let mut table = filled();
    let mut at = fresh();
    table.asked_for(0);
    advance(SECOND).await;
    let kept = now();
    for instance in 1..MAX_LOOKUPS as u32 {
        table.asked_for(instance);
    }
    advance(NOTED_FOR - 2 * SECOND).await;
    let unnoted = now();
    table.asked_for(N);
    assert!(!hears(&mut table, at.next().unwrap(), N), "no note");
    advance(SECOND).await;
    let other = now();
    table.asked_for(N);
    assert!(table.is_full_for(N, unnoted));
    assert!(!table.is_full_for(N, other));
    assert!(!table.is_full_for(255, kept) && !table.is_full_for(255, unnoted));
    assert!(hears(&mut table, at.next().unwrap(), N));
}

/// The same for a lookup whose note gave its place up once its time was
/// over: whoever notes the instance again, it may have lost an answer.
#[tokio::test(start_paused = true)]
async fn a_lookup_whose_note_was_given_up_learns_of_its_drop() {
    let mut table = filled();
    let mut at = fresh();
    let first = now();
    table.asked_for(N);
    advance(NOTED_FOR).await;
    for instance in 0..MAX_LOOKUPS as u32 - 1 {
        table.asked_for(instance);
    }
    // The 257th: N's note is given up for it.
    table.asked_for(300);
    assert!(!hears(&mut table, at.next().unwrap(), N));
    advance(NOTED_FOR).await;
    let second = now();
    table.asked_for(N);
    assert!(table.is_full_for(N, first));
    assert!(!table.is_full_for(N, second));
}

/// A lookup that waits longer than its note lasts, and loses an answer
/// after it, still learns it when another Who-Is notes the instance again.
#[tokio::test(start_paused = true)]
async fn a_drop_after_the_note_ended_is_remembered() {
    let mut table = filled();
    let mut at = fresh();
    let first = now();
    table.asked_for(N);
    advance(NOTED_FOR + 5 * SECOND).await;
    assert!(!hears(&mut table, at.next().unwrap(), N));
    advance(5 * SECOND).await;
    let second = now();
    table.asked_for(N);
    assert!(table.is_full_for(N, first));
    assert!(table.answer_dropped(N, &(first..=second)));
    assert!(!table.is_full_for(N, second));
    assert!(!table.answer_dropped(N, &(second..=second + SECOND)));
}

/// An answer known to be dropped counts however many rows go after it; a
/// lookup sent since then, or for another instance, finds room.
#[tokio::test(start_paused = true)]
async fn a_known_drop_counts_once_rows_went() {
    let mut table = filled();
    let mut at = fresh();
    let asked = now();
    table.asked_for(N);
    for here in at.by_ref().take(ROWS_PER_LOOKUP) {
        assert!(hears(&mut table, here, N));
    }
    advance(SECOND).await;
    assert!(!hears(&mut table, at.next().unwrap(), N));
    advance(SECOND).await;
    table.purge_stale(SECOND);
    assert_eq!(table.len(), 0);
    assert!(table.is_full_for(N, asked));
    assert!(!table.is_full_for(N, now()));
    assert!(!table.is_full_for(N + 1, asked));
}

/// Whether an answer was dropped within a window that began with the
/// lookup is known exactly, both ends included, however many drops follow
/// and however late it is asked. After another Who-Is a drop before it is
/// remembered until the next one.
#[tokio::test(start_paused = true)]
async fn a_drop_is_known_by_the_window_it_fell_in() {
    let mut table = filled_whole();
    advance(NOTED_FOR).await;
    let mut at = fresh();
    let mut lose = |table: &mut DeviceTable| {
        assert!(!hears(table, at.next().unwrap(), N));
        now()
    };
    let asked = now();
    table.asked_for(N);
    advance(SECOND).await;
    assert!(!table.answer_dropped(N, &(asked..=now())));
    let first = lose(&mut table);
    advance(NOTED_FOR).await;
    lose(&mut table);
    advance(SECOND).await;
    let last = lose(&mut table);
    let moment = Duration::from_millis(1);
    for (from, until, dropped) in [
        (asked, first - moment, false),
        (asked, first, true),
        (first, first + moment, true),
        (asked, last, true),
        (last, last + SECOND, true),
        (last + moment, last + SECOND, false),
    ] {
        let known = table.answer_dropped(N, &(from..=until));
        assert_eq!(known, dropped, "{:?} on", from - asked);
    }
    assert!(!table.answer_dropped(N + 1, &(asked..=last)));

    // Another Who-Is: the last drop is still known, the first no more.
    advance(SECOND).await;
    table.asked_for(N);
    assert!(table.answer_dropped(N, &(last..=last)));
    assert!(!table.answer_dropped(N, &(asked..=first)));
    advance(SECOND).await;
    let next = lose(&mut table);
    advance(SECOND).await;
    lose(&mut table);
    assert!(table.answer_dropped(N, &(next..=next)));
    assert!(!table.answer_dropped(N, &(last..=last)));
}

/// With the reserve taken too the answer to a lookup is dropped as it is
/// without one, no row in use gives way, and the lookup learns it.
#[tokio::test(start_paused = true)]
async fn a_full_reserve_drops_an_answer_and_keeps_every_row() {
    let mut table = filled_whole();
    let before: Vec<_> = table.all().iter().map(DiscoveredDevice::address).collect();
    // The notes are full as well: their time ends, the rows stay.
    advance(NOTED_FOR).await;
    let asked = now();
    table.asked_for(N);
    assert!(table.is_full_for(N, asked));
    assert!(!hears(&mut table, 1_000_000, N));
    assert!(table.is_full_for(N, asked));
    let after: Vec<_> = table.all().iter().map(DiscoveredDevice::address).collect();
    assert_eq!(before, after);
}

/// A row a lookup took ages as any other, and counts as an ordinary one as
/// soon as another row goes: an I-Am nobody asked for takes none until
/// fewer than 4,096 are left, and the reserve is whole again only then.
#[tokio::test(start_paused = true)]
async fn a_reserved_row_counts_as_an_ordinary_one_once_a_row_goes() {
    let mut table = filled();
    let mut at = fresh();
    let mut taken = Vec::new();
    for instance in [N, N + 1] {
        table.asked_for(instance);
        taken.extend(at.by_ref().take(ROWS_PER_LOOKUP).inspect(|&here| {
            assert!(hears(&mut table, here, instance));
        }));
    }
    let purge = |table: &mut DeviceTable| table.purge_stale_collect(10 * SECOND).lost.len();
    let refresh = |table: &mut DeviceTable, ordinary: std::ops::Range<usize>, taken: &[usize]| {
        for here in ordinary {
            table.heard(device(here, 100_000 + here as u32));
        }
        for &here in taken {
            table.heard(device(here, N));
        }
    };
    // Eight ordinary rows go, and the eight taken stay in their place.
    advance(11 * SECOND).await;
    refresh(&mut table, 8..MAX_DEVICE_TABLE_ENTRIES, &taken);
    assert_eq!(purge(&mut table), 8);
    assert_eq!(table.len(), MAX_DEVICE_TABLE_ENTRIES);
    assert!(!hears(&mut table, at.next().unwrap(), 7), "nobody asked");
    // Two of the taken rows age out: two rows for anyone.
    advance(11 * SECOND).await;
    refresh(&mut table, 8..MAX_DEVICE_TABLE_ENTRIES, &taken[2..]);
    assert_eq!(purge(&mut table), 2);
    assert!(hears(&mut table, at.next().unwrap(), 7));
    assert!(hears(&mut table, at.next().unwrap(), 7));
    assert!(!hears(&mut table, at.next().unwrap(), 7));
    // The reserve is whole again: 1,024 rows, and none past them.
    advance(NOTED_FOR).await;
    let mut instance = 300_000;
    while table.len() < MAX_ROWS {
        table.asked_for(instance);
        for here in at.by_ref().take(ROWS_PER_LOOKUP) {
            assert!(hears(&mut table, here, instance));
        }
        instance += 1;
    }
    assert!(!hears(&mut table, at.next().unwrap(), N));
}

/// A table with room takes rows as it did, and an answer that finds an
/// ordinary row isn't counted: the four are those above 4,096.
#[tokio::test(start_paused = true)]
async fn an_ordinary_row_is_not_counted_as_a_reserved_one() {
    let mut table = DeviceTable::new();
    table.asked_for(N);
    for at in 0..MAX_DEVICE_TABLE_ENTRIES {
        assert!(!table.is_full_for(N, now()) && !table.is_full_for(7, now()));
        assert!(hears(&mut table, at, N));
    }
    for at in fresh().take(ROWS_PER_LOOKUP) {
        assert!(hears(&mut table, at, N));
    }
    assert!(!hears(&mut table, 2_000_000, N));
}

/// SplitMix64: a fixed seed gives a fixed run.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((mixed ^ (mixed >> 31)) % limit as u64) as usize
    }
}

/// What the rules say the table holds, kept as plainly as they read, and
/// everything that happened, which the table can't keep: every I-Am ever
/// dropped, noted instance or not.
#[derive(Default)]
struct Model {
    /// Each address's instance and when it was last heard.
    rows: BTreeMap<usize, (u32, Instant)>,
    /// Each instance's latest noted Who-Is, and the rows its answers took
    /// above 4,096.
    noted: BTreeMap<u32, (Instant, usize)>,
    /// When each I-Am for an instance was dropped.
    dropped: BTreeMap<u32, Vec<Instant>>,
}

/// One Who-Is for an instance, and whether it was noted.
#[derive(Clone, Copy)]
struct Asked {
    instance: u32,
    since: Instant,
    noted: bool,
}

/// How often the runs drew the cases that decide what a lookup is told, for
/// a lookup that lost an answer while the reserve had rows left.
#[derive(Debug, Default)]
struct Drawn {
    /// It went out unnoted, and another's note is open now.
    unnoted: usize,
    /// Its own note ended before the answer came, and another's is open now.
    renewed: usize,
    /// Rows went since: the table isn't full any more.
    aged: usize,
    /// One was dropped in a window that began with it, and another after.
    within: usize,
    /// One was dropped only after the window.
    past: usize,
}

impl Model {
    fn open(&self, instance: u32) -> bool {
        let noted = self.noted.get(&instance);
        noted.is_some_and(|(asked, _)| now() - *asked < NOTED_FOR)
    }

    fn ask(&mut self, instance: u32) -> Asked {
        let others = self
            .noted
            .keys()
            .filter(|&&i| i != instance && self.open(i));
        let noted = others.count() < 256;
        if noted {
            self.noted.insert(instance, (now(), 0));
        }
        Asked {
            instance,
            since: now(),
            noted,
        }
    }

    fn hear(&mut self, at: usize, instance: u32, answer: bool) {
        let open = answer && self.open(instance);
        let held = self.rows.len();
        if !self.rows.contains_key(&at) && held >= 4_096 {
            let noted = self.noted.get_mut(&instance);
            match noted.filter(|(_, took)| open && held < 5_120 && *took < 4) {
                Some((_, took)) => *took += 1,
                None if answer => {
                    self.dropped.entry(instance).or_default().push(now());
                    return;
                }
                None => return,
            }
        }
        self.rows.insert(at, (instance, now()));
    }

    /// Whether the lookup `asked` may be `told` that an answer to it may
    /// have been dropped. One noted, for as long as a note lasts, is told
    /// exactly that, or that no row is left, whatever became of others; any
    /// other is told so whenever an answer was dropped, and may be without,
    /// while the table is full.
    fn agrees(&self, asked: Asked, told: bool, drawn: &mut Drawn) -> bool {
        let Asked {
            instance, since, ..
        } = asked;
        let dropped = self.dropped.get(&instance);
        let last = dropped.and_then(|dropped| dropped.last().copied());
        let last = last.filter(|&at| at >= since);
        let (lost, open) = (last.is_some(), self.open(instance));
        let (full, none_left) = (self.rows.len() >= 4_096, self.rows.len() >= 5_120);
        let covered = asked.noted && now() - since < NOTED_FOR;
        if let Some(at) = last
            && !none_left
        {
            let first = dropped.and_then(|d| d.iter().find(|&&at| at >= since));
            let late = first.is_some_and(|&first| first >= since + NOTED_FOR);
            drawn.unnoted += usize::from(full && open && !asked.noted && at > since);
            drawn.renewed += usize::from(full && open && asked.noted && late);
            drawn.aged += usize::from(!full && covered);
        }
        match (covered, full) {
            (true, _) => told == (lost || none_left),
            (false, true) => told || (open && !lost && !none_left),
            (false, false) => !told || lost,
        }
    }
}

impl Model {
    /// Whether `known` is right for an I-Am dropped `within` a window that
    /// began with the lookup `asked`: exactly while its note is `kept` and
    /// no other Who-Is for the instance was noted since, and never more than
    /// what happened.
    fn dropped_within(
        &self,
        asked: Asked,
        within: &RangeInclusive<Instant>,
        (known, kept): (bool, bool),
        drawn: &mut Drawn,
    ) -> bool {
        let none = Vec::new();
        let dropped = self.dropped.get(&asked.instance).unwrap_or(&none);
        let happened = dropped.iter().any(|at| within.contains(at));
        let after = dropped.iter().any(|at| at > within.end());
        let latest = self.noted.get(&asked.instance).map(|(asked, _)| *asked);
        if asked.noted && kept && latest == Some(asked.since) {
            drawn.within += usize::from(happened && after);
            drawn.past += usize::from(!happened && after);
            known == happened
        } else {
            !known || happened
        }
    }
}

/// Announcements asked for and not, registrations, lookups and ageing in
/// any order, from fixed seeds: the table holds what the rules say, never
/// more than 5,120 rows, and never a row above 4,096 but for an answer. A
/// lookup up to a minute old is told when an answer to it was dropped,
/// whatever became of its note, and whoever noted the instance since; and
/// whether one was dropped in a window after it is known.
#[tokio::test(start_paused = true)]
async fn any_run_keeps_to_the_rules_and_the_bounds() {
    let mut fullest = 0;
    let mut drawn = Drawn::default();
    for seed in 0..6u64 {
        let mut random = Random(seed);
        let mut table = filled();
        let mut model = Model::default();
        for at in 0..MAX_DEVICE_TABLE_ENTRIES {
            model.hear(at, 100_000 + at as u32, true);
        }
        let mut next = 1_000_000;
        // Some seeds look for few instances, whose lookups overlap, some
        // for more, and some for more at once than can be noted.
        let (instances, pause) = [(40, 2_000), (400, 2_000), (500, 200)][seed as usize % 3];
        let mut lookups: Vec<Asked> = Vec::new();
        for step in 0..9_000 {
            // A lookup and an I-Am at one instant would have no order.
            advance(Duration::from_micros(1)).await;
            let instance = random.below(instances) as u32;
            match random.below(100) {
                0..45 => {
                    table.heard(device(next, instance));
                    model.hear(next, instance, true);
                    next += 1;
                }
                45..60 => {
                    let at = match random.below(2) {
                        0 => random.below(MAX_DEVICE_TABLE_ENTRIES),
                        _ => next - 1 - random.below(1_000),
                    };
                    table.heard(device(at, instance));
                    model.hear(at, instance, true);
                }
                60..65 => {
                    table.upsert(device(next, instance));
                    model.hear(next, instance, false);
                    next += 1;
                }
                65..90 => {
                    table.asked_for(instance);
                    lookups.push(model.ask(instance));
                }
                90..99 => {
                    let pause = random.below(pause) as u64;
                    advance(Duration::from_millis(pause)).await;
                    lookups.retain(|asked| now() - asked.since < 2 * NOTED_FOR);
                }
                _ if step % 4_500 > 3_500 => {
                    let age = Duration::from_millis((random.below(450) * pause) as u64);
                    table.purge_stale(age);
                    model.rows.retain(|_, (_, heard)| now() - *heard <= age);
                    // Half the time a station fills it up again at once.
                    while random.0.is_multiple_of(2) && table.len() < MAX_DEVICE_TABLE_ENTRIES {
                        table.heard(device(next, 100_000));
                        model.hear(next, 100_000, true);
                        next += 1;
                    }
                }
                _ => {}
            }
            assert!(table.len() <= 5_120);
            assert_eq!(table.len(), model.rows.len(), "seed {seed} step {step}");
            fullest = fullest.max(table.len());
            for _ in 0..lookups.len().min(4) {
                let asked = lookups[random.below(lookups.len())];
                let told = table.is_full_for(asked.instance, asked.since);
                assert!(
                    model.agrees(asked, told, &mut drawn),
                    "seed {seed} step {step} instance {}: {told}",
                    asked.instance
                );
                let within = Duration::from_millis(random.below(5_000) as u64);
                let within = asked.since..=asked.since + within;
                let known = table.answer_dropped(asked.instance, &within);
                // A note is given up only once 256 are held.
                let kept = instances <= MAX_LOOKUPS || now() - asked.since < NOTED_FOR;
                assert!(
                    model.dropped_within(asked, &within, (known, kept), &mut drawn),
                    "seed {seed} step {step} instance {}: {known} within {within:?}",
                    asked.instance
                );
            }
            if step % 500 == 0 {
                let rows: BTreeMap<_, _> = model
                    .rows
                    .iter()
                    .map(|(at, (instance, _))| (device(*at, 0).mac_address, *instance))
                    .collect();
                let held: BTreeMap<_, _> = table
                    .all()
                    .into_iter()
                    .map(|row| (row.mac_address, row.object_identifier.instance_number()))
                    .collect();
                assert_eq!(rows, held, "seed {seed} step {step}");
            }
        }
    }
    assert_eq!(fullest, 5_120, "the runs reach the bound");
    let Drawn {
        unnoted,
        renewed,
        aged,
        within,
        past,
    } = drawn;
    let fewest = [unnoted, renewed, aged, within, past].into_iter().min();
    assert!(fewest > Some(20), "{drawn:?}");
}
