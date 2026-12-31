//! A read of the time alone that finds no Device object of the instance asked
//! (#3343): of a device that denies its own, or of an instance that the
//! discovery table names and that isn't the device's.

use bacnet_types::enums::{AbortReason, ErrorClass, ErrorCode};

use super::super::bench::Timed;
use super::calls::read_again;
use super::cues::{alone, are_about};
use super::*;
use crate::device::test_bus::failure::Failure;

const HOUR: u64 = 3600;

/// The device names itself, and denies that instance when it is asked for the
/// time alone. The polls go without the time, as the device refuses it there, or
/// fits it in none. So it is asked alone, and once an hour.
#[tokio::test(start_paused = true)]
async fn a_device_that_denies_its_own_instance_is_asked_once_an_hour() {
    let too_large = Timed::Fails(Failure::Abort(AbortReason::BUFFER_OVERFLOW));
    for (timed, first) in [(Timed::Takes, HOUR + 10), (too_large, 10)] {
        for cues in [false, true] {
            let unit = Unit::new(N).with(|unit| {
                (unit.steady, unit.timed) = (true, timed);
                unit.time_alone = Timed::Fails(Failure::UNKNOWN_OBJECT);
            });
            let bench = Bench::start(vec![unit], Some(N), polls()).await;
            let from = Instant::now();
            let mut told = Told::new(&bench, By::Address, 2);
            for _ in 0..30 {
                told.after(360).await;
                if cues {
                    bench.announce(N);
                }
            }
            let hourly = [first, first + HOUR, first + 2 * HOUR];
            let within = hourly.into_iter().filter(|at| *at < 3 * HOUR);
            let what = format!("{timed:?}, cues: {cues}");
            are_about(&alone(&bench, from), &within.collect::<Vec<_>>(), &what);
            drop(told);
            bench.stop().await;
        }
    }
}

/// The table names another device's instance for one that doesn't say which it
/// is. That instance is asked for the time at the pace of the cues, one each 30
/// s here: once a lifetime of five minutes in the end. A lost poll that asked for
/// the time as well doesn't change that when its hour is over.
#[tokio::test(start_paused = true)]
async fn an_instance_that_is_not_there_is_read_at_the_pace_of_the_cues() {
    let unit = booted(1).with(|unit| (unit.unnamed, unit.steady) = (true, true));
    let bench = Bench::start(vec![unit], Some(OTHER), polls()).await;
    let from = Instant::now();
    // The second that asks for it: the question goes again after an hour.
    let mut asked = 0;
    bench.meets(move |world, asks| {
        asked += u32::from(world.timed && !asks.is_time());
        !(world.timed && !asks.is_time() && asked == 2)
    });
    let mut told = Told::new(&bench, By::Address, 2);
    for _ in 0..4 * HOUR / 30 {
        read_again(&told);
        told.after(30).await;
    }
    let lost = bench.sent(from).iter().filter(|went| went.lost).count();
    assert_eq!(lost, 1, "the poll with the question");
    let reads = alone(&bench, from);
    let of = |hour| reads.iter().filter(|at| *at / HOUR == hour).count();
    let hours = [0, 1, 2, 3].map(of);
    assert!(hours[1..].iter().all(|reads| *reads <= 12), "{hours:?}");
    drop(told);
    bench.stop().await;
}

