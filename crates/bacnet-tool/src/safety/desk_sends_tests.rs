//! The desk lets the limits know what became of its requests to a device
//! behind a router (#3270): one that isn't answered, though it was out for
//! less than a second, has the next own request to that device give way.

use bacnet_client::discovery::RoutedDeviceConfig;
use bacnet_ops::limits::TogetherError;
use bacnet_types::enums::Segmentation;

use super::*;

/// Station `station` of network 5, behind the router at `A`.
fn there(station: u8) -> DeviceAddress {
    DeviceAddress::new(5, &[station]).unwrap()
}

/// The scripted device at station 1, and our write of 5 to it, as it was
/// planned.
async fn planned(desk: &mut Desk) -> (Lab, Preview) {
    let lab = lab().await;
    let row = RoutedDeviceConfig {
        instance: DEVICE,
        router_mac: A.to_vec(),
        remote_network: 5,
        remote_mac: vec![1],
        max_apdu_length: 1476,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        max_segments_accepted: None,
    };
    lab.client.add_routed_device(row).await.unwrap();
    let specs = [spec(there(1))];
    let preview = desk.prepare(&lab.client, &lab.rate, &Armed, &specs, false, false);
    let preview = preview.await.unwrap();
    (lab, preview)
}

/// The device answers no write and no read of its slots from now on.
fn falls_silent(lab: &Lab) {
    lab.slots.lock().unwrap().insert(A.to_vec(), Vec::new());
}

/// The order in which one more own request to the desk's device and two
/// units there go, that all come now, a unit first. After an answer the own one takes its
/// turn between the units; without one it waits for both.
async fn next(rate: &RequestLimits) -> Vec<&'static str> {
    let went = Mutex::new(Vec::new());
    let goes = async |name, station| {
        let turn = rate.turn(&there(station)).await?;
        went.lock().unwrap().push(name);
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(turn);
        Ok::<(), TogetherError>(())
    };
    let unit = async |station| {
        let longest = Duration::from_secs(1);
        let device = there(station);
        rate.together(&device, longest, goes("unit", station)).await
    };
    let (two, own, three) = tokio::join!(unit(2), goes("own", 1), unit(3));
    two.and(own).and(three).unwrap();
    went.into_inner().unwrap()
}

const HEARD: [&str; 3] = ["unit", "own", "unit"];
const SILENT: [&str; 3] = ["unit", "unit", "own"];

#[tokio::test(start_paused = true)]
async fn a_write_tells_whether_it_was_answered() {
    for expected in [HEARD, SILENT] {
        let dir = tempfile::tempdir().unwrap();
        let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
        let (lab, preview) = planned(&mut desk).await;
        if expected == SILENT {
            falls_silent(&lab);
        }
        let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
        let acked = done[0].outcome == Outcome::Ack;
        assert_eq!(acked, expected == HEARD, "{done:?}");
        assert_eq!(next(&lab.rate).await, expected);
    }
}

/// The same for a revert: the read of the slot goes unanswered.
#[tokio::test(start_paused = true)]
async fn a_revert_tells_whether_its_read_was_answered() {
    for expected in [HEARD, SILENT] {
        let dir = tempfile::tempdir().unwrap();
        let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
        let (lab, preview) = planned(&mut desk).await;
        let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
        assert_eq!(done[0].outcome, Outcome::Ack, "{done:?}");
        if expected == SILENT {
            falls_silent(&lab);
        }
        let done = desk.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
        let acked = done[0].outcome == Outcome::Ack;
        assert_eq!(acked, expected == HEARD, "{done:?}");
        assert_eq!(next(&lab.rate).await, expected);
    }
}
