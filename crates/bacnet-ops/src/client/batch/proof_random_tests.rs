//! Reads with a proof (#3234) over a link that loses and refuses requests at
//! random while another device takes the address once, before any request.
//! The judge knows only which device answered each: no value of the other's
//! is ever given, no request for rows goes without the proof, and every row
//! that isn't given is named, or the read says why it ended.

use std::cell::RefCell;

use bacnet_types::enums::{AbortReason, ErrorClass, RejectReason};

use super::super::Room;
use super::super::isolate::{self, Probes, Way};
use super::tests::Went::Bare;
use super::tests::{FOREIGN, Link, UNITS, another, proof, real, rows, went};
use super::*;
use crate::client::read_many_tests::{Script, scripted};
use crate::client::tests::{lab_at, lab_on, stop};
use crate::client::tries::{Attempts, Tries};

/// What the link does.
struct World {
    seed: u64,
    /// The requests so far, and the one from which on the other device is
    /// there, or no longer.
    at: usize,
    swap: usize,
    other_first: bool,
    /// How many requests of 100 are lost or refused.
    noise: u64,
}

thread_local! {
    static WORLD: RefCell<Option<World>> = const { RefCell::new(None) };
}

fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn below(seed: &mut u64, most: usize) -> usize {
    usize::try_from(next(seed) % most as u64).unwrap()
}

const LINK: Link = |inner| {
    scripted(inner, |service, _, data| {
        WORLD.with_borrow_mut(|world| {
            let world = world.as_mut().expect("set before a request goes");
            let other = (world.at >= world.swap) != world.other_first;
            world.at += 1;
            if next(&mut world.seed) % 100 < world.noise {
                return match below(&mut world.seed, 7) {
                    0..=2 => Script::Silent,
                    3 => Script::Abort(AbortReason::BUFFER_OVERFLOW),
                    4 => Script::Abort(AbortReason::OTHER),
                    5 => Script::Reject(RejectReason::UNRECOGNIZED_SERVICE),
                    _ => Script::Error(ErrorClass::DEVICE, ErrorCode::OTHER),
                };
            }
            match other {
                true => another(service, data),
                false => Script::Forward,
            }
        })
    })
};

/// One read of the case `case`: how many rows it gave, and whether another
/// device ended it.
async fn judged(case: u64) -> (usize, bool) {
    let mut seed = case.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut all = rows(1 + below(&mut seed, 20));
    for row in &mut all {
        if below(&mut seed, 3) == 0 {
            row.wanted.push((UNITS, None));
            row.one_by_one = 2;
        }
    }
    WORLD.set(Some(World {
        swap: below(&mut seed, 24),
        other_first: below(&mut seed, 6) == 0,
        noise: [0, 10, 30, 60][below(&mut seed, 4)],
        at: 0,
        seed: next(&mut seed) | 1,
    }));
    let (client, server) = lab_on(LINK).await;
    let (tries, at) = (Tries::default(), lab_at());
    let way = Way::to(client.low_level(), client.limits(), &at, &tries).await;
    let way = way.unwrap().proving(proof());
    let probes = Probes::of_the_proof(1 + below(&mut seed, 3), false, tries.clone());
    let room = Room {
        batch: [32, 4, 1][below(&mut seed, 3)],
        row: [usize::MAX, 1, 0][below(&mut seed, 3)],
    };
    let kind = below(&mut seed, 4);
    let (read, found) = match kind {
        0 => (
            way.each(&all, room, (true, Attempts::Budget)).await.ok(),
            None,
        ),
        1 => {
            all.truncate(1);
            let read = isolate::row(&way, &all[0], case.is_multiple_of(2), &probes).await;
            (Some(read.read), read.found)
        }
        _ => {
            let rpm = below(&mut seed, 3) != 0;
            match isolate::read(&way, room, &all, rpm, &probes).await {
                Ok(read) => (Some(read.read), read.found),
                Err(_) => (None, None),
            }
        }
    };
    let sent = went(&client);
    drop(way);
    stop(client, server).await;
    assert!(!sent.iter().any(|went| matches!(went, Bare(_))), "{case}");
    let Some(read) = read else {
        return (0, false);
    };
    let foreign = Ok(Bytes::from(real(FOREIGN)));
    for (key, values) in &read.rows {
        let own = |values: &Vec<_>| values.iter().all(|(_, value)| *value != foreign);
        assert!(
            values.as_ref().map_or(true, own),
            "case {case}: row {key} is another device's; sent {sent:?}"
        );
    }
    // A row asked alone ends silent by its probes, which say so themselves.
    if kind != 1 && read.unproven.is_none() && read.stopped.is_none() {
        let given = |key: &usize| read.rows.iter().any(|(row, _)| row == key);
        let found = found.as_ref();
        let named = |key: &usize| {
            found.is_some_and(|found| found.silent.contains(key) || found.unasked.contains(key))
        };
        let unnamed = all.iter().map(|row| row.key);
        let unnamed: Vec<_> = unnamed.filter(|key| !given(key) && !named(key)).collect();
        assert!(unnamed.is_empty(), "case {case}: {unnamed:?}, {sent:?}");
    }
    let refuted = read.unproven == Some(Unproven::Refuted);
    (read.rows.len(), refuted)
}

#[tokio::test(start_paused = true)]
async fn no_value_of_another_device_at_random() {
    let (mut given, mut refuted) = (0, 0);
    for case in 1..=1_500 {
        let (rows, another) = judged(case).await;
        given += rows;
        refuted += usize::from(another);
    }
    // The judge had something to judge.
    assert!(given > 1_500 && refuted > 300, "{given}, {refuted}");
}
