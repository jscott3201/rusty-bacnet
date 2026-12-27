//! The places of one rate: given back, moved for a unit's, and never two
//! at once.

use super::*;

const MS: Duration = Duration::from_millis(1);
const WIDE: Duration = Duration::from_millis(100);

fn ticket(class: Class, number: u64) -> Ticket {
    Ticket { class, number }
}

fn other(number: u64) -> Ticket {
    ticket(Class::Other, number)
}

/// Where each of `tickets` goes, in milliseconds after `start`.
fn places(schedule: &Schedule, start: Instant, tickets: &[Ticket]) -> Vec<u128> {
    tickets
        .iter()
        .map(|&ticket| {
            let place = schedule.places[schedule.position(ticket).unwrap()];
            (place.at - start).as_millis()
        })
        .collect()
}

/// `count` ordinary places booked at `now`, from ticket 0.
fn queue(schedule: &mut Schedule, now: Instant, count: u64) -> Vec<Ticket> {
    let tickets: Vec<Ticket> = (0..count).map(other).collect();
    for &ticket in &tickets {
        schedule.book(now, WIDE, ticket, false);
    }
    tickets
}

/// Places go one after another; one given back is the next request's, and
/// the ones after it stay.
#[tokio::test(start_paused = true)]
async fn a_place_given_back_is_taken_first() {
    let now = Instant::now();
    let mut schedule = Schedule::default();
    let tickets = queue(&mut schedule, now, 4);
    assert_eq!(places(&schedule, now, &tickets), [0, 100, 200, 300]);
    assert_eq!(schedule.release(now, tickets[2]), None);
    assert_eq!(schedule.book(now, WIDE, other(9), false), now + 200 * MS);
    assert_eq!(schedule.book(now, WIDE, other(10), false), now + 400 * MS);
}

/// A gap too narrow for a request's width is left for a narrower one.
#[tokio::test(start_paused = true)]
async fn a_gap_is_taken_only_by_a_request_that_fits() {
    let now = Instant::now();
    let mut schedule = Schedule::default();
    let tickets = queue(&mut schedule, now, 3);
    schedule.release(now, tickets[1]);
    let wide = schedule.book(now, 2 * WIDE, other(8), false);
    assert_eq!(wide, now + 300 * MS);
    let narrow = schedule.book(now, WIDE / 2, other(9), false);
    assert_eq!(narrow, now + 100 * MS);
}

/// A one-second gap serves ten requests 100 ms apart, front first, and the
/// eleventh goes after the last place; gaps side by side are one.
#[tokio::test(start_paused = true)]
async fn a_wide_gap_serves_several_requests_at_a_finer_spacing() {
    let now = Instant::now();
    let second = Duration::from_secs(1);
    let mut schedule = Schedule::default();
    for number in 0..4 {
        schedule.book(now, second, other(number), false);
    }
    schedule.release(now, other(2));
    schedule.release(now, other(1));
    assert_eq!(schedule.earliest(now, 2 * second, other(9)), now + second);
    let served: Vec<Instant> = (10..30)
        .map(|number| schedule.book(now, WIDE, other(number), false))
        .collect();
    let expected: Vec<Instant> = (0..20).map(|i| now + second + WIDE * i).collect();
    assert_eq!(served, expected);
    let after = schedule.book(now, WIDE, other(30), false);
    assert_eq!(after, now + 4 * second);
}

/// A place whose instant has come is spent when it is released, and goes
/// back when its request is known not to have gone.
#[tokio::test(start_paused = true)]
async fn a_place_that_has_come_is_spent_unless_withdrawn() {
    let start = Instant::now();
    let mut schedule = Schedule::default();
    let tickets = queue(&mut schedule, start, 2);
    let now = start + 10 * MS;
    let spent = schedule.release(now, tickets[0]).expect("its instant came");
    assert_eq!(spent.at, start);
    schedule.withdraw(tickets[1]);
    assert_eq!(schedule.earliest(now, WIDE, other(9)), start + 100 * MS);

    let mut schedule = Schedule::default();
    let tickets = queue(&mut schedule, start, 1);
    schedule.withdraw(tickets[0]);
    assert_eq!(schedule.earliest(now, WIDE, other(9)), now);
}

/// A unit's request takes the next place that hasn't begun; the ones
/// behind it move back by one, in their order, up to a gap.
#[tokio::test(start_paused = true)]
async fn a_units_request_moves_the_others_back_by_one() {
    let start = Instant::now();
    let mut schedule = Schedule::default();
    let tickets = queue(&mut schedule, start, 6);
    schedule.release(start, tickets[4]);
    let now = start + 50 * MS;
    let at = schedule.book(now, WIDE, ticket(Class::First, 6), false);
    assert_eq!(at, start + 100 * MS, "the one at 0 has begun");
    let left = [0, 1, 2, 3, 5].map(other);
    assert_eq!(
        places(&schedule, start, &left),
        [0, 200, 300, 400, 500],
        "the gap at 400 takes the move up"
    );
}

