//! The revert of an entry kept without an address, whose device another
//! address claims once the first one was asked (#3268): which of them the
//! entry changed is unknown then, so nothing is written and the entry
//! stays. Station B claims device 7 alone at first, answers as it and holds
//! the value the entry wrote; station A claims it later.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::place::{FIVE, hold, old_entry, slot12, workspace, writes};
use super::*;
use crate::safety::audit;

const SECOND: Duration = Duration::from_secs(1);

/// When station A claims the device.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Late {
    /// While station B is asked which device it is.
    Asked,
    /// Once it was, while the revert waits for its turn there.
    Turn,
    /// After its read, while the write waits for the rate.
    Rate,
    /// While the write's record waits for another front end's.
    Record,
}

impl Late {
    const ALL: [Self; 4] = [Self::Asked, Self::Turn, Self::Rate, Self::Record];

    /// The confirmed requests out by then: the question, if B is asked, and
    /// the read before the write.
    fn requests(self, asks: bool) -> usize {
        match self {
            Self::Asked => 0,
            Self::Turn => usize::from(asks),
            Self::Rate | Self::Record => usize::from(asks) + 1,
        }
    }
}

/// Device 7 at station B, on its lone claim or registered by hand.
async fn at_b(registered: bool) -> Lab {
    let lab = lab().await;
    hold(&lab, &A, FIVE);
    hold(&lab, &B, FIVE);
    match registered {
        true => lab.client.add_device(DEVICE, &B).await.unwrap(),
        false => lab.inbox.send(i_am(&B, DEVICE)).await.unwrap(),
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    lab
}

/// How the revert of the one entry ended.
struct Reverted {
    outcome: Outcome,
    /// The entries left.
    kept: usize,
    /// Whether a record says that the write goes.
    recorded: bool,
}

/// Revert everything the desk of `dir` keeps, `claims` coming at `late`;
/// `asks` when station B is asked which device it is.
async fn reverted(
    (lab, dir): (&mut Lab, &tempfile::TempDir),
    caller: &dyn Caller,
    (late, asks): (Late, bool),
    claims: impl AsyncFnOnce(&Lab),
) -> Reverted {
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
    if matches!(late, Late::Turn | Late::Rate) {
        lab.rate = RequestLimits::new(1);
    }
    let lab = &*lab;
    let busy = match late {
        Late::Asked => Some(lab.rate.turn(&at(&B)).await.unwrap()),
        _ => None,
    };
    let held = crate::safety::lock::open(&dir.path().join(audit::LOCK)).unwrap();
    let recording = Arc::new(AtomicBool::new(false));
    let records = Arc::clone(&recording);
    audit::testing::fail_records(move |event| {
        records.fetch_or(event == "sending", Ordering::Relaxed);
        false
    });
    if late == Late::Record {
        std::fs::File::lock(&held).unwrap();
    }
    let revert = desk.revert(&lab.client, &lab.rate, caller, |_| true);
    let (done, ()) = tokio::join!(revert, async {
        if late == Late::Asked {
            // The answers to the Who-Is are over.
            tokio::time::sleep(SECOND * 4).await;
        }
        // The paused clock stands still while a record waits, so this one
        // waits for nothing once the revert waits for no answer or rate.
        let until = match late {
            Late::Record => usize::from(asks),
            _ => late.requests(asks),
        };
        while requests(&lab.sent).len() < until {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        while late == Late::Record && !recording.load(Ordering::Relaxed) {
            tokio::task::yield_now().await;
        }
        assert_eq!(requests(&lab.sent).len(), late.requests(asks), "{late:?}");
        claims(lab).await;
        if late == Late::Record {
            std::fs::File::unlock(&held).unwrap();
        }
        drop(busy);
    });
    audit::testing::write_records();
    // The turn went back.
    drop(lab.rate.turn(&at(&B)).await.unwrap());
    Reverted {
        outcome: done[0].outcome.clone(),
        kept: desk.entries().len(),
        recorded: recording.load(Ordering::Relaxed),
    }
}

/// Station A announces itself as device 7, and the client heard it.
async fn a_claims(lab: &Lab) {
    lab.inbox.send(i_am(&A, DEVICE)).await.unwrap();
    while lab.client.get_device_at(0, &A).await.is_none() {
        tokio::task::yield_now().await;
    }
}

/// At each moment: nothing is written, the reason names both addresses, the
/// entry stays, and no record says that the write goes, but for the one that
/// the claim came in.
#[tokio::test(start_paused = true)]
async fn an_old_entry_claimed_elsewhere_later_is_not_reverted() {
    for late in Late::ALL {
        let dir = workspace(&[old_entry()]);
        let mut lab = at_b(false).await;
        let done = reverted((&mut lab, &dir), &Armed, (late, true), a_claims).await;
        let Outcome::NotSent(why) = &done.outcome else {
            panic!("{late:?}: {:?}", done.outcome);
        };
        let both = "device 7 is claimed by 10.0.0.2:47808 and 10.0.0.3:47808";
        assert!(why.starts_with(both), "{late:?}: {why}");
        assert_eq!(writes(&lab.sent), [], "{late:?}");
        assert_eq!(slot12(&lab, &B), FIVE, "{late:?}");
        assert_eq!(done.kept, 1, "{late:?}");
        assert_eq!(done.recorded, late == Late::Record, "{late:?}");
    }
}

/// What says nothing against station B reverts the entry there: its own
/// announcement again, a claim to another device, one for a device that was
/// registered by hand there, or any for an entry that keeps its address.
#[tokio::test(start_paused = true)]
async fn an_entry_whose_device_is_not_in_doubt_is_reverted() {
    for late in Late::ALL {
        for case in ["its own", "another device", "by hand", "with an address"] {
            let what = format!("{late:?}, {case}");
            let asks = !matches!(case, "by hand" | "with an address");
            // B isn't asked then, so there is no such wait.
            if !asks && matches!(late, Late::Asked | Late::Turn) {
                continue;
            }
            let mut entry = old_entry();
            if case == "with an address" {
                entry["address"] = serde_json::json!("10.0.0.3:47808");
            }
            let dir = workspace(&[entry]);
            let mut lab = at_b(case == "by hand").await;
            let claims = async |lab: &Lab| match case {
                "its own" => lab.inbox.send(i_am(&B, DEVICE)).await.unwrap(),
                "another device" => lab.inbox.send(i_am(&A, DEVICE + 1)).await.unwrap(),
                _ => a_claims(lab).await,
            };
            let done = reverted((&mut lab, &dir), &Armed, (late, asks), claims).await;
            assert_eq!(done.outcome, Outcome::Ack, "{what}");
            assert_eq!(writes(&lab.sent).len(), 1, "{what}");
            assert_eq!((slot12(&lab, &B), done.kept), (vec![0], 0), "{what}");
        }
    }
}

/// A caller that names no address (MCP) says so in its own words for a
/// claim that came late, too.
struct Wordless;

impl Caller for Wordless {
    fn level(&self) -> Level {
        Level::Armed { dangerous: false }
    }
    fn refusal(&self) -> Option<String> {
        None
    }
    fn may_look(&self) -> bool {
        true
    }
    fn unsent_text(&self, entry: &Entry, unsent: &Unsent) -> String {
        assert!(matches!(unsent, Unsent::Contested { claims, .. } if claims.len() == 2));
        format!("ask about device {}", entry.device)
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_claim_is_told_of_in_the_callers_words() {
    for late in Late::ALL {
        let dir = workspace(&[old_entry()]);
        let mut lab = at_b(false).await;
        let done = reverted((&mut lab, &dir), &Wordless, (late, true), a_claims).await;
        let said = Outcome::NotSent("ask about device 7".into());
        assert_eq!(done.outcome, said, "{late:?}");
    }
}
