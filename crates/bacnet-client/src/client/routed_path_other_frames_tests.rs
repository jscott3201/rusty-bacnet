//! The notes of the client's other frames on their own (#3244): which
//! refusals one puts in doubt and for how long, and the bound on them. The
//! client's own sends are in `routed_path_claim_tests`.

use tokio::time::{Duration, advance};

use super::*;

const WINDOW: Duration = Duration::from_secs(24);
const TICK: Duration = Duration::from_millis(1);
const A: [u8; 1] = [2];
const B: [u8; 1] = [9];

fn sent(others: &OtherFrames, router: Option<&[u8]>, dnet: u16) {
    drop(others.sending(router, dnet));
}

/// A frame through one router puts that router's refusals for that network
/// in doubt, for the window from the end of its send, and nothing else.
#[tokio::test(start_paused = true)]
async fn a_frame_counts_for_its_router_and_network_for_the_window() {
    let others = OtherFrames::new(8, WINDOW);
    assert!(!others.in_doubt(&A, 5), "with nothing sent");
    sent(&others, Some(&A), 5);
    assert!(others.in_doubt(&A, 5));
    assert!(!others.in_doubt(&B, 5), "another router");
    assert!(!others.in_doubt(&A, 6), "another network");
    advance(WINDOW - TICK).await;
    assert!(others.in_doubt(&A, 5));
    advance(TICK).await;
    assert!(!others.in_doubt(&A, 5), "after the window");
}

/// A frame broadcast on the link names no router, so it counts for all.
#[tokio::test(start_paused = true)]
async fn a_broadcast_frame_counts_for_every_router() {
    let others = OtherFrames::new(8, WINDOW);
    sent(&others, None, 5);
    assert!(others.in_doubt(&A, 5) && others.in_doubt(&B, 5));
    assert!(!others.in_doubt(&A, 6), "another network");
    advance(WINDOW).await;
    assert!(!others.in_doubt(&A, 5));
}

/// While a frame is being sent it counts however long that takes, and its
/// window starts as the last such send ends. An earlier send's end doesn't
/// shorten it.
#[tokio::test(start_paused = true)]
async fn a_frame_being_sent_counts_until_the_window_after_it() {
    let others = OtherFrames::new(8, WINDOW);
    let first = others.sending(Some(&A), 5);
    let second = others.sending(Some(&A), 5);
    drop(first);
    advance(3 * WINDOW).await;
    assert!(others.in_doubt(&A, 5), "the second is still going out");
    drop(second);
    assert_eq!(others.len(), 1);
    advance(WINDOW - TICK).await;
    assert!(others.in_doubt(&A, 5));
    advance(TICK).await;
    assert!(!others.in_doubt(&A, 5));
}

/// A refusal that may have been for one of these frames leaves the refused
/// request's own able to draw one, for a window of its own. One that was
/// the request's leaves nothing.
#[tokio::test(start_paused = true)]
async fn a_refusal_in_doubt_notes_the_refused_frame() {
    let others = OtherFrames::new(8, WINDOW);
    assert!(!others.may_have_drawn_it(&A, 5));
    assert_eq!(others.len(), 0, "noted with nothing in doubt");
    sent(&others, None, 5);
    advance(WINDOW - TICK).await;
    assert!(others.may_have_drawn_it(&A, 5));
    advance(TICK).await;
    assert!(others.in_doubt(&A, 5), "the refused request's frame");
    assert!(!others.in_doubt(&B, 5), "it went through the other router");
    advance(WINDOW - TICK).await;
    assert!(!others.in_doubt(&A, 5));
}

/// The table holds no more notes than its capacity. A further one takes the
/// place of the one whose send ended first, whose frames then count for
/// every path until their own window is over, and never longer.
#[tokio::test(start_paused = true)]
async fn a_full_table_forgets_no_frame_early() {
    let others = OtherFrames::new(2, WINDOW);
    sent(&others, Some(&A), 1);
    advance(Duration::from_secs(4)).await;
    sent(&others, Some(&A), 2);
    assert!(!others.in_doubt(&A, 7));
    advance(Duration::from_secs(4)).await;
    sent(&others, Some(&A), 3);
    assert_eq!(others.len(), 2);
    // Network 1's note went, so its frame counts everywhere.
    for (router, dnet) in [(A, 1), (A, 7), (B, 7)] {
        assert!(others.in_doubt(&router, dnet), "{router:?}, {dnet}");
    }
    // Its window is over 24 s after it, the others' 4 and 8 s later.
    advance(WINDOW - Duration::from_secs(8)).await;
    assert!(!others.in_doubt(&A, 1) && !others.in_doubt(&B, 7));
    assert!(others.in_doubt(&A, 2) && others.in_doubt(&A, 3));
    advance(Duration::from_secs(4)).await;
    assert!(!others.in_doubt(&A, 2) && others.in_doubt(&A, 3));
}

/// A note with a send under way keeps its place. When every note has one, a
/// further frame counts for every path, while it is sent and for its window.
#[tokio::test(start_paused = true)]
async fn a_send_under_way_keeps_its_note() {
    let others = OtherFrames::new(2, WINDOW);
    let first = others.sending(Some(&A), 1);
    sent(&others, Some(&A), 2);
    advance(TICK).await;
    let third = others.sending(Some(&A), 3);
    assert_eq!(others.len(), 2);
    advance(WINDOW).await;
    assert!(others.in_doubt(&A, 1) && others.in_doubt(&A, 3));
    assert!(!others.in_doubt(&A, 2) && !others.in_doubt(&A, 7));

    let fourth = others.sending(None, 4);
    assert_eq!(others.len(), 2);
    assert!(others.in_doubt(&B, 7), "it has no note of its own");
    drop(fourth);
    advance(WINDOW - TICK).await;
    assert!(others.in_doubt(&B, 7));
    advance(TICK).await;
    assert!(!others.in_doubt(&B, 7));
    drop((first, third));
    assert!(others.in_doubt(&A, 1) && others.in_doubt(&A, 3));
    assert!(!others.in_doubt(&B, 7));
}
