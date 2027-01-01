//! The worker on its own: the hub's settings for the list, rows as hub
//! points, how a snapshot reads as a row's source, the log's lines, and
//! how a row's samples are written out.

use std::time::UNIX_EPOCH;

use bacnet_client::client::BACnetClient;
use bacnet_client::discovery::RoutedDeviceConfig;
use bacnet_ops::format::RawRow;
use bacnet_ops::watch::Via;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{EngineeringUnits, ObjectType, PropertyIdentifier, Segmentation};
use bacnet_types::primitives::{BACnetTimeStamp, ObjectIdentifier, PropertyValue};

use super::*;
use crate::tui::watched::Sample;

fn ai(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap()
}

/// The list's settings are a valid hub, at the bounds of the options too:
/// a 10 s lifetime, a 1 s poll interval, a long request budget.
#[test]
fn the_list_settings_make_a_valid_hub() {
    let defaults = hub_options(&WatchOptions::default());
    assert!(defaults.validate().is_ok());
    assert_eq!(defaults.missing, MissingDevice::Fail);
    assert_eq!(defaults.reads, Reads::value());
    assert_eq!(defaults.renewal_margin, DEFAULT_REQUEST_BUDGET * 2);
    for (lifetime, poll, budget) in [(10, 1, 24), (28_800, 3_600, 8), (300, 10, 600)] {
        let options = WatchOptions {
            lifetime,
            poll_every: Duration::from_secs(poll),
            workspace: None,
            request_budget: Duration::from_secs(budget),
        };
        let hub = hub_options(&options);
        assert!(hub.validate().is_ok(), "{options:?}: {:?}", hub.validate());
        assert_eq!(hub.lifetime.secs(), lifetime);
    }
}

/// Present_Value follows the object (SubscribeCOV); any other property is
/// a property watch; the hub's point follows the row's device instance on
/// its network (#2795).
#[test]
fn rows_map_to_hub_points() {
    let mut point = Point {
        device: 2001,
        network: Some(2),
        object: ai(1),
        property: PropertyIdentifier::PRESENT_VALUE,
    };
    assert_eq!(hub_point(&point).watched, Watched::Object);
    point.property = PropertyIdentifier::STATUS_FLAGS;
    let hub = hub_point(&point);
    assert_eq!(
        hub.watched,
        Watched::Property {
            property: PropertyIdentifier::STATUS_FLAGS,
            index: None,
        }
    );
    let follows = Binding::Follows {
        instance: 2001,
        network: Some(2),
    };
    assert_eq!((hub.device, hub.object), (follows, ai(1)));
}

fn snapshot(source: Option<hub::Source>, why: Option<Why>, note: Option<&str>) -> Snapshot {
    Snapshot {
        source,
        why,
        note: note.map(str::to_string),
        ..Snapshot::default()
    }
}

/// The hub's reasons read as the list has always shown them, and a poll's
/// error, which only changes the note, doesn't change the source.
#[test]
fn a_snapshot_reads_as_the_row_source() {
    let poll = Some(hub::Source::Poll);
    let cov = Some(hub::Source::Cov);
    let cases = [
        (snapshot(None, None, None), None),
        (
            snapshot(Some(hub::Source::Cov), None, None),
            Some(Source::Cov { lifetime: 60 }),
        ),
        (
            snapshot(poll, Some(Why::Refused("rejected".into())), Some("timeout")),
            Some(Source::Polled("COV refused: rejected".into())),
        ),
        (
            snapshot(poll, Some(Why::NoAnswer("timeout".into())), None),
            Some(Source::Polled("no answer: timeout".into())),
        ),
        (
            snapshot(poll, Some(Why::Unanswered), Some("timeout")),
            Some(Source::Polled(
                "the device answers, but not for this point".into(),
            )),
        ),
        (
            snapshot(poll, Some(Why::Lapsed(Some("timeout".into()))), None),
            Some(Source::Polled("renewal failed: timeout".into())),
        ),
        (
            snapshot(poll, Some(Why::Lapsed(None)), None),
            Some(Source::Polled("renewal stopped".into())),
        ),
        (
            snapshot(
                None,
                Some(Why::Missing),
                Some("device 7 is not in the device table"),
            ),
            Some(Source::Failed("device 7 is not in the device table".into())),
        ),
        // A device that answers elsewhere now: the row fails, saying where.
        (
            snapshot(
                poll,
                Some(Why::Moved {
                    to: bacnet_ops::DeviceAddress::local(&[9]).unwrap(),
                }),
                Some("the device answers at mstp:9 now; watch it there"),
            ),
            Some(Source::Failed(
                "the device answers at mstp:9 now; watch it there".into(),
            )),
        ),
        // Another device at the address now: the row fails, naming both.
        (
            snapshot(
                poll,
                Some(Why::Replaced {
                    watched: 1001,
                    found: Some(1002),
                }),
                Some("device 1002 answers at mstp:9 now, not device 1001"),
            ),
            Some(Source::Failed(
                "device 1002 answers at mstp:9 now, not device 1001".into(),
            )),
        ),
        // Notifications naming a sender that can't be told apart: polled.
        (
            snapshot(poll, Some(Why::ForeignSender { sender: 1002 }), None),
            Some(Source::Polled(
                "notifications name device 1002, which can't be told apart".into(),
            )),
        ),
        // Its device silent, or its object once the device is back: still
        // subscribed.
        (
            snapshot(cov, Some(Why::NoAnswer("timeout".into())), Some("timeout")),
            Some(Source::Cov { lifetime: 60 }),
        ),
        (
            snapshot(cov, Some(Why::Unanswered), Some("timeout")),
            Some(Source::Cov { lifetime: 60 }),
        ),
        // Between the steps of a change: no source yet.
        (snapshot(poll, None, Some("timeout")), None),
        (
            snapshot(Some(hub::Source::Cov), Some(Why::Refused("x".into())), None),
            None,
        ),
    ];
    for (snapshot, expected) in cases {
        assert_eq!(source_of(&snapshot, 60), expected, "{snapshot:?}");
    }
}

