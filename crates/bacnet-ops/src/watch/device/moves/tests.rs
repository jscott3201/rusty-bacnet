//! The move cues' parts on a scheduler built bare beside the lab's hub: a
//! queued read or ask whose points went sends nothing, the two-claimant
//! warning is kept per instance and address within a bound, and only a
//! timeout is the old address's silence.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use bacnet_npdu::{Mac, RejectMessageReason};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::error::{Error, NetworkReject};

use super::super::super::hub::{Phase, WatchOptions};
use super::super::super::jobs::Answer;
use super::super::super::name_refusal_tests::following;
use super::super::super::shared::{DeviceSlot, Running, Shared};
use super::super::super::test_lab::{ELSEWHERE, LAB, Lab, READ_PROPERTY, lab_at};
use super::super::super::{PointOptions, Why};
use super::super::slots::Lingering;
use super::super::{Device, Mode, Op, Row};
use super::{Cue, Moves, WARNED, give_up};
use crate::device::DeviceAddress;
use crate::device::confirm::left_silence;

/// A scheduler at the lab device's address with no points.
fn bare(lab: &Lab) -> Device<TestTransport> {
    Device {
        inner: Arc::clone(&lab.hub.inner),
        address: lab_at(),
        slot: Arc::new(DeviceSlot::new()),
        locating: BTreeSet::new(),
        ids: Default::default(),
        moves: Moves::default(),
        rows: BTreeMap::new(),
        ops: VecDeque::new(),
        line: Default::default(),
        schedule: Default::default(),
        checking: None,
        lingering: Lingering::new(Duration::from_secs(300), BTreeMap::new()),
        splits: Default::default(),
    }
}

fn elsewhere(station: u8) -> DeviceAddress {
    DeviceAddress::local(&[station]).unwrap()
}

fn cue(to: &DeviceAddress) -> Option<Cue> {
    Some(Cue {
        instance: LAB,
        to: to.clone(),
        looked: false,
    })
}

/// A read at the new address, or an ask at the old one, queued while its
/// points went (their watches dropped): launched, it sends nothing.
#[tokio::test(start_paused = true)]
async fn a_queued_read_or_ask_whose_points_went_sends_nothing() {
    let lab = Lab::start(WatchOptions::default()).await;
    let mut device = bare(&lab);
    let to = elsewhere(ELSEWHERE);
    let from = tokio::time::Instant::now();
    device.moves.reading = cue(&to);
    device.ops.push_back(Op::Arrived(LAB, to.clone()));
    assert!(device.launch().is_none(), "no read at the new address");
    assert!(device.moves.reading.is_none());
    device.moves.asking = cue(&to);
    device.ops.push_back(Op::Left(LAB));
    assert!(device.launch().is_none(), "no ask at the old address");
    assert!(device.moves.asking.is_none());
    assert!(device.ops.is_empty());
    assert_eq!(lab.sent(READ_PROPERTY, from), 0);
    drop(device);
    lab.stop().await;
}

/// Two claimants are logged as a warning once a lifetime for each instance
/// and other address: another address within the lifetime is warned of
/// too, and no more than [`WARNED`] are remembered.
#[tokio::test(start_paused = true)]
async fn two_claimants_are_warned_of_per_address_within_a_bound() {
    let lab = Lab::start(WatchOptions::default()).await;
    let mut device = bare(&lab);
    device.claimants(LAB, &elsewhere(9));
    let first = device.moves.warned[&(LAB, elsewhere(9))];
    tokio::time::sleep(Duration::from_secs(10)).await;
    device.claimants(LAB, &elsewhere(9));
    assert_eq!(
        device.moves.warned[&(LAB, elsewhere(9))],
        first,
        "not again"
    );
    device.claimants(LAB, &elsewhere(10));
    assert_eq!(device.moves.warned.len(), 2, "another address is warned of");
    for station in 11..40 {
        device.claimants(LAB, &elsewhere(station));
    }
    assert_eq!(device.moves.warned.len(), WARNED);
    tokio::time::sleep(Duration::from_secs(301)).await;
    device.claimants(LAB, &elsewhere(9));
    assert!(
        device.moves.warned[&(LAB, elsewhere(9))] > first,
        "again a lifetime on"
    );
    assert_eq!(device.moves.warned.len(), 1, "the old ones lapsed");
    drop(device);
    lab.stop().await;
}

/// Asked whether the device left, only a timeout is its silence: a
/// router's reject, which anyone on a routed path can send, and the link
/// failing the send say nothing.
#[test]
fn only_a_timeout_is_the_old_addresss_silence() {
    let timeout = Error::Timeout(Duration::from_secs(3));
    assert_eq!(left_silence(&timeout), Some(Answer::Silent));
    let reject = NetworkReject::new(
        Mac::from_array([5]),
        None,
        9,
        RejectMessageReason::from_raw(1),
    );
    let rejected = Error::NetworkRejected(Box::new(reject));
    assert_eq!(left_silence(&rejected), Some(Answer::Failed));
    let link = Error::Transport(std::io::ErrorKind::BrokenPipe.into());
    assert_eq!(left_silence(&link), Some(Answer::Failed));
}

/// A point given up says nothing of whether its address answers, whatever
/// it was given up for. One still watched that is unreachable does, but for
/// a silent object; so does the device's own silence.
#[tokio::test(start_paused = true)]
async fn only_a_point_still_watched_makes_its_address_a_failing_one() {
    let lab = Lab::start(WatchOptions::default()).await;
    let mut device = bare(&lab);
    let seq = AtomicU64::new(0);
    let shared = |n| {
        let point = (following(n), PointOptions::default());
        Arc::new(Shared::new(point, (n, 0), 4, lab_at()))
    };
    for (process, mode) in [(1, Mode::Polled), (2, Mode::Waiting)] {
        let row = Row {
            shared: shared(process),
            running: Running::new(&device.inner.registry),
            mode,
            target: None,
            removing: false,
            moved: None,
            unsaid: false,
            resubscribe: None,
            capped: false,
            checked: None,
            suspected: None,
            silenced: None,
            alone: Default::default(),
        };
        let state = |state| row.shared.set_state(&seq, None, state, None);
        state(Phase::Live);
        device.rows.insert(process, row);
        assert!(!device.failing(), "{process}");
        let row = device.rows.get_mut(&process).unwrap();
        row.shared.set_state(&seq, None, Phase::Unreachable, None);
        assert!(device.failing(), "{process}");
        let (watched, found) = (LAB, LAB + 1);
        for why in [Why::Unconfirmed, Why::Replaced { watched, found }] {
            let row = device.rows.get_mut(&process).unwrap();
            let why = (why, "given up".to_string());
            give_up(row, why, &seq, LAB, &mut device.lingering);
            assert_eq!(row.shared.snapshot().state, Phase::Unreachable);
            assert!(!device.failing(), "{process}");
        }
    }
    drop(device);
    lab.stop().await;
}