/// The same table, and the time is left out after two losses. So the hourly read
/// asks for the other's, and is told that there is no such device, or no such
/// property. Two minutes later the device says which it is. Its own time is read
/// with the next cue, and not an hour later, and the restarts after that are
/// told.
#[tokio::test(start_paused = true)]
async fn the_right_instance_does_not_wait_for_the_hour_of_a_wrong_one() {
    let no_property = Failure::Error(ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY);
    for no in [Failure::UNKNOWN_OBJECT, no_property] {
        let unit = booted(1).with(|unit| {
            (unit.unnamed, unit.steady) = (true, true);
            unit.time_alone = Timed::Fails(no);
        });
        let bench = Bench::start(vec![unit], Some(OTHER), polls()).await;
        let from = Instant::now();
        let mut left = 2;
        bench.meets(move |world, asks| {
            let lost = left > 0 && (world.timed || asks.is_time());
            left -= i32::from(lost);
            !lost
        });
        let mut told = Told::new(&bench, By::Address, 2);
        told.after(HOUR + 180).await;
        are_about(&alone(&bench, from), &[10, 71, HOUR + 71], "the other's");
        bench.world(|world| world.unit(N).time_alone = Timed::Takes);
        bench.announce(N);
        told.after(60).await;
        for count in 0..=2 {
            bench.world(restart);
            bench.announce(N);
            told.after(30).await;
            told.all_told(2, count);
            told.after(570).await;
        }
        drop(told);
        bench.stop().await;
    }
}

/// The instance is the right one, and another device is at the address for the
/// first reading only. Neither says which it is. The next announcement has the
/// time read all the same, and the restart after it is told.
#[tokio::test(start_paused = true)]
async fn a_device_that_was_away_for_the_first_reading_is_read_for_a_cue() {
    let units = [booted(1), Unit::new(OTHER)]
        .map(|unit| unit.with(|unit| (unit.unnamed, unit.steady) = (true, true)));
    let bench = Bench::start(units.to_vec(), Some(N), polls()).await;
    let from = Instant::now();
    let mut away = true;
    bench.meets(move |world, asks| {
        if asks.is_time() && std::mem::take(&mut away) {
            world.put(Some(OTHER));
        }
        true
    });
    let mut told = Told::new(&bench, By::Address, 2);
    told.after(15).await;
    are_about(&alone(&bench, from), &[10], "the other's answer");
    bench.world(|world| world.put(Some(N)));
    told.after(60).await;
    for count in 0..=1 {
        bench.world(restart);
        bench.announce(N);
        told.after(12).await;
        told.all_told(2, count);
        told.after(300).await;
    }
    drop(told);
    bench.stop().await;
}

/// "No such Device object" is an answer, and ends a row of losses as "no such
/// property" does. The table is wrong, the first read is lost, and the next has
/// that answer. The device says which it is, and the first read of its own time
/// is lost too. That is one loss, which has it read again after the wait, and
/// not the second in a row, which would leave the time out for an hour: each of
/// the three restarts it announces then is told.
#[tokio::test(start_paused = true)]
async fn an_instance_that_is_not_there_ends_a_row_of_losses() {
    let no_property = Failure::Error(ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY);
    for no in [Failure::UNKNOWN_OBJECT, no_property] {
        let unit = booted(1).with(|unit| {
            (unit.unnamed, unit.steady) = (true, true);
            unit.time_alone = Timed::Fails(no);
        });
        let bench = Bench::start(vec![unit], Some(OTHER), polls()).await;
        let from = Instant::now();
        let lose_next = |bench: &Bench| {
            let mut lose = true;
            bench.meets(move |_, asks| !(asks.is_time() && std::mem::take(&mut lose)));
        };
        lose_next(&bench);
        let mut told = Told::new(&bench, By::Address, 2);
        told.after(600).await;
        are_about(&alone(&bench, from), &[10, 71], "the other's");
        bench.world(|world| world.unit(N).time_alone = Timed::Takes);
        bench.announce(N);
        told.after(100).await;
        lose_next(&bench);
        bench.announce(N);
        told.after(300).await;
        let lost = bench.sent(from).iter().filter(|went| went.lost).count();
        assert_eq!(lost, 2, "a read of each instance");
        // The first within the wait that the lost read left, the others at once.
        for (count, within) in [(1, 300), (2, 12), (3, 12)] {
            bench.world(restart);
            bench.announce(N);
            told.after(within).await;
            told.all_told(2, count);
            told.after(600 - within).await;
        }
        drop(told);
        bench.stop().await;
    }
}
