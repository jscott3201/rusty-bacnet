use super::*;
use std::time::Duration;

/// A hub budget under `policy` with the smallest hub sender table.
fn budget(policy: ScHubBroadcastRatePolicy) -> Result<HubBudget, Error> {
    HubBudget::new(policy, RATE_TABLE_SOURCES)
}

fn policy() -> ScHubBroadcastRatePolicy {
    ScHubBroadcastRatePolicy {
        sender_burst: 3,
        sender_per_second: 2,
        global_burst: 5,
        global_per_second: 4,
    }
}

/// The certificate principal numbered `id`.
fn cert(id: u16) -> Option<ScPrincipal> {
    let mut leaf_sha256 = [0; 32];
    leaf_sha256[..2].copy_from_slice(&id.to_be_bytes());
    Some(ScPrincipal::from_leaf_sha256(leaf_sha256))
}

const VMAC: Vmac = [42; 6];

/// One broadcast request on `sender`'s connection, registered as [`VMAC`].
fn broadcast(sender: &SenderBudget, now: Instant) -> bool {
    sender.admit_at(HubRelayTarget::Broadcast, VMAC, now)
}

/// The hub bucket's credit, in nanotokens.
fn hub_credit(hub: &HubBudget) -> u64 {
    hub.buckets.locked().hub.credit
}

#[test]
fn bounds_reject_zero_and_overflow_in_every_field() {
    for index in 0..4 {
        for invalid in [0, u64::MAX / TOKEN + 1, u64::MAX] {
            let mut p = policy();
            let fields = [
                &mut p.sender_burst,
                &mut p.sender_per_second,
                &mut p.global_burst,
                &mut p.global_per_second,
            ];
            *fields.into_iter().nth(index).unwrap() = invalid;
            assert!(matches!(budget(p), Err(Error::InvalidConfig(message))
                if message.to_string().starts_with("hub broadcast ")));
        }
    }
    let maximum = u64::MAX / TOKEN;
    assert!(
        budget(ScHubBroadcastRatePolicy {
            sender_burst: maximum,
            sender_per_second: maximum,
            global_burst: maximum,
            global_per_second: maximum,
        })
        .is_ok()
    );
    assert_eq!(
        ScHubBroadcastRatePolicy::default(),
        ScHubBroadcastRatePolicy {
            sender_burst: 1024,
            sender_per_second: 128,
            global_burst: 4096,
            global_per_second: 512,
        }
    );
}

#[test]
fn bucket_exact_burst_fractional_refill_and_idle_cap() {
    let now = Instant::now();
    let rate = Rate::new(3, 2);
    let mut bucket = Bucket::full(rate, now);
    for _ in 0..3 {
        assert!(bucket.take(rate, now));
    }
    assert!(!bucket.take(rate, now));
    // Rejected requests preserve fractional credit rather than restart refill.
    for millis in 1..500 {
        assert!(!bucket.take(rate, now + Duration::from_millis(millis)));
    }
    assert!(!bucket.take(
        rate,
        now + Duration::from_millis(500) - Duration::from_nanos(1)
    ));
    assert!(bucket.take(rate, now + Duration::from_millis(500)));
    assert!(!bucket.take(rate, now + Duration::from_millis(500)));
    assert!(bucket.take(rate, now + Duration::from_secs(1)));
    let later = now + Duration::from_secs(86_400);
    for _ in 0..3 {
        assert!(bucket.take(rate, later));
    }
    assert!(!bucket.take(rate, later));
    // A stale concurrent sample must not move the global bucket clock backward.
    assert!(!bucket.take(rate, now));
    assert!(!bucket.take(rate, later));
}

