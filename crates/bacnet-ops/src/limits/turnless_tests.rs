//! Requests that take no turn, as a Who-Is to one network does, beside units
//! behind the same router (#3297): one waits for one new unit there at the
//! most, and not for all of a long one, and the units go on. The clock is
//! paused, so every instant is exact.

use super::tests::at;
use super::unit_tests::{SECOND, ms};
use super::*;
use crate::watch::test_cases::by_case;

/// What went to network 5, and when.
#[derive(Default)]
struct Went {
    /// The first request of each unit, and how many of theirs went.
    units: Vec<Instant>,
    requests: u64,
    /// Each request without a turn: when it was asked for, and when it went.
    turnless: Vec<(Instant, Option<Instant>)>,
}

type Books = Arc<Mutex<Went>>;

/// One caller of units of `size` for a device behind router 5, one after
/// another, each request answered after 50 ms.
async fn units(limits: Arc<RequestLimits>, books: Books, (device, size): (u32, u64)) {
    let device = at(5, device);
    loop {
        let unit = async {
            for i in 0..size {
                let _turn = limits.turn(&device).await?;
                books.locked().requests += 1;
                if i == 0 {
                    books.locked().units.push(Instant::now());
                }
                tokio::time::sleep(ms(50)).await;
            }
            Ok::<_, TogetherError>(())
        };
        let unit = limits.together(&device, 3_600 * SECOND, unit);
        unit.await.unwrap();
    }
}

/// A reader of one local device without a pause.
async fn local_reader(limits: Arc<RequestLimits>) {
    loop {
        let _turn = limits.turn(&at(0, 1)).await.unwrap();
        tokio::time::sleep(ms(50)).await;
    }
}

/// A request without a turn for network 5.
async fn turnless(limits: Arc<RequestLimits>, books: Books) {
    let index = {
        let all = &mut books.locked().turnless;
        all.push((Instant::now(), None));
        all.len() - 1
    };
    limits.without_turn(Some(5)).await.unwrap();
    books.locked().turnless[index].1 = Some(Instant::now());
}

/// 10 requests a second in all, and so many to network 5; none for no rate of
/// its own. One caller's units of three there have begun, and the local reader
/// if there is one.
fn load(rate: u32, reader: bool) -> (Arc<RequestLimits>, Books) {
    load_of(rate, reader, (1, 3))
}

/// The same with so many callers of units, and so many requests in each.
fn load_of(rate: u32, reader: bool, (callers, size): (u32, u64)) -> (Arc<RequestLimits>, Books) {
    let limits = RequestLimits::new(10).with_network_rates(0, [(5, rate)]);
    let (limits, books) = (Arc::new(limits), Books::default());
    for device in 1..=callers {
        let (limits, books) = (Arc::clone(&limits), Arc::clone(&books));
        tokio::spawn(units(limits, books, (device, size)));
    }
    if reader {
        tokio::spawn(local_reader(Arc::clone(&limits)));
    }
    (limits, books)
}

/// So many to network 5 in a second, and how long a unit takes there beside
/// the local reader, with the places that are owed to that: three places of
/// each at the global rate, or three at 2 a second, where the reader has the
/// others meanwhile.
const RATES: [(u32, u64); 3] = [(0, 600), (2, 1_500), (10, 600)];

