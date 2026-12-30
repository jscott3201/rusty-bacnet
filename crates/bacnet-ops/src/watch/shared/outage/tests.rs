//! A subscribed point cut off, on an entry built bare: what its first read
//! since leaves of what a notification or a claim did meanwhile.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

use bacnet_encoding::primitives::encode_app_real;
use bacnet_types::enums::PropertyIdentifier;
use bytes::{Bytes, BytesMut};
use tokio::time::Instant;

use super::super::Shared;
use super::super::check::{Checks, Verdict};
use crate::client::batch::when;
use crate::format::RawRow;
use crate::watch::hub::{Phase, Source};
use crate::watch::test_lab::{ai, lab_at, object};
use crate::watch::{PointOptions, Why};

const PV: PropertyIdentifier = PropertyIdentifier::PRESENT_VALUE;
const NAME: PropertyIdentifier = PropertyIdentifier::OBJECT_NAME;
static SEQ: AtomicU64 = AtomicU64::new(0);

fn real(value: f32) -> Bytes {
    let mut buf = BytesMut::new();
    encode_app_real(&mut buf, value);
    buf.freeze()
}

fn value(value: f32) -> Vec<RawRow> {
    vec![(PV, Ok(real(value)))]
}

/// AI 1, subscribed, its first read giving 10.0.
fn subscribed() -> Shared {
    let point = (object(ai(1)), PointOptions::default());
    let shared = Shared::new(point, (1, 0), 4, lab_at());
    shared.read(&SEQ, value(10.0), false, Some(Instant::now()), when());
    shared.set_state(&SEQ, Some(Source::Cov), Phase::Live, None);
    shared
}

/// The point after its device turned silent.
fn cut() -> Shared {
    let shared = subscribed();
    shared.cut(&SEQ, "silent");
    let snapshot = shared.snapshot();
    assert_eq!(snapshot.state, Phase::Unreachable);
    assert_eq!(snapshot.source, Some(Source::Cov));
    assert_eq!(snapshot.why, Some(Why::NoAnswer("silent".into())));
    assert_eq!(snapshot.note.as_deref(), Some("silent"));
    assert!(shared.cut_off());
    shared
}

async fn later() -> Instant {
    tokio::time::sleep(Duration::from_secs(1)).await;
    Instant::now()
}

/// The first read since makes the point live by its value, which later
/// checks are judged by: the change it missed is no silence of its
/// subscription, and one missed after it is.
#[tokio::test(start_paused = true)]
async fn a_change_missed_while_cut_off_is_not_held_against_the_subscription() {
    let shared = cut();
    let asked = later().await;
    shared.back(&SEQ, value(42.0), asked, when());
    let snapshot = shared.snapshot();
    assert_eq!((snapshot.state, snapshot.why), (Phase::Live, None));
    assert_eq!((snapshot.note, snapshot.checks), (None, 1));
    assert_eq!(snapshot.rows, value(42.0));
    let asked = later().await;
    assert_eq!(
        shared.check(&SEQ, Some(value(42.0)), (Checks::Due, asked), when()),
        Verdict::Agrees
    );
    assert_eq!(
        shared.check(&SEQ, Some(value(50.0)), (Checks::Due, asked), when()),
        Verdict::Suspect
    );
}

/// What a notification set after the read was asked stays, and a read that
/// ends once the point is live by a notification changes nothing.
#[tokio::test(start_paused = true)]
async fn a_newer_notification_outlasts_the_read() {
    let shared = cut();
    let asked = later().await;
    let notified = later().await;
    shared.lock().notified.insert(PV, notified);
    let name = Bytes::from_static(b"name");
    let read = vec![(PV, Ok(real(42.0))), (NAME, Ok(name.clone()))];
    shared.back(&SEQ, read, asked, when());
    let rows = shared.snapshot().rows;
    assert_eq!(rows, [(PV, Ok(real(10.0))), (NAME, Ok(name))]);

    let shared = cut();
    assert!(shared.lock().restored());
    assert!(!shared.lock().restored(), "once");
    let before = shared.snapshot().seq;
    shared.back(&SEQ, value(42.0), asked, when());
    assert_eq!(shared.snapshot().rows, value(10.0));
    assert_eq!(shared.snapshot().seq, before);
}

/// A read that takes long brings values older than those a notification gave
/// meanwhile: the point is as old as the newest of them, by either clock.
#[tokio::test(start_paused = true)]
async fn a_late_read_makes_the_point_no_older() {
    for cut_off in [false, true] {
        let shared = if cut_off { cut() } else { subscribed() };
        let asked = Instant::now();
        let came = when();
        let at = later().await;
        let time = came.1 + Duration::from_secs(1);
        shared.lock().updated((at, time));
        let read = |came| match cut_off {
            true => shared.back(&SEQ, value(42.0), asked, came),
            false => shared.read(&SEQ, value(42.0), true, None, came),
        };
        read(came);
        let updated = |shared: &Shared| (shared.snapshot().updated, shared.lock().wall);
        assert_eq!(updated(&shared), (Some(at), Some(time)), "{cut_off}");
        assert_eq!(shared.snapshot().rows, value(42.0));
        if !cut_off {
            let newer = (at + Duration::from_secs(1), time + Duration::from_secs(1));
            read(newer);
            assert_eq!(updated(&shared), (Some(newer.0), Some(newer.1)));
        }
    }
}