#[test]
fn a_bucket_is_full_only_once_refilled_to_the_last_nanotoken() {
    let now = Instant::now();
    let rate = Rate::new(2, 1);
    let mut bucket = Bucket::full(rate, now);
    assert!(bucket.is_full(rate, now));
    assert!(bucket.take(rate, now));
    assert!(!bucket.is_full(rate, now));
    let second = now + Duration::from_secs(1);
    assert!(!bucket.is_full(rate, second - Duration::from_nanos(1)));
    assert!(bucket.is_full(rate, second));
    // Asking refills nothing.
    assert_eq!(bucket.credit, TOKEN);
}

#[test]
fn nondivisor_refill_preserves_nanotoken_remainders() {
    let now = Instant::now();
    let rate = Rate::new(1, 3);
    let mut bucket = Bucket::full(rate, now);
    assert!(bucket.take(rate, now));
    assert!(!bucket.take(rate, now + Duration::from_nanos(333_333_333)));
    assert!(bucket.take(rate, now + Duration::from_nanos(333_333_334)));
    assert!(!bucket.take(rate, now + Duration::from_nanos(666_666_666)));
    // The first refill hit the capacity ceiling and discarded two nanotokens.
    assert!(!bucket.take(rate, now + Duration::from_nanos(666_666_667)));
    assert!(bucket.take(rate, now + Duration::from_nanos(666_666_668)));
}

#[test]
fn maximum_arithmetic_stays_bounded_after_long_idle() {
    let now = Instant::now();
    let maximum = u64::MAX / TOKEN;
    let rate = Rate::new(maximum, maximum);
    let mut bucket = Bucket::full(rate, now);
    assert!(bucket.take(rate, now));
    assert!(bucket.take(rate, now + Duration::from_secs(1_000_000)));
    assert_eq!(bucket.credit, (maximum - 1) * TOKEN);
}

#[test]
fn sender_isolation_global_accounting_and_unicast_bypass() {
    let hub = Arc::new(budget(policy()).unwrap());
    let now = Instant::now();
    let a = SenderBudget::new(hub.clone(), cert(1));
    let b = SenderBudget::new(hub.clone(), cert(2));
    for _ in 0..3 {
        assert!(broadcast(&a, now));
    }
    for _ in 0..1000 {
        assert!(!broadcast(&a, now));
    }
    for _ in 0..2 {
        assert!(broadcast(&b, now));
    }
    assert!(!broadcast(&b, now));
    assert!(!broadcast(&b, now));
    for _ in 0..1000 {
        assert!(a.admit_at(HubRelayTarget::Unicast([42; 6]), VMAC, now));
        assert!(b.admit_at(HubRelayTarget::Unicast([43; 6]), VMAC, now));
    }
    assert_eq!(
        hub.drop_counts(),
        ScHubBroadcastDropCounts {
            sender_exhausted: 1001,
            global_exhausted: 1,
        }
    );
    // Neither failed global admissions nor per-sender floods borrow future tokens.
    assert!(broadcast(&a, now + Duration::from_millis(500)));
    assert!(broadcast(&b, now + Duration::from_millis(500)));
}

#[test]
fn a_parallel_connection_under_one_certificate_shares_its_sender_bucket() {
    let hub = Arc::new(budget(policy()).unwrap());
    let now = Instant::now();
    let first = SenderBudget::new(hub.clone(), cert(1));
    let parallel = SenderBudget::new(hub.clone(), cert(1));
    assert!(broadcast(&first, now));
    assert!(broadcast(&first, now));
    // The second connection spends what the first left, not a burst of its own.
    assert!(broadcast(&parallel, now));
    assert!(!broadcast(&parallel, now));
    assert!(!broadcast(&first, now));
    assert_eq!(
        hub.drop_counts(),
        ScHubBroadcastDropCounts {
            sender_exhausted: 2,
            global_exhausted: 0,
        }
    );
}

