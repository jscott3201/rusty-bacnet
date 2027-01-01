//! A watch's states and reasons as Python reads them (#2561): every
//! `State` by its name, and every `Why` as a `WatchReason`, its kind, the
//! fields that kind carries and its line of text, an address it names
//! shown in the link's form; and a restart of the device (#3233).

use bacnet_ops::DeviceAddress;
use bacnet_ops::target::AddressStyle;
use bacnet_ops::watch::{Binding, State, ToldBy, Why};

use super::{PyWatchReason, state_name, told_by_name};

/// A reason's kind, error, `to`, `watched`, `found`, `sender` and text.
type Fields = (
    &'static str,
    Option<String>,
    Option<String>,
    Option<u32>,
    Option<u32>,
    Option<u32>,
    String,
);

fn fields(reason: PyWatchReason) -> Fields {
    (
        reason.kind,
        reason.error,
        reason.to,
        reason.watched,
        reason.found,
        reason.sender,
        reason.text,
    )
}

fn text(text: &str) -> Option<String> {
    Some(text.to_owned())
}

#[test]
fn every_state_has_its_name_and_reason() {
    let why = Why::Missing;
    let states = [
        (State::Starting, "starting", false),
        (State::Subscribed, "subscribed", false),
        (State::Polled { why: why.clone() }, "polled", true),
        (State::Unreachable { why: why.clone() }, "unreachable", true),
        (State::Gone { why: why.clone() }, "gone", true),
    ];
    for (state, name, reason) in states {
        let (named, carried) = state_name(&state);
        assert_eq!(named, name);
        assert_eq!(carried, reason.then_some(&why), "{name}");
    }
}

#[test]
fn every_reason_is_decoded_with_what_its_kind_carries() {
    let at = "192.168.1.10:47808";
    let error = "BACnet reject: unrecognized-service".to_owned();
    let mstp = DeviceAddress::local(&[9]).unwrap();
    let bip = DeviceAddress::local(&[192, 168, 1, 20, 0xBA, 0xC0]).unwrap();
    let cases: [(Why, AddressStyle, Fields); 12] = [
        (
            Why::Refused(error.clone()),
            AddressStyle::Bip,
            (
                "refused",
                Some(error.clone()),
                None,
                None,
                None,
                None,
                format!("the device refused the subscription: {error}"),
            ),
        ),
        (
            Why::NoAnswer("timeout".into()),
            AddressStyle::Bip,
            (
                "no-answer",
                text("timeout"),
                None,
                None,
                None,
                None,
                "the device didn't answer the read or the subscription: timeout".into(),
            ),
        ),
        (
            Why::Unanswered,
            AddressStyle::Bip,
            (
                "unanswered",
                None,
                None,
                None,
                None,
                None,
                "the device answers, but not for this point".into(),
            ),
        ),
        (
            Why::Full("no space".into()),
            AddressStyle::Bip,
            (
                "full",
                text("no space"),
                None,
                None,
                None,
                None,
                "the device's subscription table was full: no space".into(),
            ),
        ),
        (
            Why::Lapsed(Some("timeout".into())),
            AddressStyle::Bip,
            (
                "lapsed",
                text("timeout"),
                None,
                None,
                None,
                None,
                "a renewal failed: timeout".into(),
            ),
        ),
        (
            Why::Lapsed(None),
            AddressStyle::Bip,
            (
                "lapsed",
                None,
                None,
                None,
                None,
                None,
                "the renewals stopped".into(),
            ),
        ),
        (
            Why::Missing,
            AddressStyle::Bip,
            (
                "missing",
                None,
                None,
                None,
                None,
                None,
                "no router to the device's network is known".into(),
            ),
        ),
        (
            Why::Moved { to: bip },
            AddressStyle::Bip,
            (
                "moved",
                None,
                text("192.168.1.20:47808"),
                None,
                None,
                None,
                "the device answers at 192.168.1.20:47808 now: watch the point there".into(),
            ),
        ),
        (
            Why::Moved { to: mstp },
            AddressStyle::Mstp,
            (
                "moved",
                None,
                text("mstp:9"),
                None,
                None,
                None,
                "the device answers at mstp:9 now: watch the point there".into(),
            ),
        ),
        (
            Why::Replaced {
                watched: 1234,
                found: Some(1235),
            },
            AddressStyle::Bip,
            (
                "replaced",
                None,
                None,
                Some(1234),
                Some(1235),
                None,
                format!("device 1235 answers at {at} now, not device 1234"),
            ),
        ),
        (
            Why::Replaced {
                watched: 1234,
                found: None,
            },
            AddressStyle::Bip,
            (
                "replaced",
                None,
                None,
                Some(1234),
                None,
                None,
                format!(
                    "another device answers at {at} now, not device 1234; it doesn't say which \
                     it is"
                ),
            ),
        ),
        (
            Why::ForeignSender { sender: 77 },
            AddressStyle::Bip,
            (
                "foreign-sender",
                None,
                None,
                None,
                None,
                Some(77),
                format!(
                    "its notifications name device 77, which can't be told from another \
                  device at {at}"
                ),
            ),
        ),
    ];
    let alone = Binding::At(DeviceAddress::local(&[9]).unwrap());
    for (why, style, expected) in cases {
        assert_eq!(
            fields(PyWatchReason::new(&why, &alone, at, style)),
            expected,
            "{why:?}"
        );
    }
    // What a device leaves open depends on what the point names.
    let exactly = Binding::Exactly {
        address: alone.address().unwrap().clone(),
        instance: 1234,
    };
    let follows = Binding::Follows {
        instance: 1234,
        network: None,
    };
    for (device, says) in [
        (follows, "doesn't name itself when asked"),
        (exactly, "didn't say whether it is device 1234"),
    ] {
        let why = PyWatchReason::new(&Why::Unconfirmed, &device, at, AddressStyle::Bip);
        assert_eq!(why.kind, "unconfirmed");
        assert!(why.text.starts_with(&format!("the device at {at} {says}")));
    }
}

#[test]
fn what_told_of_a_restart_has_a_name() {
    assert_eq!(told_by_name(ToldBy::Poll), "poll");
    assert_eq!(told_by_name(ToldBy::IAm), "i-am");
    let notified = told_by_name(ToldBy::RestartNotification);
    assert_eq!(notified, "restart-notification");
}