/// A read whose answer left the value out makes the point live as well, as
/// the device answered, and counts as a failed check.
#[tokio::test(start_paused = true)]
async fn an_answer_without_the_value_counts_as_a_failed_check() {
    let shared = cut();
    let read = shared.snapshot().updated;
    shared.back(&SEQ, Vec::new(), later().await, when());
    let snapshot = shared.snapshot();
    assert_eq!(snapshot.state, Phase::Live);
    assert_eq!((snapshot.checks, snapshot.check_failures), (0, 1));
    assert_eq!((snapshot.rows, snapshot.updated), (value(10.0), read));
}

/// While another device claims the address, the point's note is the
/// claim's; when that is settled, a point live again has none.
#[tokio::test(start_paused = true)]
async fn a_claims_note_stays_while_the_point_comes_back() {
    let shared = cut();
    shared.doubt(&SEQ, "claimed".into());
    shared.back(&SEQ, value(42.0), later().await, when());
    assert_eq!(shared.snapshot().note.as_deref(), Some("claimed"));
    shared.undoubt(&SEQ);
    assert_eq!(shared.snapshot().note, None);
}

/// One cut off under such a claim shows the claim's note as well, and then
/// why it is unreachable; or, live again before that is settled, none.
#[tokio::test(start_paused = true)]
async fn a_point_cut_off_under_a_claim_keeps_its_own_note() {
    let own = |shared: &Shared| {
        assert_eq!(shared.snapshot().note.as_deref(), Some("claimed"));
        shared.undoubt(&SEQ);
        shared.snapshot().note
    };
    let cut = || {
        let shared = subscribed();
        shared.doubt(&SEQ, "claimed".into());
        shared.cut(&SEQ, "silent");
        shared
    };
    assert_eq!(own(&cut()).as_deref(), Some("silent"));

    let shared = cut();
    shared.still_cut_off(&SEQ, "alone".into());
    assert_eq!(own(&shared).as_deref(), Some("alone"));

    let shared = cut();
    shared.back(&SEQ, value(42.0), later().await, when());
    assert_eq!(own(&shared), None);
}

/// A state set under such a claim leaves the claim's note as well, and what
/// it says is the point's own from then on: nothing said before comes back.
/// Of a watch that ends, the last note is shown at once, as no claim for it
/// is settled any more.
#[tokio::test(start_paused = true)]
async fn a_state_set_under_a_claim_is_the_points_own_note() {
    let claimed = || {
        let shared = cut();
        shared.doubt(&SEQ, "claimed".into());
        shared
    };
    let note = |shared: &Shared| shared.snapshot().note;
    let shared = claimed();
    shared.set_state(&SEQ, Some(Source::Cov), Phase::Live, None);
    assert_eq!(note(&shared).as_deref(), Some("claimed"));
    shared.undoubt(&SEQ);
    assert_eq!(note(&shared), None);

    let shared = claimed();
    let refused = Some("refused".to_string());
    shared.set_state(&SEQ, Some(Source::Poll), Phase::Live, refused.clone());
    assert_eq!(note(&shared).as_deref(), Some("claimed"));
    let seq = shared.snapshot().seq;
    shared.set_state(&SEQ, Some(Source::Poll), Phase::Live, refused.clone());
    assert_eq!(shared.snapshot().seq, seq, "no change");
    shared.undoubt(&SEQ);
    assert_eq!(note(&shared), refused);

    let shared = claimed();
    shared.set_state(&SEQ, None, Phase::Gone, Some("gone".into()));
    shared.undoubt(&SEQ);
    assert_eq!(note(&shared).as_deref(), Some("gone"));
}

/// The object silent though its device answers is why from then on, and is
/// said once; a point that isn't cut off never is.
#[tokio::test(start_paused = true)]
async fn an_object_silent_after_the_outage_says_so_once() {
    let shared = cut();
    shared.still_cut_off(&SEQ, "alone".into());
    let snapshot = shared.snapshot();
    assert_eq!(snapshot.why, Some(Why::Unanswered));
    assert_eq!(snapshot.note.as_deref(), Some("alone"));
    shared.still_cut_off(&SEQ, "again".into());
    assert_eq!(shared.snapshot().seq, snapshot.seq);

    let live = subscribed();
    live.still_cut_off(&SEQ, "alone".into());
    assert_eq!(live.snapshot().why, None);
    assert_eq!(live.snapshot().state, Phase::Live);
}
