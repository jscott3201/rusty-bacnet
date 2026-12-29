//! What a device's answers and silences teach of the request sizes it
//! takes (#3188).

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::{Learnt, REMEMBERED_FOR, Sizes, Tester};

/// The misses of batches of these sizes, one after another, and the limit
/// each leaves.
fn misses(sizes: &mut Sizes, batches: &[usize]) -> Vec<Option<usize>> {
    let missed = batches
        .iter()
        .map(|size| sizes.missed((*size, 0), Instant::now(), Instant::now()));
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

/// Losses told late count in the order they were lost, with what the device
/// answered between them: a last ask of a few properties, told first, neither
/// has a size count as never answered, nor hides that two in a row were lost.
#[tokio::test(start_paused = true)]
async fn losses_told_late_count_in_their_order() {
    let from = Instant::now();
    let told = |sizes: &mut Sizes, size, second| {
        let at = from + Duration::from_secs(second);
        sizes.missed((size, 0), at, from + Duration::from_secs(9))
    };
    let mut sizes = Sizes::default();
    misses(&mut sizes, &[32, 32]);
    sizes.answered(16);
    assert_eq!(told(&mut sizes, 2, 2), None);
    assert_eq!(told(&mut sizes, 16, 1), None, "it answered 16 before");
    assert_eq!(limit(&sizes), Some(16));
    assert_eq!(told(&mut sizes, 16, 3), Some(8), "the next as large");

    let mut sizes = Sizes::default();
    sizes.answered(2);
    let found = [(2, 3), (16, 1), (16, 2)].map(|(size, at)| told(&mut sizes, size, at));
    assert_eq!(found, [None, None, Some(8)], "and not 1: it answered 2");
    // The last still is the first of its size.
    assert_eq!(told(&mut sizes, 2, 4), Some(1));

    // One lost later, but above the limit the two make, is no news.
    let mut sizes = Sizes::default();
    let found = [(20, 3), (30, 1), (30, 2)].map(|(size, at)| told(&mut sizes, size, at));
    assert_eq!(found, [None, None, Some(15)]);
}

/// An answer ends the misses of its size and below, and no larger one: that
/// still is the first of two in a row.
#[tokio::test(start_paused = true)]
async fn an_answer_leaves_the_larger_misses() {
    let mut sizes = Sizes::default();
    assert_eq!(misses(&mut sizes, &[32, 2]), [None, None]);
    sizes.answered(2);
    assert_eq!(misses(&mut sizes, &[32]), [Some(16)]);
}

/// What the device answered between a loss and its being told is known of the
/// limit that makes: a size answered so takes two losses, not one.
#[tokio::test(start_paused = true)]
async fn what_was_answered_since_a_loss_counts_under_its_limit() {
    for (since, next) in [(10, None), (0, Some(5))] {
        let mut sizes = Sizes::default();
        let now = Instant::now();
        assert_eq!(sizes.missed((30, since), now, now), None);
        assert_eq!(sizes.missed((30, since), now, now), Some(15));
        assert_eq!(sizes.missed((10, 0), now, now), next);
    }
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