/// The log keeps the device a plain instance; a routed one's network has
/// its own column, last, empty on this network.
#[test]
fn a_log_line_puts_a_routed_device_network_in_its_own_column() {
    let mut written = Written {
        shown: Sample {
            value: Ok("72.5 °F".into()),
            number: Some(72.5),
            flags: None,
            at: std::time::Instant::now(),
        },
        logged: Ok("72.5".into()),
        source: "polled",
        time: 7,
    };
    let mut point = Point {
        device: 2001,
        network: Some(2),
        object: ai(1),
        property: PropertyIdentifier::PRESENT_VALUE,
    };
    let line = csv_line(&point, &written);
    assert_eq!(line, "7,2001,analog-input 1,present-value,72.5,,polled,2");
    assert_eq!(
        csv::HEADER.split(',').count(),
        line.split(',').count(),
        "a field per header column"
    );
    point.network = None;
    written.source = "cov";
    let line = csv_line(&point, &written);
    assert_eq!(line, "7,2001,analog-input 1,present-value,72.5,,cov,");
}

fn encoded(value: &PropertyValue) -> bytes::Bytes {
    let mut buf = bytes::BytesMut::new();
    bacnet_encoding::primitives::encode_property_value(&mut buf, value).unwrap();
    buf.freeze()
}

fn present_value(value: f32) -> RawRow {
    (
        PropertyIdentifier::PRESENT_VALUE,
        Ok(encoded(&PropertyValue::Real(value))),
    )
}

/// A sample of `values` that came `after` the test's start.
fn sample(values: Result<Vec<RawRow>, String>, via: Via, after: Duration) -> hub::Sample {
    hub::Sample {
        values,
        via,
        at: tokio::time::Instant::now() + after,
        time: UNIX_EPOCH + Duration::from_secs(1) + after,
    }
}

/// AI 1's first read: 70 °F, named.
fn first_read() -> hub::Sample {
    let units = EngineeringUnits::DEGREES_FAHRENHEIT.to_raw();
    let rows = vec![
        present_value(70.0),
        (
            PropertyIdentifier::UNITS,
            Ok(encoded(&PropertyValue::Enumerated(units))),
        ),
        (
            PropertyIdentifier::OBJECT_NAME,
            Ok(encoded(&PropertyValue::CharacterString("Zone".into()))),
        ),
    ];
    sample(Ok(rows), Via::First, Duration::ZERO)
}

fn notified(value: f32, after_ms: u64) -> hub::Sample {
    sample(
        Ok(vec![present_value(value)]),
        Via::Notification,
        Duration::from_millis(after_ms),
    )
}

fn ai1_value() -> Point {
    Point {
        device: 2001,
        network: None,
        object: ai(1),
        property: PropertyIdentifier::PRESENT_VALUE,
    }
}

/// What each written sample shows, and how it came.
fn shown(taken: &Taken) -> Vec<(String, &'static str)> {
    taken
        .written
        .iter()
        .map(|w| (w.shown.value.clone().unwrap(), w.source))
        .collect()
}

