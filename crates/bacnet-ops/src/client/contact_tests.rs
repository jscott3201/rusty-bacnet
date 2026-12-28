//! What a hub learns of a device from one of its requests, on requests that
//! end as told (#3188).

use std::time::Duration;

use bacnet_types::error::{RemoteError, SegmentationError};

use super::*;

/// A router on the client's own link.
fn router(last: u8) -> MacAddr {
    MacAddr::from_slice(&[10, 0, 0, last, 0xBA, 0xC0])
}

/// A device's answer to one of the hub's requests, an error of its own too,
/// ends the doubt and shows the way that request went. One that never got
/// there says nothing of either: the client failed it, or it was too long
/// for the link, the path or the device.
#[tokio::test(start_paused = true)]
async fn only_an_answer_says_something_of_the_device() {
    let device = DeviceAddress::new(5, &[1]).unwrap();
    let limits = RequestLimits::new(0);
    let (limit, length) = (480, 500);
    let segments = SegmentationError::TooManySegments { segments: 300 };
    let unsent = [
        Error::SendTooLong { length, limit },
        Error::RoutedPathTooLong { dnet: 5 },
        Error::Segmentation(segments),
        Error::UnknownDevice {
            device: device.to_string(),
        },
    ];
    let reason = bacnet_types::enums::RejectReason::OTHER;
    let refused = Error::Remote(RemoteError::Reject { reason });
    let ends = unsent.map(|error| (Err(error), false));
    for (end, answers) in ends
        .into_iter()
        .chain([(Ok(()), true), (Err(refused), true)])
    {
        let contact = Arc::new(Contact::new(device.clone(), NonZeroU8::MIN));
        contact.doubt();
        contact.learn(&router(9));
        let what = format!("{end:?}");
        let mut end = Some(end);
        let request = in_turns(&limits, &device, || {
            takes_router(&device, &router(8));
            std::future::ready(end.take().expect("it goes once"))
        });
        let _ = Job::new(Arc::clone(&contact), Kind::Usual)
            .run(request)
            .await;
        assert_eq!(contact.in_doubt(), !answers, "{what}");
        let way = if answers { 8 } else { 9 };
        assert_eq!(contact.router(), Some(router(way)), "{what}");
    }
}

/// Units follow each other to another device there. A request in one turn
/// that was to have all three attempts goes with the one that the device
/// needs, and says so. One that goes in turns has the others in its next.
#[tokio::test(start_paused = true)]
async fn an_ask_is_cut_short_only_if_it_has_no_other_turn() {
    let one = Duration::from_secs(1);
    let limits = Arc::new(RequestLimits::new(0));
    let [device, other] = [1, 2].map(|n| DeviceAddress::new(5, &[n]).unwrap());
    let units = [(); 2].map(|()| {
        let (limits, other) = (Arc::clone(&limits), other.clone());
        tokio::spawn(async move {
            loop {
                let unit = async {
                    let turn = limits.turn(&other).await.unwrap();
                    tokio::time::sleep(one / 10).await;
                    drop(turn);
                };
                limits.together(&other, 9 * one, unit).await;
            }
        })
    });
    tokio::time::sleep(one).await;
    let budget = NonZeroU8::new(3).unwrap();
    for (attempts, sent) in [(Attempts::InOne, 1), (Attempts::Budget, 3)] {
        let contact = Arc::new(Contact::new(device.clone(), budget));
        let tries = contact.tries.clone();
        let mut asked = 0;
        let request = in_turns(&limits, &device, || {
            asked += 1;
            async move {
                tokio::time::sleep(one).await;
                Err::<(), _>(Error::Timeout(one))
            }
        });
        let job = Job::new(contact, Kind::Usual);
        let end = job.run(tries.within(attempts, request)).await;
        assert!(end.is_err());
        assert_eq!((asked, job.cut_short()), (sent, sent == 1), "{attempts:?}");
    }
    for unit in units {
        unit.abort();
    }
}

/// A request goes the way announced last, and the way of the last answer in
/// turn with that, as long as none is answered. An answer or an announcement
/// ends that. A request by the client's row, or one after it was looked up
/// twice, is no try of the other way.
#[test]
fn an_announced_way_and_the_answered_one_are_tried_in_turn() {
    let contact = unheard();
    let goes = |n: u8| {
        for _ in 0..2 {
            assert_eq!(contact.kept(Kind::Usual), Some(router(n)));
        }
    };
    let missed = || contact.missed(Kind::Usual);
    contact.learn(&router(1));
    goes(1);
    missed();
    goes(1);
    contact.answered();
    for n in [2, 3] {
        contact.learn(&router(n));
        for way in [n, 1, n] {
            goes(way);
            missed();
            missed();
        }
    }
    goes(1);
    contact.goes_by(&router(7));
    missed();
    goes(1);
    missed();
    goes(3);
    missed();
    goes(1);
    contact.answered();
    assert_eq!(contact.router(), Some(router(1)));
    missed();
    goes(1);
}

/// What goes to a silent device beside its probes takes no turn of theirs,
/// but the first after an announcement. It has the two ways in turn too.
#[test]
fn what_goes_beside_the_probes_takes_none_of_their_turns() {
    let ways = |beside: [usize; 3]| {
        let contact = unheard();
        contact.learn(&router(1));
        contact.kept(Kind::Usual);
        contact.answered();
        contact.learn(&router(2));
        let goes = |kind| {
            let way = contact.kept(kind).unwrap();
            contact.missed(kind);
            way[3]
        };
        let turns = beside.map(|count| {
            let others: Vec<_> = (0..count).map(|_| goes(Kind::Beside)).collect();
            (others, goes(Kind::Quiet))
        });
        (turns, contact.ways())
    };
    let (none, one, four) = (vec![], vec![2], vec![2, 1, 2, 1]);
    let turns = [(none.clone(), 2), (none.clone(), 1), (none.clone(), 2)];
    assert_eq!(ways([0, 0, 0]), (turns, 2));
    // The first request goes the announced way, and the next the other.
    let turns = [(one, 1), (none.clone(), 2), (none.clone(), 1)];
    assert_eq!(ways([1, 0, 0]), (turns, 2));
    let turns = [(four, 1), (none.clone(), 2), (none.clone(), 1)];
    assert_eq!(ways([4, 0, 0]), (turns, 2));
    let turns = [(none, 2), (vec![1, 2, 1], 1), (vec![1], 2)];
    assert_eq!(ways([0, 3, 1]), (turns, 2));
}

/// A contact of a device nobody has heard yet.
fn unheard() -> Contact {
    let device = DeviceAddress::new(5, &[1]).unwrap();
    Contact::new(device, NonZeroU8::MIN)
}