/// The load of the issue: none of the requests without a turn went in ten
/// minutes. One new unit goes before each at the most, and then that goes in
/// the place of the next. When it comes a unit may have begun: that and what is
/// owed for it take as long again.
async fn a_request_without_a_turn_waits_for_one_unit((rate, unit): (u32, u64)) {
    const ASKED: u64 = 59;
    let (limits, books) = load(rate, true);
    for i in 0..ASKED {
        // At another moment of a unit each time.
        tokio::time::sleep(10 * SECOND + ms(i * 7)).await;
        tokio::spawn(turnless(Arc::clone(&limits), Arc::clone(&books)));
    }
    tokio::time::sleep(10 * SECOND).await;
    let went = books.locked();
    assert_eq!(went.turnless.len() as u64, ASKED);
    let mut passed = 0;
    for (asked, gone) in &went.turnless {
        let gone = gone.expect("it goes");
        let units = went.units.iter().filter(|u| (*asked..gone).contains(u));
        let units: Vec<_> = units.collect();
        assert!(units.len() <= 1, "{units:?} before that of {asked:?}");
        if let Some(begun) = units.first() {
            passed += 1;
            assert!(gone - **begun <= ms(unit), "{:?}", gone - **begun);
        }
        assert!(gone - *asked <= ms(2 * unit), "{:?}", gone - *asked);
    }
    assert!(passed > 0, "a unit went before some");
    // Each costs the units there one place and no more.
    let time = went.units[0].elapsed();
    let places = |time: Duration| time.as_millis() as u64 / (unit / 3);
    let least = (places(time) - ASKED) / 3 - 1;
    let units = went.units.len() as u64;
    assert!(units >= least, "{units} units, not {least}");
}

by_case!(
    a_request_without_a_turn_waits_for_one_unit in RATES:
    no_rate_of_its_own,
    two_a_second,
    ten_a_second,
);

/// It doesn't go too early either. One that comes just after a unit began
/// waits for the rest of that, for the next unit, which goes before it, and
/// for what that owes.
#[tokio::test(start_paused = true)]
async fn one_that_comes_as_a_unit_goes_on_waits_for_the_next() {
    let (limits, books) = load(10, true);
    tokio::time::sleep(10 * SECOND).await;
    let units = || books.locked().units.clone();
    let before = units().len();
    while units().len() == before {
        tokio::time::sleep(ms(1)).await;
    }
    limits.without_turn(Some(5)).await.unwrap();
    let units = units();
    assert_eq!(units.len(), before + 2, "one new unit went before it");
    assert_eq!(units[before + 1].elapsed(), ms(600), "and all of that");
}

/// The callers of units behind router 5, and the requests in each unit.
const LONG: [(u32, u64); 6] = [(1, 9), (1, 40), (1, 1_000), (3, 9), (3, 40), (3, 1_000)];

/// Beside `callers` of units of `size`, one that comes every ten seconds waits
/// for `most` at the most. All units together sent at least so many requests a
/// second.
async fn none_waits_as_long_as_a_unit_takes(
    (callers, size): (u32, u64),
    rate: u32,
    (most, a_second): (Duration, f64),
) {
    const ASKED: u64 = 60;
    let (limits, books) = load_of(rate, true, (callers, size));
    let from = Instant::now();
    for i in 0..ASKED {
        tokio::time::sleep(10 * SECOND + ms(i * 7)).await;
        tokio::spawn(turnless(Arc::clone(&limits), Arc::clone(&books)));
    }
    tokio::time::sleep(10 * SECOND).await;
    let went = books.locked();
    let waits = went.turnless.iter();
    let waits = waits.map(|(asked, gone)| gone.expect("it goes") - *asked);
    let longest = waits.max().unwrap();
    assert!(longest <= most, "{longest:?}");
    let sent = went.requests as f64 / from.elapsed().as_secs_f64();
    assert!(sent >= a_second, "{sent} a second");
}

/// With no rate of the network's own it waits as any other does, however long
/// the units are: for eight places of units, for the reader, which may have
/// come before it, and for eight more. Its place is the next, the 18th. It
/// isn't kept from those that a unit owes either, and the reader takes turns
/// with it there.
async fn a_long_unit_doesnt_keep_it_waiting(units: (u32, u64)) {
    none_waits_as_long_as_a_unit_takes(units, 0, (ms(1_800), 4.9)).await;
}

by_case!(
    a_long_unit_doesnt_keep_it_waiting in LONG:
    of_nine,
    of_forty,
    of_a_thousand,
    of_nine_by_three,
    of_forty_by_three,
    of_a_thousand_by_three,
);

/// At 2 a second there it waits for eight of the network's places and has the
/// ninth. Each comes half a second after the one before, or a place of the
/// global rate later, if the reader has that first: 600 ms. The units have all
/// the others.
async fn a_long_unit_at_the_networks_own_rate_doesnt_either(units: (u32, u64)) {
    none_waits_as_long_as_a_unit_takes(units, 2, (ms(5_400), 1.6)).await;
}

