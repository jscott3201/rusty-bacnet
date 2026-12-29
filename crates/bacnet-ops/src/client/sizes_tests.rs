//! What a device's answers and silences teach of the request sizes it
//! takes (#3188).

use std::sync::Arc;

use tokio::time::Instant;

use super::{Learnt, REMEMBERED_FOR, Sizes, Tester};

/// The misses of batches of these sizes, one after another, and the limit
/// each leaves.
fn misses(sizes: &mut Sizes, batches: &[usize]) -> Vec<Option<usize>> {
    let missed = batches
        .iter()
        .map(|size| sizes.missed(*size, Instant::now(), Instant::now()));
    missed.collect()
}

fn limit(sizes: &Sizes) -> Option<usize> {
    sizes.silent.as_ref().map(|learnt| learnt.limit)
}

/// The first miss changes nothing, and neither does another after a batch
/// as large was answered; two in a row make half the limit.
#[tokio::test(start_paused = true)]
async fn two_misses_in_a_row_make_a_limit() {
    let mut sizes = Sizes::default();
    assert_eq!(misses(&mut sizes, &[32]), [None]);
    sizes.answered(32);
    assert_eq!(misses(&mut sizes, &[32]), [None], "answered in between");
    // A smaller batch answered says nothing of this one.
    sizes.answered(31);
    assert_eq!(misses(&mut sizes, &[32]), [Some(16)]);
    assert_eq!(limit(&sizes), Some(16));
}

/// A miss of a smaller batch is the first of its size, and one of a larger
/// batch the second of the smaller's.
#[tokio::test(start_paused = true)]
async fn a_miss_counts_for_its_size_and_up() {
    let mut sizes = Sizes::default();
    assert_eq!(misses(&mut sizes, &[32, 10, 30]), [None, None, Some(15)]);
}

/// While the limit is found each size needs one miss, so the largest batch
/// takes six to find that only one property at a time passes; a size
/// answered since needs two again.
#[tokio::test(start_paused = true)]
async fn a_size_never_answered_needs_one_miss() {
    let mut sizes = Sizes::default();
    let found = misses(&mut sizes, &[32, 32, 16, 8, 4, 2]);
    let halves = [Some(16), Some(8), Some(4), Some(2), Some(1)];
    assert_eq!(found[0], None);
    assert_eq!(found[1..], halves);

    let mut sizes = Sizes::default();
    sizes.answered(32);
    misses(&mut sizes, &[32, 32]);
    sizes.answered(16);
    assert_eq!(misses(&mut sizes, &[16]), [None], "it answered 16 since");
    sizes.answered(16);
    assert_eq!(misses(&mut sizes, &[16, 16]), [None, Some(8)]);
    assert_eq!(misses(&mut sizes, &[8]), [Some(4)], "and never 8");
}

/// What the table's changes leave: another device's instance ends it all,
/// a lost row only what was refused, and a first instance none of it.
#[tokio::test(start_paused = true)]
async fn a_limit_from_silence_outlives_a_lost_row() {
    let mut sizes = Sizes::default();
    misses(&mut sizes, &[8, 8]);
    sizes.refused = Some(14);
    assert!(sizes.changed(Some(7)), "the first word of its instance");
    assert!(sizes.changed(None), "its row is lost");
    assert_eq!((sizes.refused, limit(&sizes)), (None, Some(4)));
    assert!(sizes.changed(Some(7)), "the same device again");
    assert_eq!(limit(&sizes), Some(4));
    assert!(!sizes.changed(Some(8)), "another device");

    let mut sizes = Sizes {
        refused: Some(14),
        ..Sizes::default()
    };
    assert!(!sizes.changed(None), "nothing is left to keep");
}

/// When a limit from silence is tested, and by whom.
#[tokio::test(start_paused = true)]
async fn a_limit_from_silence_is_due_its_test_after_an_hour() {
    let mut sizes = Sizes::default();
    let from = Instant::now();
    misses(&mut sizes, &[8, 8]);
    let learnt = sizes.silent.unwrap();
    let (own, other) = (Tester::default(), Tester::default());
    let hour = |hours: u32| from + REMEMBERED_FOR * hours;
    // Nobody's: anyone's.
    assert_eq!(learnt.due(&other), hour(1));
    let learnt = Learnt {
        of: Arc::downgrade(&own),
        ..learnt
    };
    // Another hub tests it when the one whose miss it was doesn't.
    assert_eq!((learnt.due(&own), learnt.due(&other)), (hour(1), hour(2)));
    drop(own);
    assert_eq!(learnt.due(&other), hour(1));
}
