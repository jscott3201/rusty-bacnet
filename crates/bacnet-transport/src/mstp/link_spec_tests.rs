//! [`MstpLink`](crate::link::MstpLink) builds the transport the MS/TP
//! endpoint builder builds (#2928): the same defaults, the same checks in
//! the same order.

use std::sync::Arc;
use std::time::Duration;

use crate::link::{LinkNode, LinkSpec, MstpLink};
use crate::mstp::{
    Echo, LoopbackSerial, MstpConfig, MstpExecutionMode, MstpThreadConfig, MstpTransport,
};

/// The defaults the endpoint builder has had: a device's, with the
/// station given.
fn builder_defaults(station: u8) -> MstpConfig {
    let link = MstpConfig::default();
    MstpConfig {
        this_station: station,
        max_master: 127,
        max_info_frames: 1,
        baud_rate: 9600,
        extended_frames: false,
        usage_timeout: link.usage_timeout,
        reply_timeout: link.reply_timeout,
        transmit_latency_pad: link.transmit_latency_pad,
    }
}

fn serial() -> LoopbackSerial {
    LoopbackSerial::pair().0
}

#[test]
fn the_defaults_are_the_endpoint_builder_s() {
    let open = MstpLink::new(serial(), 3)
        .open_now(LinkNode::silent())
        .unwrap();
    let by_hand = MstpTransport::new(serial(), builder_defaults(3))
        .with_execution_mode(MstpExecutionMode::default());
    assert_eq!(open.transport.config, by_hand.config);
    assert_eq!(open.transport.execution_mode, by_hand.execution_mode);
    assert_eq!(open.transport.local_mac, [3]);
}

#[test]
fn every_setter_reaches_the_transport() {
    let mode = MstpExecutionMode::DedicatedThread(MstpThreadConfig::default());
    let config = MstpConfig {
        this_station: 9,
        max_master: 31,
        max_info_frames: 4,
        baud_rate: 76_800,
        extended_frames: true,
        usage_timeout: Duration::from_millis(30),
        reply_timeout: Duration::from_millis(280),
        transmit_latency_pad: Duration::from_millis(2),
    };
    let link = MstpLink::new(serial(), 9)
        .max_master(31)
        .max_info_frames(4)
        .baud_rate(76_800)
        .extended_frames(true)
        .usage_timeout(Duration::from_millis(30))
        .reply_timeout(Duration::from_millis(280))
        .transmit_latency_pad(Duration::from_millis(2))
        .execution_mode(mode.clone());
    assert_eq!(link.config(), &config);
    // A whole configuration given at once is kept as given.
    let whole = MstpLink::from_config(serial(), config.clone()).execution_mode(mode.clone());
    assert_eq!(whole.config(), &config);
    let whole = whole.open_now(LinkNode::silent()).unwrap();
    assert_eq!(whole.transport.config, config);
    assert_eq!(whole.transport.execution_mode, mode);
    let open = link.open_now(LinkNode::silent()).unwrap();
    let by_hand = MstpTransport::new(serial(), config).with_execution_mode(mode);
    assert_eq!(open.transport.config, by_hand.config);
    assert_eq!(open.transport.execution_mode, by_hand.execution_mode);
    assert_eq!(open.transport.local_mac, by_hand.local_mac);
}

/// `validate` and `open_now` refuse what `MstpConfig::validate` and the
/// port's echo setting refuse, with their text, the configuration first.
#[test]
fn the_refusals_are_the_transport_s_in_its_order() {
    let station_past_max = || MstpLink::new(serial(), 40).max_master(31);
    let expected = MstpConfig {
        max_master: 31,
        ..builder_defaults(40)
    }
    .validate()
    .unwrap_err();
    let refused = station_past_max().validate(LinkNode::silent()).unwrap_err();
    assert_eq!(refused.to_string(), expected.to_string());
    let opened = station_past_max()
        .open_now(LinkNode::silent())
        .err()
        .unwrap();
    assert_eq!(opened.to_string(), expected.to_string());

    let no_grace = Echo::Full {
        grace: Duration::ZERO,
    };
    let echo_error = no_grace.validate().unwrap_err();
    let refused = MstpLink::new(serial().with_echo(no_grace), 3)
        .validate(LinkNode::silent())
        .unwrap_err();
    assert_eq!(refused.to_string(), echo_error.to_string());

    // Both wrong: the configuration's refusal comes first.
    let both = MstpLink::new(serial().with_echo(no_grace), 40)
        .max_master(31)
        .validate(LinkNode::silent())
        .unwrap_err();
    assert_eq!(both.to_string(), expected.to_string());
}

#[test]
fn the_handles_are_the_transport_s_own() {
    let open = MstpLink::new(serial(), 3)
        .open_now(LinkNode::silent())
        .unwrap();
    let diagnostics = open.handles.mstp.expect("an MS/TP link has diagnostics");
    assert!(Arc::ptr_eq(
        &diagnostics.counters,
        &open.transport.diagnostics.counters
    ));
    let tap = open.handles.frame_tap.expect("an MS/TP link has a tap");
    let _frames = tap.subscribe();
    assert!(open.transport.frame_tap().is_active());
    assert!(open.handles.bip.is_none());
    assert!(open.handles.sc.is_none());
}

#[test]
fn a_binding_is_checked_against_this_station() {
    let link = MstpLink::new(serial(), 3);
    assert_eq!(link.binding_reference(), Some(3));
    assert_eq!(MstpLink::<LoopbackSerial>::peer_mac(&9).as_slice(), [9]);
}
