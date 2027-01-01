//! The rate cap, the rates per network, overlays, accounts and the meter.

use super::*;
use crate::limits::gate::DeviceGate;
use crate::limits::renewals::{self, Renewal};

impl RequestLimits {
    /// Whether nobody has `device`'s gate.
    pub(crate) fn is_free(&self, device: &DeviceAddress) -> bool {
        self.device_gate(device).permit().available_permits() == 1
    }

    /// The turn of a `renewal` at `gate`, or `None` if it came too late.
    pub(in crate::limits) async fn renewal(
        &self,
        renewal: Renewal,
        gate: &Arc<DeviceGate>,
    ) -> Option<Turn> {
        renewals::turn(&self.queue, renewal, gate).await
    }
}

/// Device `device` on `network`, as a test names it: a six-octet MAC
/// holding the number.
pub(in crate::limits) fn at(network: u16, device: u32) -> DeviceAddress {
    let mut mac = [0; 6];
    mac[2..].copy_from_slice(&device.to_be_bytes());
    DeviceAddress::new(network, &mac).unwrap()
}

/// Requests are spaced `1 / per_second` apart, whatever the caller,
/// and a cap of zero never waits.
#[tokio::test(start_paused = true)]
async fn the_rate_cap_spaces_requests_evenly() {
    let cap = RequestLimits::new(4);
    let start = Instant::now();
    let mut slots = Vec::new();
    for _ in 0..3 {
        cap.without_turn(None).await.unwrap();
        slots.push(Instant::now() - start);
    }
    assert_eq!(
        slots,
        [
            Duration::ZERO,
            Duration::from_millis(250),
            Duration::from_millis(500)
        ]
    );
    // After an idle second the next request goes at once.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let before = Instant::now();
    cap.without_turn(None).await.unwrap();
    assert_eq!(Instant::now(), before);
    let none = RequestLimits::new(0);
    let before = Instant::now();
    for _ in 0..10 {
        none.without_turn(None).await.unwrap();
    }
    assert_eq!(Instant::now(), before);
}

/// Waiting for a free slot reserves none: the next request still goes
/// as soon as it would have.
#[tokio::test(start_paused = true)]
async fn waiting_for_a_free_slot_takes_none() {
    let cap = RequestLimits::new(4);
    let start = Instant::now();
    cap.without_turn(None).await.unwrap();
    cap.wait_free().await;
    assert_eq!(Instant::now() - start, Duration::from_millis(250));
    cap.wait_free().await;
    cap.without_turn(None).await.unwrap();
    assert_eq!(Instant::now() - start, Duration::from_millis(250));
    assert_eq!(cap.recent(), 2);
}

/// A network with its own rate is held to it, whatever the global cap,
/// while another network goes at the default. A device's network is
/// its address's, so every request is paced by it.
#[tokio::test(start_paused = true)]
async fn a_slow_network_is_held_to_its_rate() {
    let limits = RequestLimits::new(0).with_network_rates(20, [(2001, 2)]);
    assert!(limits.paces_networks());
    let start = Instant::now();
    let mut slow = Vec::new();
    for device in 0..5 {
        drop(limits.turn(&at(2001, device)).await.unwrap());
        slow.push((Instant::now() - start).as_millis());
    }
    assert_eq!(slow, [0, 500, 1000, 1500, 2000]);
    let before = Instant::now();
    for device in 10..14 {
        drop(limits.turn(&at(0, device)).await.unwrap());
    }
    assert_eq!(Instant::now() - before, Duration::from_millis(150));
}

