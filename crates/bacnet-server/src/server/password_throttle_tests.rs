//! The password throttle (#2915), on tokio's paused clock: per-source and
//! global buckets, the refusal of a right password while either is empty,
//! and the bounded table of sources.

use super::*;
use crate::server::ServerConfig;
use bacnet_types::MacAddr;
use tokio::time::{Duration, advance};

const RIGHT: &str = "lab-pass";
const WRONG: &str = "guess";

/// A guard with `settings`, guarding `RIGHT`, checked from link address
/// `[mac]`.
struct Bench {
    guard: PasswordGuard,
}

impl Bench {
    fn new(settings: PasswordThrottle) -> Self {
        settings.validate().unwrap();
        Self {
            guard: PasswordGuard::new(settings),
        }
    }

    fn from(&self, mac: u8, supplied: Option<&str>) -> Result<(), PasswordRefusal> {
        self.guard.check(
            Some(RIGHT),
            supplied,
            (&[mac], None),
            &TransportProvenance::unverified(),
        )
    }

    /// A request relayed by the router at link address `[1]` from `address`
    /// on network `network`.
    fn routed(
        &self,
        network: u16,
        address: &[u8],
        supplied: Option<&str>,
    ) -> Result<(), PasswordRefusal> {
        let source = NpduAddress {
            network,
            mac_address: MacAddr::from_slice(address),
        };
        self.guard.check(
            Some(RIGHT),
            supplied,
            (&[1], Some(&source)),
            &TransportProvenance::unverified(),
        )
    }
}

/// Settings whose global bucket never runs out in these tests, so only the
/// per-source bucket can refuse.
fn per_source_only(capacity: u32, max_sources: usize) -> PasswordThrottle {
    PasswordThrottle {
        per_source: PasswordFailureLimit {
            capacity,
            refill_interval_ms: 60_000,
        },
        global: PasswordFailureLimit {
            capacity: 65_535,
            refill_interval_ms: 1,
        },
        max_sources,
    }
}

#[test]
fn the_defaults_are_five_a_minute_per_source_and_fifty_then_one_each_six_seconds() {
    let defaults = PasswordThrottle::default();
    assert_eq!(
        defaults,
        PasswordThrottle {
            per_source: PasswordFailureLimit {
                capacity: 5,
                refill_interval_ms: 60_000,
            },
            global: PasswordFailureLimit {
                capacity: 50,
                refill_interval_ms: 6_000,
            },
            max_sources: 256,
        }
    );
    defaults.validate().unwrap();
    assert_eq!(ServerConfig::default().password_throttle, defaults);
}