/// The order for a place: a later request of a unit, then a unit's first,
/// each class in the order it came, then the rest.
#[tokio::test(start_paused = true)]
async fn places_go_by_class_and_then_in_order() {
    let now = Instant::now();
    let mut schedule = Schedule::default();
    let others = queue(&mut schedule, now, 3);
    let tickets = [
        ticket(Class::First, 3),
        ticket(Class::Later, 4),
        ticket(Class::First, 5),
        ticket(Class::Later, 6),
    ];
    for ticket in tickets {
        schedule.book(now, WIDE, ticket, false);
    }
    // The first ordinary one has begun.
    assert_eq!(places(&schedule, now, &others), [0, 500, 600]);
    assert_eq!(places(&schedule, now, &tickets), [300, 100, 400, 200]);
}

/// An ordinary request that gave its place up books again with its ticket
/// and goes ahead of the ones that came after it, not of those before.
#[tokio::test(start_paused = true)]
async fn a_request_that_books_again_keeps_its_order() {
    let now = Instant::now();
    let mut schedule = Schedule::default();
    let tickets = queue(&mut schedule, now, 5);
    schedule.release(now, tickets[2]);
    // Someone takes the gap meanwhile.
    schedule.book(now, WIDE, other(5), false);
    schedule.book(now, WIDE, tickets[2], false);
    let all = [0, 1, 2, 5, 3, 4].map(other);
    assert_eq!(places(&schedule, now, &all), [0, 100, 200, 300, 400, 500]);
}

/// Places of different widths, as an overlay's end leaves them, keep them
/// when they move.
#[tokio::test(start_paused = true)]
async fn moved_places_keep_their_widths() {
    let now = Instant::now();
    let mut schedule = Schedule::default();
    schedule.book(now, WIDE, other(0), false);
    schedule.book(now, 3 * WIDE, other(1), false);
    schedule.book(now, WIDE / 2, other(2), false);
    schedule.book(now, WIDE, ticket(Class::Later, 3), false);
    let all = [0, 1, 2].map(other);
    assert_eq!(places(&schedule, now, &all), [0, 200, 500]);
    assert_eq!(schedule.earliest(now, WIDE, other(9)), now + 550 * MS);
}

/// Over long random runs of bookings, waits, sends and give-backs, with
/// mixed widths: no two places overlap, sent ones included; a place moves
/// only later, and not once it has begun; and in a class the ones that
/// booked once keep their order.
#[tokio::test(start_paused = true)]
async fn random_runs_keep_the_rate() {
    for seed in 1..=300u64 {
        let mut random = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut next = |below: u64| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random % below
        };
        let mut now = Instant::now();
        let mut schedule = Schedule::default();
        let mut went: Vec<(Instant, Instant)> = Vec::new();
        for number in 0..120 {
            let before = schedule.places.clone();
            match next(10) {
                0..=4 => {
                    let class = [Class::Other, Class::Other, Class::First, Class::Later];
                    let ticket = ticket(class[next(4) as usize], number);
                    let width = [WIDE, WIDE, WIDE, WIDE / 2, 3 * WIDE][next(5) as usize];
                    let at = schedule.book(now, width, ticket, false);
                    assert!(at >= now);
                    assert_eq!(schedule.places[schedule.position(ticket).unwrap()].at, at);
                }
                5..=7 => now += Duration::from_millis(next(250)),
                _ if before.is_empty() => {}
                _ => {
                    let ticket = before[next(before.len() as u64) as usize].ticket;
                    if schedule.due(now, ticket).is_some() {
                        assert_eq!(schedule.release(now, ticket), None);
                    } else if next(4) == 0 {
                        schedule.withdraw(ticket);
                    } else {
                        let place = schedule.spend(ticket).unwrap();
                        went.push((place.at, place.end));
                    }
                }
            }
            for place in &schedule.places {
                if let Some(old) = before.iter().find(|old| old.ticket == place.ticket) {
                    assert!(place.at >= old.at, "seed {seed}: moved earlier");
                    assert!(
                        old.at > now || place == old,
                        "seed {seed}: moved once begun"
                    );
                    assert_eq!(place.end - place.at, old.end - old.at);
                }
            }
            let order = |places: &[Place], other: &[Place], class| -> Vec<u64> {
                places
                    .iter()
                    .filter(|p| p.ticket.class == class)
                    .filter(|p| other.iter().any(|o| o.ticket == p.ticket))
                    .map(|p| p.ticket.number)
                    .collect()
            };
            for class in [Class::Later, Class::First, Class::Other] {
                assert_eq!(
                    order(&before, &schedule.places, class),
                    order(&schedule.places, &before, class),
                    "seed {seed}: a class changed its order"
                );
            }
            let mut all = went.clone();
            all.extend(schedule.places.iter().map(|p| (p.at, p.end)));
            all.sort();
            for pair in all.windows(2) {
                assert!(pair[0].1 <= pair[1].0, "seed {seed}: {pair:?} overlap");
            }
        }
    }
}