#[test]
fn a_reconnect_starts_with_what_its_certificate_left() {
    let hub = Arc::new(budget(policy()).unwrap());
    let now = Instant::now();
    let first = SenderBudget::new(hub.clone(), cert(1));
    assert!(broadcast(&first, now));
    assert!(broadcast(&first, now));
    drop(first);
    // The same certificate again, registered at another VMAC: not a full bucket.
    let again = SenderBudget::new(hub.clone(), cert(1));
    assert!(again.admit_at(HubRelayTarget::Broadcast, [43; 6], now));
    assert!(!again.admit_at(HubRelayTarget::Broadcast, [43; 6], now));
    // It refills at the certificate's rate, two a second.
    let half = now + Duration::from_millis(500);
    assert!(!broadcast(&again, half - Duration::from_nanos(1)));
    assert!(broadcast(&again, half));
    assert!(!broadcast(&again, half));
    assert_eq!(hub.drop_counts().sender_exhausted, 3);
}

#[test]
fn certificates_have_separate_sender_buckets() {
    let hub = Arc::new(
        budget(ScHubBroadcastRatePolicy {
            global_burst: 100,
            ..policy()
        })
        .unwrap(),
    );
    let now = Instant::now();
    let a = SenderBudget::new(hub.clone(), cert(1));
    let b = SenderBudget::new(hub.clone(), cert(2));
    assert_eq!((0..10).filter(|_| broadcast(&a, now)).count(), 3);
    assert_eq!((0..10).filter(|_| broadcast(&b, now)).count(), 3);
    assert_eq!(hub.drop_counts().sender_exhausted, 14);
}

#[test]
fn a_connection_without_a_certificate_spends_its_registered_vmacs_bucket() {
    let hub = Arc::new(
        budget(ScHubBroadcastRatePolicy {
            global_burst: 100,
            ..policy()
        })
        .unwrap(),
    );
    let now = Instant::now();
    let spent = |sender: &SenderBudget, vmac| {
        (0..10)
            .filter(|_| sender.admit_at(HubRelayTarget::Broadcast, vmac, now))
            .count()
    };
    let first = SenderBudget::new(hub.clone(), None);
    let second = SenderBudget::new(hub.clone(), None);
    assert_eq!(spent(&first, [1; 6]), 3);
    assert_eq!(spent(&second, [1; 6]), 0);
    assert_eq!(spent(&second, [2; 6]), 3);
}

#[test]
fn a_refused_sender_check_leaves_the_hub_bucket_untouched() {
    let hub = Arc::new(budget(policy()).unwrap());
    let now = Instant::now();
    let a = SenderBudget::new(hub.clone(), cert(1));
    for _ in 0..3 {
        assert!(broadcast(&a, now));
    }
    assert_eq!(hub_credit(&hub), 2 * TOKEN);
    for _ in 0..1000 {
        assert!(!broadcast(&a, now));
    }
    assert_eq!(hub_credit(&hub), 2 * TOKEN);
    // Another certificate finds both hub tokens the flood left.
    let b = SenderBudget::new(hub.clone(), cert(2));
    assert!(broadcast(&b, now));
    assert!(broadcast(&b, now));
    assert!(!broadcast(&b, now));
    assert_eq!(
        hub.drop_counts(),
        ScHubBroadcastDropCounts {
            sender_exhausted: 1000,
            global_exhausted: 1,
        }
    );
}