/// #2167: the device notifies as it takes the subscription, before the hub
/// hands the first read on. The notification waits for the read's units
/// and follows it, so the row ends on the newer value, with its units, and
/// the log gets both in order.
#[tokio::test(start_paused = true)]
async fn a_notification_before_the_first_read_shows_with_units_once_it_lands() {
    let mut writer = Writer::new(ai1_value());
    let mut taken = Taken::default();
    writer.take(notified(70.2, 10), false, &mut taken);
    assert!(taken.written.is_empty(), "{:?}", taken.written);
    writer.take(first_read(), false, &mut taken);
    assert_eq!(
        taken.details,
        [Details {
            name: Some("Zone".into()),
            units: Some("degrees-fahrenheit".into()),
        }]
    );
    assert_eq!(
        shown(&taken),
        [("70 °F".into(), "cov"), ("70.2 °F".into(), "cov")]
    );
    // The tick sorts by arrival: the notification stays last.
    assert!(taken.written[0].shown.at < taken.written[1].shown.at);
    assert_eq!(
        csv_line(&ai1_value(), &taken.written[1]),
        "1010,2001,analog-input 1,present-value,70.2,,cov,"
    );
    // Later ones go out at once.
    let mut later = Taken::default();
    writer.take(notified(71.0, 20), false, &mut later);
    assert_eq!(shown(&later), [("71 °F".into(), "cov")]);
}

/// A first read that failed has no value to show and no units to give:
/// what waited for it goes out as it is.
#[tokio::test(start_paused = true)]
async fn a_failed_first_read_lets_what_waited_out_without_units() {
    let mut writer = Writer::new(ai1_value());
    let mut taken = Taken::default();
    writer.take(notified(70.2, 10), false, &mut taken);
    let failed = sample(Err("timeout".into()), Via::First, Duration::ZERO);
    writer.take(failed, false, &mut taken);
    assert!(taken.details.is_empty());
    assert_eq!(shown(&taken), [("70.2".into(), "cov")]);
}

/// A later start's read that fails keeps the units the first one found.
#[tokio::test(start_paused = true)]
async fn a_failed_later_read_keeps_the_units() {
    let mut writer = Writer::new(ai1_value());
    let mut taken = Taken::default();
    writer.take(first_read(), false, &mut taken);
    let failed = sample(Err("timeout".into()), Via::First, Duration::from_secs(1));
    writer.take(failed, true, &mut taken);
    writer.take(notified(72.0, 2_000), false, &mut taken);
    assert_eq!(
        shown(&taken),
        [("70 °F".into(), "cov"), ("72 °F".into(), "cov")]
    );
}

/// A start over without its first read seen (lost to a reader that fell
/// behind) lets what waits out, and nothing waits after; a poll ends the
/// wait too, after what waited.
#[tokio::test(start_paused = true)]
async fn a_start_over_without_its_read_lets_what_waited_out() {
    let mut writer = Writer::new(ai1_value());
    let mut taken = Taken::default();
    writer.take(notified(70.2, 10), false, &mut taken);
    writer.release(false, &mut taken);
    writer.take(notified(70.4, 20), false, &mut taken);
    assert_eq!(
        shown(&taken),
        [("70.2".into(), "cov"), ("70.4".into(), "cov")]
    );

    let mut writer = Writer::new(ai1_value());
    let mut taken = Taken::default();
    writer.take(notified(70.2, 10), false, &mut taken);
    let poll = sample(
        Ok(vec![present_value(70.6)]),
        Via::Poll,
        Duration::from_secs(10),
    );
    writer.take(poll, true, &mut taken);
    assert_eq!(
        shown(&taken),
        [("70.2".into(), "cov"), ("70.6".into(), "polled")]
    );
    // A first read that comes after all still sets the units, though its
    // value is older than the poll's.
    writer.take(first_read(), true, &mut taken);
    writer.take(notified(71.0, 20_000), false, &mut taken);
    assert_eq!(
        shown(&taken)[2..],
        [("71 °F".into(), "cov")],
        "{:?}",
        shown(&taken)
    );
}