by_case!(
    a_long_unit_at_the_networks_own_rate_doesnt_either in LONG:
    of_nine,
    of_forty,
    of_a_thousand,
    of_nine_by_three,
    of_forty_by_three,
    of_a_thousand_by_three,
);

/// A rate of network 5, whether the local reader has places too, the network of
/// a unit, the requests in it, and how many of them go before one without a turn
/// to that network, which came as the first had gone.
const BETWEEN: [(u32, bool, u16, u64, u64); 6] = [
    // Eight that it waited for, in a row there though not in all.
    (2, true, 5, 20, 9),
    // Eight in a row of all.
    (2, false, 5, 20, 9),
    (0, false, 5, 20, 9),
    (0, false, 0, 20, 9),
    // All of a unit that sends no more than that.
    (2, true, 5, 9, 9),
    (2, true, 5, 5, 5),
];

async fn it_goes_between_after_eight_places(
    (rate, reader, network, size, before): (u32, bool, u16, u64, u64),
) {
    let limits = RequestLimits::new(10).with_network_rates(0, [(5, rate)]);
    let limits = Arc::new(limits);
    let sent = Arc::new(Mutex::new(0));
    let unit = {
        let (limits, sent) = (Arc::clone(&limits), Arc::clone(&sent));
        tokio::spawn(async move {
            let device = at(network, 1);
            let unit = async {
                for _ in 0..size {
                    let _turn = limits.turn(&device).await?;
                    *sent.locked() += 1;
                    tokio::time::sleep(ms(50)).await;
                }
                Ok::<_, TogetherError>(())
            };
            limits.together(&device, 3_600 * SECOND, unit).await
        })
    };
    tokio::time::sleep(ms(10)).await;
    if reader {
        tokio::spawn(local_reader(Arc::clone(&limits)));
    }
    limits.without_turn(Some(network)).await.unwrap();
    assert_eq!(*sent.locked(), before);
    unit.await.unwrap().unwrap();
    assert_eq!(*sent.locked(), size);
}

by_case!(
    it_goes_between_after_eight_places in BETWEEN:
    beside_a_reader_elsewhere,
    at_the_networks_own_rate,
    at_the_global_rate,
    on_the_local_network,
    not_in_a_unit_of_nine,
    not_in_a_shorter_one,
);

/// Of ten that come at once at least one goes before each new unit, and the
/// units go on all the while. With no rate of the network's own up to three
/// go, for the three places that the unit before owes, with a reader elsewhere
/// or without. At a rate of its own it is one, as the reader has what is owed.
const TEN: [(u32, bool); 4] = [(0, true), (2, true), (10, true), (0, false)];

async fn ten_at_once_go_between_the_units((rate, reader): (u32, bool)) {
    let (limits, books) = load(rate, reader);
    tokio::time::sleep(10 * SECOND).await;
    for _ in 0..10 {
        tokio::spawn(turnless(Arc::clone(&limits), Arc::clone(&books)));
    }
    tokio::time::sleep(30 * SECOND).await;
    let went = books.locked();
    let gone = went.turnless.iter().map(|(_, gone)| gone.expect("it goes"));
    let mut gone: Vec<_> = gone.collect();
    gone.sort();
    let units = went.units.iter().filter(|unit| **unit > went.turnless[0].0);
    let units: Vec<_> = units.take_while(|unit| **unit < gone[9]).collect();
    // From the first unit that went before them on.
    let between = units.iter().enumerate().map(|(i, unit)| {
        let until = units.get(i + 1).map_or(gone[9] + ms(1), |next| **next);
        gone.iter()
            .filter(|gone| (**unit..until).contains(gone))
            .count()
    });
    let between: Vec<_> = between.collect();
    // A unit owes the places that it took.
    let most = if rate == 0 { 3 } else { 1 };
    let each = between.iter().all(|count| (1..=most).contains(count));
    assert!(each, "{between:?}");
    // Those that went for what the unit before them owed aren't counted.
    assert!(between.len() >= 10 / most, "{between:?}");
}