#[test]
fn settings_out_of_range_are_refused() {
    let limit = |capacity, refill_interval_ms| PasswordFailureLimit {
        capacity,
        refill_interval_ms,
    };
    for bad in [
        limit(0, 1),
        limit(65_536, 1),
        limit(1, 0),
        limit(1, 86_400_001),
    ] {
        for settings in [
            PasswordThrottle {
                per_source: bad,
                ..Default::default()
            },
            PasswordThrottle {
                global: bad,
                ..Default::default()
            },
        ] {
            assert!(
                matches!(settings.validate(), Err(Error::InvalidConfig(_))),
                "{settings:?}"
            );
        }
    }
    for max_sources in [0, 65_537] {
        let settings = PasswordThrottle {
            max_sources,
            ..Default::default()
        };
        assert!(settings.validate().is_err(), "{max_sources}");
    }
    let edges = PasswordThrottle {
        per_source: limit(65_535, 86_400_000),
        global: limit(1, 1),
        max_sources: 65_536,
    };
    edges.validate().unwrap();
    // The server refuses to start with them, as it does any DCC setting.
    let config = ServerConfig {
        password_throttle: PasswordThrottle {
            max_sources: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(config.validate_dcc_config().is_err());
}

/// A source's wrong guesses spend its bucket; then even the right password
/// is refused, as a wrong one is, until a token comes back.
#[tokio::test(start_paused = true)]
async fn a_source_out_of_guesses_is_refused_the_right_password_until_a_token_returns() {
    let bench = Bench::new(PasswordThrottle::default());
    for _ in 0..5 {
        assert_eq!(bench.from(7, Some(WRONG)), Err(PasswordRefusal::Wrong));
    }
    assert_eq!(bench.from(7, None), Err(PasswordRefusal::Throttled));
    assert_eq!(bench.from(7, Some(RIGHT)), Err(PasswordRefusal::Throttled));
    advance(Duration::from_millis(59_999)).await;
    assert_eq!(bench.from(7, Some(RIGHT)), Err(PasswordRefusal::Throttled));
    advance(Duration::from_millis(1)).await;
    // The right password spends nothing, so it passes again.
    assert_eq!(bench.from(7, Some(RIGHT)), Ok(()));
    assert_eq!(bench.from(7, Some(RIGHT)), Ok(()));
    // One token back is one guess.
    assert_eq!(bench.from(7, Some(WRONG)), Err(PasswordRefusal::Wrong));
    assert_eq!(bench.from(7, Some(RIGHT)), Err(PasswordRefusal::Throttled));
    // A full minute per token, up to the capacity.
    advance(Duration::from_secs(3600)).await;
    for _ in 0..5 {
        assert_eq!(bench.from(7, Some(WRONG)), Err(PasswordRefusal::Wrong));
    }
    assert_eq!(bench.from(7, Some(RIGHT)), Err(PasswordRefusal::Throttled));
}

/// One source's empty bucket refuses nobody else, and a routed requester is
/// its own source, not the router that relayed it.
#[tokio::test(start_paused = true)]
async fn another_source_is_unaffected() {
    let bench = Bench::new(PasswordThrottle::default());
    for _ in 0..5 {
        assert_eq!(bench.from(7, Some(WRONG)), Err(PasswordRefusal::Wrong));
    }
    assert_eq!(bench.from(7, Some(RIGHT)), Err(PasswordRefusal::Throttled));
    assert_eq!(bench.from(8, Some(RIGHT)), Ok(()));
    assert_eq!(bench.from(8, Some(WRONG)), Err(PasswordRefusal::Wrong));

    for _ in 0..5 {
        assert_eq!(
            bench.routed(9, &[7], Some(WRONG)),
            Err(PasswordRefusal::Wrong)
        );
    }
    assert_eq!(
        bench.routed(9, &[7], Some(RIGHT)),
        Err(PasswordRefusal::Throttled)
    );
    // Same router, another requester behind it.
    assert_eq!(bench.routed(9, &[8], Some(RIGHT)), Ok(()));
    assert_eq!(bench.routed(10, &[7], Some(RIGHT)), Ok(()));
    // The router's own link address is a source of its own.
    assert_eq!(bench.from(1, Some(RIGHT)), Ok(()));
    // A routed source admission would not keep (network 0) is the link.
    for _ in 0..5 {
        assert_eq!(
            bench.routed(0, &[7], Some(WRONG)),
            Err(PasswordRefusal::Wrong)
        );
    }
    assert_eq!(bench.from(1, Some(RIGHT)), Err(PasswordRefusal::Throttled));
}

/// Wrong guesses from many sources, each well within its own bucket, spend
/// the global one; then every source is refused, even the right password
/// from a source that never guessed.
#[tokio::test(start_paused = true)]
async fn the_global_bucket_trips_across_many_sources() {
    let bench = Bench::new(PasswordThrottle::default());
    for mac in 0..50 {
        assert_eq!(
            bench.from(mac, Some(WRONG)),
            Err(PasswordRefusal::Wrong),
            "{mac}"
        );
    }
    assert_eq!(
        bench.from(200, Some(RIGHT)),
        Err(PasswordRefusal::Throttled)
    );
    assert_eq!(bench.from(0, Some(RIGHT)), Err(PasswordRefusal::Throttled));
    // A throttled refusal spends nothing; one token back after 6 s.
    advance(Duration::from_millis(5_999)).await;
    assert_eq!(
        bench.from(200, Some(RIGHT)),
        Err(PasswordRefusal::Throttled)
    );
    advance(Duration::from_millis(1)).await;
    assert_eq!(bench.from(200, Some(RIGHT)), Ok(()));
    assert_eq!(bench.from(201, Some(WRONG)), Err(PasswordRefusal::Wrong));
    assert_eq!(
        bench.from(200, Some(RIGHT)),
        Err(PasswordRefusal::Throttled)
    );
}

/// The table never holds more than `max_sources` buckets; a new source
/// takes the place of the one whose last failure is oldest, which then
/// starts afresh.
#[tokio::test(start_paused = true)]
async fn the_source_table_is_capped_and_evicts_the_least_recently_failed() {
    let bench = Bench::new(per_source_only(1, 3));
    for mac in [1, 2, 3] {
        assert_eq!(bench.from(mac, Some(WRONG)), Err(PasswordRefusal::Wrong));
        advance(Duration::from_secs(1)).await;
    }
    assert_eq!(bench.guard.sources(), 3);
    for mac in [1, 2, 3] {
        assert_eq!(
            bench.from(mac, Some(RIGHT)),
            Err(PasswordRefusal::Throttled)
        );
    }
    // Source 1 failed longest ago: source 4 takes its place.
    assert_eq!(bench.from(4, Some(WRONG)), Err(PasswordRefusal::Wrong));
    assert_eq!(bench.guard.sources(), 3);
    assert_eq!(bench.from(1, Some(RIGHT)), Ok(()));
    for mac in [2, 3, 4] {
        assert_eq!(
            bench.from(mac, Some(RIGHT)),
            Err(PasswordRefusal::Throttled)
        );
    }
    // Many more sources keep it at the cap.
    for mac in 10..=200 {
        advance(Duration::from_millis(1)).await;
        assert_eq!(bench.from(mac, Some(WRONG)), Err(PasswordRefusal::Wrong));
    }
    assert_eq!(bench.guard.sources(), 3);
    for mac in [198, 199, 200] {
        assert_eq!(
            bench.from(mac, Some(RIGHT)),
            Err(PasswordRefusal::Throttled)
        );
    }
}

/// With no configured password there is nothing to guess: every request
/// passes and no bucket is made or spent.
#[tokio::test(start_paused = true)]
async fn no_configured_password_is_never_throttled() {
    let bench = Bench::new(per_source_only(1, 3));
    for supplied in [None, Some(WRONG), Some(RIGHT)] {
        for _ in 0..10 {
            assert_eq!(
                bench.guard.check(
                    None,
                    supplied,
                    (&[7], None),
                    &TransportProvenance::unverified()
                ),
                Ok(())
            );
        }
    }
    assert_eq!(bench.guard.sources(), 0);
}

#[test]
fn reinit_counters_count_each_refusal_and_saturate() {
    let guard = PasswordGuard::default();
    assert_eq!(guard.reinit_counters(), ReinitOutcomeCounters::default());
    guard.record_reinit(PasswordRefusal::Wrong);
    guard.record_reinit(PasswordRefusal::Throttled);
    guard.record_reinit(PasswordRefusal::Throttled);
    assert_eq!(
        guard.reinit_counters(),
        ReinitOutcomeCounters {
            password_failure_total: 1,
            throttled_total: 2,
        }
    );
    for counter in &guard.reinit {
        counter.store(u64::MAX, Ordering::Relaxed);
    }
    guard.record_reinit(PasswordRefusal::Wrong);
    guard.record_reinit(PasswordRefusal::Throttled);
    assert_eq!(
        guard.reinit_counters(),
        ReinitOutcomeCounters {
            password_failure_total: u64::MAX,
            throttled_total: u64::MAX,
        }
    );
}

/// In a full table, a known source failing again keeps its own bucket and
/// evicts nobody, and its failure counts as its latest, so the next new
/// source replaces the other one.
#[tokio::test(start_paused = true)]
async fn a_known_source_failing_again_in_a_full_table_evicts_nobody() {
    // Source 1 fails, then source 2 twice (now empty), then source 1 again
    // (now empty too), a second apart.
    let bench = Bench::new(per_source_only(2, 2));
    for mac in [1, 2, 2, 1] {
        assert_eq!(bench.from(mac, Some(WRONG)), Err(PasswordRefusal::Wrong));
        advance(Duration::from_secs(1)).await;
    }
    // Source 1's second failure found it in the table: no source was
    // replaced, its own bucket included.
    assert_eq!(bench.guard.sources(), 2);
    for mac in [1, 2] {
        assert_eq!(
            bench.from(mac, Some(RIGHT)),
            Err(PasswordRefusal::Throttled),
            "{mac}"
        );
    }
    // Source 1 failed last, so source 3 replaces source 2, which starts
    // afresh.
    assert_eq!(bench.from(3, Some(WRONG)), Err(PasswordRefusal::Wrong));
    assert_eq!(bench.guard.sources(), 2);
    assert_eq!(bench.from(1, Some(RIGHT)), Err(PasswordRefusal::Throttled));
    assert_eq!(bench.from(2, Some(RIGHT)), Ok(()));
    assert_eq!(bench.from(3, Some(RIGHT)), Ok(()));
}