/// A later start (a failed renewal subscribing again) hands its read on
/// after the new subscription's notification, maybe ticks later: the read
/// gives the details but never shows as the newer value, so the screen,
/// the history and the log stay in order.
#[tokio::test(start_paused = true)]
async fn a_later_start_read_older_than_what_shows_gives_only_its_details() {
    let mut writer = Writer::new(ai1_value());
    let mut taken = Taken::default();
    writer.take(first_read(), false, &mut taken);
    writer.take(notified(72.0, 2_010), false, &mut taken);
    let mut later = Taken::default();
    let mut again = first_read();
    again.at += Duration::from_secs(2);
    again.values = Ok(vec![present_value(71.5)]);
    writer.take(again, false, &mut later);
    assert_eq!(
        shown(&taken),
        [("70 °F".into(), "cov"), ("72 °F".into(), "cov")]
    );
    // One ending at the same instant as the newest value counts as older.
    let mut tie = first_read();
    tie.at += Duration::from_millis(2_010);
    writer.take(tie, false, &mut later);
    assert!(later.written.is_empty(), "{:?}", later.written);
    assert_eq!(later.details.len(), 2);
    // A read newer than what shows is written as usual.
    let mut newer = first_read();
    newer.at += Duration::from_secs(3);
    writer.take(newer, false, &mut later);
    assert_eq!(shown(&later), [("70 °F".into(), "cov")]);
}

/// A session that ends with notifications still waiting for the first
/// read lets them out (a removed row counts them as dropped instead).
#[tokio::test(start_paused = true)]
async fn what_waits_at_the_end_goes_out() {
    let mut writer = Writer::new(ai1_value());
    let mut taken = Taken::default();
    writer.take(notified(70.2, 10), false, &mut taken);
    writer.take(notified(70.4, 20), false, &mut taken);
    assert_eq!(writer.held(), 2);
    writer.release(false, &mut taken);
    assert_eq!(writer.held(), 0);
    assert_eq!(taken.written.len(), 2);
}

/// What waits is bounded like the stream: the oldest go, counted.
#[tokio::test(start_paused = true)]
async fn what_waits_for_the_first_read_is_bounded() {
    let mut writer = Writer::new(ai1_value());
    let mut taken = Taken::default();
    for step in 0..PENDING_PER_ROW as u64 + 2 {
        writer.take(notified(60.0 + step as f32, 10 + step), false, &mut taken);
    }
    assert_eq!(taken.dropped, 2);
    writer.take(first_read(), false, &mut taken);
    assert_eq!(taken.written.len(), PENDING_PER_ROW + 1);
    assert_eq!(taken.written[1].shown.value.as_deref(), Ok("62 °F"));
}

/// The last row of a routed device is removed: the notices, which name it with
/// its network, do so no more.
#[tokio::test(start_paused = true)]
async fn a_routed_device_without_rows_leaves_the_notice() {
    let (_inbox, inbound) = mpsc::channel(1);
    let transport = TestTransport::builder()
        .local_mac(&[10, 0, 0, 1, 0xBA, 0xC0])
        .inbound(inbound)
        .build();
    let client = BACnetClient::generic_builder().transport(transport);
    let client = Arc::new(client.build().await.unwrap());
    let routed = RoutedDeviceConfig {
        instance: 700,
        router_mac: vec![7],
        remote_network: 2,
        remote_mac: vec![5],
        max_apdu_length: 1476,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        max_segments_accepted: None,
    };
    client.add_routed_device(routed).await.unwrap();
    client.add_device(701, &[8]).await.unwrap();
    let rate = Arc::new(RequestLimits::new(0));
    let options = WatchOptions::default();
    let (hub, style) = hub(&Client::new(client, rate), &options).unwrap();
    let (sink, _events) = EventSink::channel(8);
    let mut state = State {
        sink: &sink,
        options: &options,
        hub,
        style,
        rows: BTreeMap::new(),
        lagged: 0,
        csv: None,
        closing: Vec::new(),
        outbox: VecDeque::new(),
        stats: WatchStats::default(),
        restarts: Restarts::default(),
    };
    let at = DeviceAddress::local(&[7]).unwrap();
    for (row, device, network) in [(1, 700, Some(2)), (2, 701, None)] {
        let point = Point {
            device,
            network,
            ..ai1_value()
        };
        state.add(row, point, Some(at.clone()));
    }
    assert_eq!(state.rows.len(), 2);
    let told = |state: &mut State<'_, _>, devices: &[&str]| {
        let time = BACnetTimeStamp::SequenceNumber(1);
        let devices = devices
            .iter()
            .map(|device| (device.to_string(), time.clone()));
        state.restarts.told(devices.collect(), Instant::now())
    };
    let both = "2 devices restarted, commands may be lost: 701, 2:700";
    assert_eq!(told(&mut state, &["2:700", "701"]).unwrap(), both);
    state.remove(1);
    let both = "2 devices restarted, commands may be lost: 9, 701";
    assert_eq!(told(&mut state, &["9"]).unwrap(), both);
    state.rows.clear();
    state.hub.shutdown(CANCEL_WAIT).await;
}
