//! A claim to an instance that comes while [`place_instance`] or
//! [`Client::confirm_among`] asks the claims it knew: the place isn't given
//! on the first one's answer (#3268). Station 3 answers as N and claims it
//! alone at first, station 2 claims it later.

use std::time::Duration;

use bacnet_types::enums::ConfirmedServiceChoice;
use tokio::time::sleep;

use super::contest_tests::{Lab, SETTINGS};
use super::raw_place::{Gate, Look, Placement, Withheld, place_instance};
use super::routed_tests::Routed;
use super::test_bus::{N, at, mac, requests, settle, who_is};
use super::*;
use crate::client::{RESOLVE_WAIT, Scope};

const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;
const SECOND: Duration = Duration::from_secs(1);

/// Place N by one Who-Is on this network and the questions, station 3's
/// held back for two seconds after that: `meanwhile` comes in the first.
async fn place_while(
    lab: &Lab,
    gate: Gate<'_>,
    meanwhile: impl FnOnce(),
) -> Result<Placement, Withheld> {
    let look = Look {
        scope: Scope::Local,
        wait: RESOLVE_WAIT,
    };
    let (low, limits) = (lab.client.low_level(), lab.client.limits());
    let busy = lab.busy(3).await;
    let (placed, ()) = tokio::join!(
        place_instance(low, limits, N, None, Some(look), gate),
        async {
            sleep(SECOND).await;
            assert_eq!(requests(&lab.sent, READ, 3), 0, "the question waits");
            meanwhile();
            sleep(SECOND).await;
            drop(busy);
        }
    );
    placed
}

/// The later claim leaves it ambiguous, naming both, and isn't asked. With
/// no such claim, or for station 3 announcing itself again, it is placed.
#[tokio::test(start_paused = true)]
async fn a_claim_while_the_first_is_asked_is_ambiguous() {
    for claim in ["another", "none", "its own again"] {
        let lab = Lab::new(SETTINGS[1]).await;
        let placement = place_while(&lab, &|_| None, || match claim {
            "another" => lab.claims(),
            "none" => {}
            _ => lab.bus.i_am(3, N),
        });
        let placement = placement.await.unwrap();
        assert_eq!(placement.asked, [(at(3), Answer::Is(N))], "{claim}");
        assert_eq!(requests(&lab.sent, READ, 2), 0, "{claim}");
        assert_eq!(who_is(&lab.sent), 1, "{claim}");
        let said = placement.refusal("1001", &|at| at.to_string());
        if claim != "another" {
            assert_eq!((said, placement.placed.unwrap()), (None, at(3)), "{claim}");
            continue;
        }
        assert!(
            matches!(&placement.placed, Err(OpsError::Ambiguous { instance: N, candidates })
                if *candidates == [at(2), at(3)]),
            "{placement:?}"
        );
        assert_eq!(
            said.unwrap(),
            "device 1001 answered at 10.0.0.3:47808, and 10.0.0.2:47808 claimed it since, which \
             wasn't asked: nothing was sent on; name one by its address"
        );
        lab.stop().await;
    }
}

/// A claim that a front end's gate refuses is told of in the gate's own
/// words, as before the questions, though the first was asked by then.
#[tokio::test(start_paused = true)]
async fn a_later_claim_the_gate_refuses_is_withheld() {
    let lab = Lab::new(SETTINGS[1]).await;
    let gate = |claim: &DeviceAddress| (*claim == at(2)).then(|| "not there".to_string());
    let withheld = place_while(&lab, &gate, || lab.claims()).await.unwrap_err();
    assert_eq!((withheld.at, withheld.why.as_str()), (at(2), "not there"));
    assert_eq!(requests(&lab.sent, READ, 3), 1);
    assert_eq!(requests(&lab.sent, READ, 2), 0);
    lab.stop().await;
}

/// A row registered by hand gives the place, whatever is announced while
/// the other claims are asked.
#[tokio::test(start_paused = true)]
async fn a_registered_row_is_contested_by_no_later_claim() {
    let lab = Lab::new(SETTINGS[1]).await;
    let low = lab.client.low_level();
    low.add_device(N, &mac(3)).await.unwrap();
    // Nobody answers there, for three seconds.
    lab.bus.i_am(4, N);
    settle().await;
    let place = place_instance(low, lab.client.limits(), N, None, None, &|_| None);
    let (placement, ()) = tokio::join!(place, async {
        sleep(SECOND).await;
        lab.claims();
    });
    let placement = placement.unwrap();
    assert_eq!(placement.placed.as_ref().unwrap(), &at(3));
    placement.uncontested(low).await.unwrap();
    lab.stop().await;
}

/// A later claim is found by a caller that waits before it uses the place,
/// each time it looks, and with nothing sent.
#[tokio::test(start_paused = true)]
async fn a_place_is_looked_at_again_by_its_caller() {
    let lab = Lab::new(SETTINGS[1]).await;
    let low = lab.client.low_level();
    let placement = place_while(&lab, &|_| None, || {}).await.unwrap();
    let sent = lab.sent.len();
    placement.uncontested(low).await.unwrap();
    sleep(SECOND * 60).await;
    lab.bus.i_am(3, N);
    lab.burst();
    settle().await;
    placement.uncontested(low).await.unwrap();
    lab.bus.i_am(2, N);
    settle().await;
    let contested = placement.uncontested(low).await.unwrap_err();
    assert!(
        matches!(&contested, OpsError::Ambiguous { candidates, .. }
            if *candidates == [at(2), at(3)]),
        "{contested:?}"
    );
    assert_eq!(lab.sent.len(), sent);
    lab.stop().await;
}

/// [`Client::confirm_among`] asks the claims its caller names alone, which
/// a policy let pass, but it knows of a later one: ambiguous, naming both,
/// with nothing sent there. For a device named on a network, a claim on
/// another one is another device's.
#[tokio::test(start_paused = true)]
async fn a_later_claim_is_known_to_a_caller_that_names_the_claims() {
    for (network, contests) in [(None, true), (Some(3), true), (Some(2), false)] {
        let what = format!("{network:?}");
        let lab = Routed::new(|near| near.port(1)).await;
        let station = |n: u8| DeviceAddress::new(3, &mac(n)).unwrap();
        lab.near.i_am_from(254, Some((3, &mac(6))), N);
        settle().await;
        let busy = lab.client.limits().turn(&station(6)).await.unwrap();
        let claims = [station(6)];
        let named = network.map(|_| 3);
        let (placed, ()) = tokio::join!(lab.client.confirm_among(N, named, &claims), async {
            settle().await;
            let from = network.unwrap_or(2);
            lab.near.i_am_from(254, Some((from, &mac(9))), N);
            settle().await;
            drop(busy);
        });
        assert_eq!(requests(&lab.sent, READ, 254), 1, "{what}");
        if contests {
            let later = DeviceAddress::new(network.unwrap_or(2), &mac(9)).unwrap();
            let mut claims = [station(6), later];
            claims.sort();
            assert!(
                matches!(&placed, Err(OpsError::Ambiguous { instance: N, candidates })
                    if *candidates == claims),
                "{what}: {placed:?}"
            );
        } else {
            assert_eq!(placed.unwrap(), station(6), "{what}");
        }
        assert_eq!(who_is(&lab.sent), 0, "{what}");
        lab.stop().await;
    }
}