/// An overlay holds requests to its rates while it is in force, the
/// stricter global rate winning, and the limits' own apply again once
/// it is cleared.
#[tokio::test(start_paused = true)]
async fn an_overlay_joins_the_limits_while_it_is_in_force() {
    let limits = RequestLimits::new(50);
    let spaced = async |limits: &RequestLimits, network| {
        let start = Instant::now();
        for device in 0..3 {
            drop(limits.turn(&at(network, device)).await.unwrap());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        (Instant::now() - start - Duration::from_secs(1)).as_millis()
    };
    assert!(!limits.paces_networks());
    assert_eq!(spaced(&limits, 0).await, 40, "its own 50 a second");
    let overlay = Overlay {
        global: 10,
        network: 20,
        rates: vec![(2001, 2)],
    };
    limits.set_overlay(Some(&overlay));
    assert!(limits.paces_networks());
    assert_eq!(spaced(&limits, 0).await, 200, "the overlay's 10");
    assert_eq!(spaced(&limits, 2001).await, 1000, "network 2001's 2");
    limits.set_overlay(Some(&Overlay {
        global: 100,
        network: 0,
        ..overlay
    }));
    assert_eq!(spaced(&limits, 0).await, 40, "the stricter, its own");
    limits.set_overlay(None);
    assert!(!limits.paces_networks());
    assert_eq!(spaced(&limits, 2001).await, 40, "its own again");
}

/// Per network the overlay joins the limits' own rates, the stricter
/// winning; without a global cap, a request goes at once once the
/// overlay is cleared, though overlay-spaced slots were booked ahead.
#[tokio::test(start_paused = true)]
async fn an_overlay_joins_network_rates_and_leaves_no_wait_behind() {
    let limits = RequestLimits::new(0).with_network_rates(0, [(2001, 4), (2003, 5)]);
    let spaced = async |limits: &RequestLimits, network| {
        let start = Instant::now();
        for device in 0..3 {
            drop(limits.turn(&at(network, device)).await.unwrap());
        }
        let spent = (Instant::now() - start).as_millis();
        tokio::time::sleep(Duration::from_secs(1)).await;
        spent
    };
    let overlay = Overlay {
        global: 0,
        network: 0,
        rates: vec![(2001, 2), (2003, 10)],
    };
    limits.set_overlay(Some(&overlay));
    assert_eq!(spaced(&limits, 2001).await, 1000, "the overlay's 2");
    assert_eq!(spaced(&limits, 2003).await, 400, "its own 5");
    limits.set_overlay(Some(&Overlay {
        global: 1,
        ..overlay
    }));
    for device in 0..3 {
        drop(limits.turn(&at(0, device)).await.unwrap());
    }
    limits.set_overlay(None);
    let start = Instant::now();
    limits.wait_free().await;
    let before = limits.recent();
    drop(limits.turn(&at(0, 9)).await.unwrap());
    assert_eq!(Instant::now(), start, "no wait on slots booked ahead");
    assert_eq!(limits.recent(), before + 1, "and on the meter now");
}

/// A charged call counts each request and the time it waited, and
/// takes its tokens from the account's bucket before the gate.
#[tokio::test(start_paused = true)]
async fn a_charged_call_counts_requests_and_waits() {
    let limits = RequestLimits::new(10);
    let bucket = Arc::new(TokenBucket::new(2, 1));
    let account = Arc::new(Account::new(Some(bucket)));
    charged(Arc::clone(&account), async {
        for _ in 0..3 {
            drop(limits.turn(&at(0, 1)).await.unwrap());
        }
        limits.without_turn(None).await.unwrap();
    })
    .await;
    assert_eq!(account.requests(), 4);
    // The bucket's rate, 2 a second, outweighs the global 10.
    assert_eq!(account.throttled(), Duration::from_millis(1500));
    // Uncharged requests count nowhere.
    drop(limits.turn(&at(0, 1)).await.unwrap());
    assert_eq!(account.requests(), 4);
}

/// The meter tells an agent's requests from the rest (#2185): those
/// charged to an agent's account, at once or paced, and nothing else.
#[tokio::test(start_paused = true)]
async fn the_meter_counts_agents_requests_apart() {
    let limits = RequestLimits::new(10);
    drop(limits.turn(&at(0, 1)).await.unwrap());
    let charge = charged(Arc::new(Account::new(None)), limits.without_turn(None));
    charge.await.unwrap();
    charged(Arc::new(Account::agent(None)), async {
        drop(limits.turn(&at(0, 2)).await.unwrap());
        limits.without_turn(None).await.unwrap();
    })
    .await;
    assert_eq!((limits.recent(), limits.recent_agents()), (4, 2));
    tokio::time::advance(METER_WINDOW).await;
    assert_eq!((limits.recent(), limits.recent_agents()), (0, 0));
}
