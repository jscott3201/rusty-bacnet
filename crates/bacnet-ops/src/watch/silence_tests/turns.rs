//! What is asked in the gaps after the polls goes in turn, whoever waits
//! longest first (#3188): so nothing the device answers again waits for good
//! behind tests that come due anew each hour.

use bacnet_types::enums::PropertyIdentifier;

use super::super::test_lab::{RP, RPM, ai};
use super::*;

/// A poll each five minutes has a dozen gaps in an hour, and seven tests of
/// splits, an object that never answers, a property and the question are to
/// share them. An hour after they were found the property and the question
/// are answered again, by the wait [`alone`](super::super::device) promises:
/// each other that shares their turn once, and the object as often. And each
/// split is tested as often as the others.
#[tokio::test(start_paused = true)]
async fn what_the_polls_leave_out_waits_its_turn_and_no_longer() {
    const HOUR: Duration = Duration::from_secs(3600);
    let every = Duration::from_secs(300);
    let options = WatchOptions {
        poll_every: every,
        ..values()
    };
    let mut case = Case::start(40, options, REQUESTS[1]).await;
    case.lab.rest();
    let flags = PropertyIdentifier::STATUS_FLAGS;
    case.lab.strange().await;
    let dropped: Vec<_> = (17..=32).map(ai).collect();
    case.lab.silent(|silent| {
        silent.objects = vec![ai(40)];
        silent.property = Some((ai(39), flags));
        silent.wildcard = true;
    });
    let leases = case.watch(40);
    // Not before their first reads, which would make the requests smaller.
    tokio::time::sleep(every / 2).await;
    case.lab
        .silent(|silent| silent.together = vec![(dropped.clone(), 2)]);
    let start = Instant::now();
    // How often each request for several of the points it doesn't answer
    // together was lost, by what it asked for.
    let batches = |from| {
        let mut batches: BTreeMap<Vec<ObjectIdentifier>, usize> = BTreeMap::new();
        for lost in case.lab.lost(from) {
            let heavy = lost.objects.iter().all(|one| dropped.contains(one));
            if heavy && lost.service == RPM && lost.objects.len() > 1 {
                *batches.entry(lost.objects).or_default() += 1;
            }
        }
        batches
    };
    // The first split takes two polls to find, and each other one.
    tokio::time::sleep(10 * every).await;
    let found = batches(start);
    assert_eq!(found.len(), 7, "{found:?}");
    let misses = |(points, times): (&Vec<_>, &usize)| *times == 1 + usize::from(points.len() == 16);
    assert!(found.iter().all(misses), "{found:?}");
    let named = || leases[0].shared.confirmed().is_some();
    let read = || {
        let rows = leases[38].snapshot().rows;
        let flags = rows.iter().find(|(property, _)| *property == flags);
        flags.is_some_and(|(_, value)| value.is_ok())
    };
    assert!(!read() && !named());

    case.lab.silent(|silent| {
        silent.property = None;
        silent.wildcard = false;
    });
    // Nine share the turn, the object has every other gap, and a poll is
    // half a minute late at most.
    let most = HOUR + (2 * 9 + 1) * (every + Duration::from_secs(30));
    wait(most, "the property", read).await;
    wait(most, "the question", named).await;

    let from = Instant::now();
    tokio::time::sleep(4 * HOUR).await;
    let tests = batches(from);
    assert_eq!(tests.len(), 7, "{tests:?}");
    let least = tests.values().min().unwrap();
    assert!(*least >= 2, "{tests:?}");
    assert!(tests.values().all(|times| times - least <= 1), "{tests:?}");
    let object = case.lab.lost(from).into_iter();
    let object = object.filter(|lost| lost.service == RP).count();
    assert!(object >= 20, "the object asked {object} times");
    drop(leases);
    case.lab.stop().await;
}