by_case!(
    ten_at_once_go_between_the_units in TEN:
    beside_a_reader,
    at_two_a_second,
    at_ten_a_second,
    alone,
);

/// One that waits in line, on a network.
#[derive(Clone, Copy)]
enum One {
    /// A unit of one request, and of three.
    Unit(u16),
    Long(u16),
    Own(u16),
    Turnless(u16),
}

/// The order that `line` goes in, all of which came in that order while one
/// place was taken: the index of each. Each has a device of its own.
async fn order(limits: &Arc<RequestLimits>, line: &[One]) -> Vec<usize> {
    drop(limits.turn(&at(0, 99)).await.unwrap());
    let went = Arc::new(Mutex::new(Vec::new()));
    let mut all = tokio::task::JoinSet::new();
    for (i, one) in line.iter().copied().enumerate() {
        let (limits, went) = (Arc::clone(limits), Arc::clone(&went));
        all.spawn(async move {
            let goes = || went.locked().push(i);
            match one {
                One::Turnless(network) => {
                    limits.without_turn(Some(network)).await.unwrap();
                    goes();
                }
                One::Own(network) => {
                    let _turn = limits.turn(&at(network, i as u32)).await.unwrap();
                    goes();
                    tokio::time::sleep(ms(20)).await;
                }
                One::Unit(network) | One::Long(network) => {
                    let device = at(network, i as u32);
                    let requests = if matches!(one, One::Long(_)) { 3 } else { 1 };
                    let unit = async {
                        for request in 0..requests {
                            let _turn = limits.turn(&device).await?;
                            if request == 0 {
                                goes();
                            }
                            tokio::time::sleep(ms(20)).await;
                        }
                        Ok::<_, TogetherError>(())
                    };
                    limits.together(&device, SECOND, unit).await.unwrap();
                }
            }
        });
        tokio::task::yield_now().await;
    }
    while let Some(one) = all.join_next().await {
        one.unwrap();
    }
    went.locked().clone()
}

/// A rate of the local network, those in line, and the order they go in.
const LINES: [(u32, [One; 4], [usize; 4]); 4] = [
    // The unit that went first is on the network of the last one.
    (
        0,
        [One::Unit(5), One::Own(0), One::Unit(5), One::Turnless(5)],
        [0, 1, 3, 2],
    ),
    // It is on another: the last one waits for the first unit on its own.
    (
        0,
        [One::Unit(6), One::Own(0), One::Unit(5), One::Turnless(5)],
        [0, 1, 2, 3],
    ),
    // No unit keeps the local network free, at the global rate alone: all go
    // in one line, units and others in turn.
    (
        0,
        [One::Unit(0), One::Own(0), One::Unit(0), One::Turnless(0)],
        [0, 1, 2, 3],
    ),
    // One does at a rate of that network's own.
    (
        10,
        [One::Unit(0), One::Own(0), One::Unit(0), One::Turnless(0)],
        [0, 1, 3, 2],
    ),
];

async fn it_goes_before_the_next_unit_there(
    (local, line, order_of_them): (u32, [One; 4], [usize; 4]),
) {
    let limits = RequestLimits::new(10).with_network_rates(0, [(0, local)]);
    assert_eq!(order(&Arc::new(limits), &line).await, order_of_them);
}

by_case!(
    it_goes_before_the_next_unit_there in LINES:
    a_unit_there_went_before,
    a_unit_elsewhere_did,
    on_a_network_that_nobody_keeps,
    at_a_rate_of_the_networks_own,
);