#[test]
fn the_sender_table_is_bounded_and_newcomers_share_an_overflow_bucket() {
    let maximum = u64::MAX / TOKEN;
    let hub = Arc::new(
        budget(ScHubBroadcastRatePolicy {
            sender_burst: 2,
            sender_per_second: 1,
            global_burst: maximum,
            global_per_second: maximum,
        })
        .unwrap(),
    );
    let now = Instant::now();
    let tracked = || hub.buckets.locked().senders.tracked();
    let connect = |id| SenderBudget::new(hub.clone(), cert(id));
    // Fill the table with certificates that have each spent their burst.
    for id in 0..RATE_TABLE_SOURCES as u16 {
        let sender = connect(id);
        while broadcast(&sender, now) {}
    }
    assert_eq!(tracked(), RATE_TABLE_SOURCES);
    // New certificates share one overflow bucket rather than grow the table.
    let newcomers = (1000..1100)
        .filter(|id| broadcast(&connect(*id), now))
        .count();
    assert_eq!(newcomers, 2);
    assert_eq!(tracked(), RATE_TABLE_SOURCES);
    // A tracked certificate is still limited by its own bucket.
    assert!(!broadcast(&connect(0), now));
    // A nanotoken short of refilled, no bucket makes room; then all do.
    let refilled = now + Duration::from_secs(2);
    assert!(broadcast(
        &connect(2000),
        refilled - Duration::from_nanos(1)
    ));
    assert_eq!(tracked(), RATE_TABLE_SOURCES);
    assert!(broadcast(&connect(2001), refilled));
    assert_eq!(tracked(), 1);
}

#[test]
fn a_hub_admitting_300_clients_gives_certificate_257_its_own_bucket() {
    let maximum = u64::MAX / TOKEN;
    let policy = ScHubBroadcastRatePolicy {
        sender_burst: 2,
        sender_per_second: 1,
        global_burst: maximum,
        global_per_second: maximum,
    };
    let hub = Arc::new(HubBudget::new(policy, 300).unwrap());
    let now = Instant::now();
    // Every one of 300 flooding certificates, the 257th included, gets a
    // whole burst of its own rather than a share of the overflow bucket.
    for id in 0..300 {
        let sender = SenderBudget::new(hub.clone(), cert(id));
        let admitted = (0..10).filter(|_| broadcast(&sender, now)).count();
        assert_eq!(admitted, 2, "certificate {id}");
    }
    assert_eq!(hub.buckets.locked().senders.tracked(), 300);
    // The 301st shares the overflow bucket.
    let newcomers = (1000..1100)
        .filter(|id| broadcast(&SenderBudget::new(hub.clone(), cert(*id)), now))
        .count();
    assert_eq!(newcomers, 2);
}

#[test]
fn concurrent_senders_share_one_fixed_global_bucket() {
    let hub = Arc::new(
        budget(ScHubBroadcastRatePolicy {
            sender_burst: 100,
            sender_per_second: 1,
            global_burst: 37,
            global_per_second: 1,
        })
        .unwrap(),
    );
    let now = Instant::now();
    let admitted: usize = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..16)
            .map(|id| {
                let hub = hub.clone();
                scope.spawn(move || {
                    let sender = SenderBudget::new(hub, cert(id));
                    (0..100).filter(|_| broadcast(&sender, now)).count()
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .sum()
    });
    assert_eq!(admitted, 37);
    assert_eq!(
        hub.drop_counts(),
        ScHubBroadcastDropCounts {
            sender_exhausted: 0,
            global_exhausted: 1600 - 37,
        }
    );
}

#[test]
fn drop_counters_saturate_without_affecting_admission() {
    let hub = Arc::new(
        budget(ScHubBroadcastRatePolicy {
            sender_burst: 2,
            global_burst: 1,
            ..policy()
        })
        .unwrap(),
    );
    hub.sender_drops.store(u64::MAX - 1, Ordering::Relaxed);
    hub.global_drops.store(u64::MAX - 1, Ordering::Relaxed);
    let now = Instant::now();
    for connection in 0..3 {
        let sender = SenderBudget::new(hub.clone(), cert(connection));
        assert_eq!(broadcast(&sender, now), connection == 0);
        for _ in 0..4 {
            assert!(!broadcast(&sender, now));
        }
    }
    assert_eq!(
        hub.drop_counts(),
        ScHubBroadcastDropCounts {
            sender_exhausted: u64::MAX,
            global_exhausted: u64::MAX,
        }
    );
    let sender = SenderBudget::new(hub, cert(3));
    assert!(broadcast(&sender, now + Duration::from_secs(1)));
}
