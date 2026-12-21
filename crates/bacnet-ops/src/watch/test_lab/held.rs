//! The lab device's subscriptions, as the client's link sees them taken
//! and cancelled: how many it held at once, at most (#3138). A request is
//! counted when the device's acknowledgement passes the link, before any
//! quirk drops it, so a subscription the device took but whose answer was
//! lost counts too. Only the lab device's own count: requests to another
//! station, or routed past the lab device, are not its.

use std::collections::HashMap;
use std::time::Duration;

use bacnet_encoding::npdu::decode_npdu;
use bacnet_services::cov::{SubscribeCOVPropertyRequest, SubscribeCOVRequest};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::ObjectIdentifier;
use tokio::time::Instant;

use super::{SUBSCRIBE_COV, SUBSCRIBE_COV_PROPERTY};

/// A subscription's place in the device's table: subscriber process,
/// object, and the property of a property subscription.
type Key = (u32, ObjectIdentifier, Option<PropertyIdentifier>);

/// A request the device hasn't acknowledged yet: its subscription, and its
/// lifetime in seconds (`None` for a cancel).
type Asked = (Key, Option<u32>);

/// A confirmed request's station and invoke ID.
type Invoke = (u8, u8);

/// The lab device's station.
const LAB_STATION: u8 = 2;

#[derive(Default)]
pub(in crate::watch) struct Held {
    /// The subscription requests out, by station and invoke ID.
    asked: HashMap<Invoke, Asked>,
    /// The subscriptions the device holds, each until its lifetime ends.
    live: HashMap<Key, Option<Instant>>,
    most: usize,
}

impl Held {
    /// A confirmed request of `service` went to the lab device as `invoke`,
    /// with service data `data`.
    pub(super) fn asked(&mut self, invoke: Invoke, service: u8, data: &[u8]) {
        // Neither the confirmed flag nor a lifetime: a cancel.
        let lasts = |confirmed: Option<bool>, lifetime: Option<u32>| match (confirmed, lifetime) {
            (None, None) => None,
            // No lifetime: until cancelled.
            (_, lifetime) => Some(lifetime.unwrap_or(0)),
        };
        let asked = match service {
            SUBSCRIBE_COV => SubscribeCOVRequest::decode(data).ok().map(|r| {
                let key = (
                    r.subscriber_process_identifier,
                    r.monitored_object_identifier,
                    None,
                );
                (key, lasts(r.issue_confirmed_notifications, r.lifetime))
            }),
            SUBSCRIBE_COV_PROPERTY => SubscribeCOVPropertyRequest::decode(data).ok().map(|r| {
                let property = Some(r.monitored_property_identifier);
                let key = (
                    r.subscriber_process_identifier,
                    r.monitored_object_identifier,
                    property,
                );
                (key, lasts(r.issue_confirmed_notifications, r.lifetime))
            }),
            _ => None,
        };
        match asked {
            Some(asked) => self.asked.insert(invoke, asked),
            None => self.asked.remove(&invoke),
        };
    }

    /// The device sent `npdu`: an acknowledgement of a subscription request
    /// is applied to its table.
    pub(super) fn answered(&mut self, npdu: &ReceivedNpdu) {
        let Ok(decoded) = decode_npdu(npdu.npdu.clone()) else {
            return;
        };
        if npdu.source_mac.as_slice() != [LAB_STATION] || decoded.source.is_some() {
            return;
        }
        let apdu = &decoded.payload;
        let simple_ack = apdu.len() >= 3 && apdu[0] >> 4 == 2;
        if !simple_ack || ![SUBSCRIBE_COV, SUBSCRIBE_COV_PROPERTY].contains(&apdu[2]) {
            return;
        }
        let Some((key, lifetime)) = self.asked.remove(&(LAB_STATION, apdu[1])) else {
            return;
        };
        let now = Instant::now();
        self.live
            .retain(|_, until| until.is_none_or(|until| until > now));
        match lifetime {
            None => {
                self.live.remove(&key);
            }
            Some(seconds) => {
                let until = (seconds > 0).then(|| now + Duration::from_secs(seconds.into()));
                self.live.insert(key, until);
            }
        }
        self.most = self.most.max(self.live.len());
    }

    /// The most subscriptions the device held at once.
    pub(in crate::watch) fn most(&self) -> usize {
        self.most
    }
}