/// A rate of network 5, those in line, and the order they go in: a unit there
/// is next, and places are owed.
const OWED: [(u32, [One; 5], [usize; 5]); 4] = [
    // It has one of these, in its place in line.
    (
        0,
        [
            One::Long(0),
            One::Turnless(5),
            One::Own(0),
            One::Own(0),
            One::Unit(5),
        ],
        [0, 1, 2, 3, 4],
    ),
    // The unit would lose that place at a rate of the network's own: it waits
    // for those elsewhere, and for the unit.
    (
        10,
        [
            One::Long(0),
            One::Turnless(5),
            One::Own(0),
            One::Own(0),
            One::Unit(5),
        ],
        [0, 2, 3, 4, 1],
    ),
    // One that takes a turn there waits all the same until nobody elsewhere
    // can go.
    (
        0,
        [
            One::Long(0),
            One::Own(5),
            One::Own(0),
            One::Turnless(5),
            One::Unit(5),
        ],
        [0, 2, 1, 3, 4],
    ),
    // Nothing is owed: it takes no place from a unit.
    (
        0,
        [
            One::Turnless(5),
            One::Unit(5),
            One::Own(0),
            One::Own(0),
            One::Own(0),
        ],
        [1, 0, 2, 3, 4],
    ),
];

async fn it_has_a_place_that_is_owed((rate, line, order_of_them): (u32, [One; 5], [usize; 5])) {
    let limits = RequestLimits::new(10).with_network_rates(0, [(5, rate)]);
    assert_eq!(order(&Arc::new(limits), &line).await, order_of_them);
}

by_case!(
    it_has_a_place_that_is_owed in OWED:
    in_its_order,
    not_at_a_rate_of_the_networks_own,
    not_one_with_a_turn,
    none_that_isnt_owed,
);

/// A unit that a younger one went before has a turn at a place that is owed,
/// instead of another there (#3290). That is a new unit going too, so one
/// without a turn that waits there goes before it, and then the unit does.
#[tokio::test(start_paused = true)]
async fn it_goes_before_a_unit_that_takes_an_owed_place() {
    let limits = Arc::new(RequestLimits::new(10));
    // The second unit's device is busy as the local one goes.
    let gate = limits.device_gate(&at(5, 3));
    let out = gate.permit().acquire_owned().await;
    tokio::spawn(async move {
        tokio::time::sleep(ms(550)).await;
        drop(out);
    });
    let line = [
        One::Unit(5),
        One::Own(5),
        One::Own(5),
        One::Unit(5),
        One::Long(0),
        One::Turnless(5),
    ];
    assert_eq!(order(&limits, &line).await, [0, 1, 4, 5, 3, 2]);
}

/// A unit whose device is busy, in line before the one without a turn that
/// goes in another unit's place, or after it; and the order they go in.
const BUSY: [([One; 5], usize, [usize; 5]); 2] = [
    (
        [
            One::Unit(5),
            One::Own(0),
            One::Unit(5),
            One::Turnless(5),
            One::Unit(0),
        ],
        4,
        [0, 1, 3, 2, 4],
    ),
    (
        [
            One::Unit(5),
            One::Own(0),
            One::Unit(5),
            One::Unit(0),
            One::Turnless(5),
        ],
        3,
        [0, 1, 4, 2, 3],
    ),
];

/// One goes in the place of a unit. A younger unit, whose device is busy,
/// claims that a second after its own turn came, and not after that place.
async fn a_younger_unit_claims_its_device_no_sooner_for_it(
    (line, busy, order_of_them): ([One; 5], usize, [usize; 5]),
) {
    let limits = Arc::new(RequestLimits::new(10));
    let gate = limits.device_gate(&at(0, busy as u32));
    let out = gate.permit().acquire_owned().await;
    let from = Instant::now();
    let all = {
        let limits = Arc::clone(&limits);
        tokio::spawn(async move { order(&limits, &line).await })
    };
    while !gate.claimed() {
        tokio::time::sleep(ms(10)).await;
        assert!(from.elapsed() < 10 * SECOND, "it claims its device");
    }
    // The others took their places after 100 to 400 ms.
    let claimed = from.elapsed();
    assert!((ms(1_500)..=ms(1_510)).contains(&claimed), "{claimed:?}");
    drop(out);
    assert_eq!(all.await.unwrap(), order_of_them);
}

by_case!(
    a_younger_unit_claims_its_device_no_sooner_for_it in BUSY:
    last_in_line,
    between_the_two,
);
