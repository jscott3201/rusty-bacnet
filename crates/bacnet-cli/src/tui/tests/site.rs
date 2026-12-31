//! An in-memory site for the TUI's in-process tests: real `BACnetServer`s
//! and a `BACnetClient` on a hub, with the worker and `update` driven as
//! the UI loop drives them, minus the terminal.
//!
//! The hub gives every port a 6-byte MAC shaped like a BACnet/IP address, so
//! frames read like a real site and stay the same on every run. It can also
//! stand in for a device that refuses ReadPropertyMultiple, and it counts
//! each device's outstanding confirmed requests.
//!
//! The tests run on paused tokio time. Everything here is in memory and on
//! the test's runtime, so the clock only moves when every task is idle: the
//! listen window cannot end while a reply is still being processed, however
//! slow the machine. Reply counts are therefore exact rather than timing-bound.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_client::client::BACnetClient;
use bacnet_encoding::npdu::decode_npdu;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_server::server::BACnetServer;
use bacnet_services::who_is::IAmRequest;
use bacnet_transport::port::{ReceivedNpdu, TransportPort};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::MacAddr;
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType, Segmentation};
use bacnet_types::primitives::ObjectIdentifier;
use bytes::Bytes;
use ratatui::crossterm::event::KeyCode;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::lab::{lab_database, lab_identity};
use super::*;
use crate::heap::boxed;
use crate::tui::app::{Link, OpState};
use crate::tui::worker::session::SessionOptions;
use crate::tui::worker::{EVENT_CHANNEL_CAPACITY, EventSink, session};

/// Reject reason: the service is not recognized (Clause 20.1.5).
const UNRECOGNIZED_SERVICE: u8 = 9;
/// Abort reason: the answer would need segmentation (Clause 20.1.6).
const SEGMENTATION_NOT_SUPPORTED: u8 = 4;
/// Abort reason: the device is out of resources.
const OUT_OF_RESOURCES: u8 = 9;
/// Device 4194303 as an object identifier: whichever device answers.
const WILDCARD_DEVICE: [u8; 4] = [0x02, 0x3F, 0xFF, 0xFF];

/// How a device that doesn't say which it is answers a ReadProperty of its
/// Device object's Object_Identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OwnId {
    /// By the wildcard instance: an OBJECT / UNKNOWN_OBJECT error.
    Refused,
    /// By the wildcard instance: an ack naming Analog Value 1.
    OtherObject,
    /// By the wildcard instance: an ack for the wildcard instance itself,
    /// which the client doesn't take for the device's.
    WildcardAck,
    /// By any instance: a PROPERTY / READ_ACCESS_DENIED error.
    Denied,
}

impl OwnId {
    /// The APDU answering `invoke_id`'s ReadProperty in `npdu`, when it is
    /// one this device doesn't say which it is to.
    fn answer(self, npdu: &[u8], invoke_id: u8, service: u8) -> Option<Vec<u8>> {
        const WILDCARD: [u8; 4] = [0x02, 0x3F, 0xFF, 0xFF];
        const VALUE_1: [u8; 4] = [0x00, 0x80, 0x00, 0x01];
        const LAB: [u8; 4] = [0x02, 0x00, 0x00, 100];
        // The object as an RP's [0], then Object_Identifier (75) as its [1].
        let by_wildcard = [&[0x0C][..], &WILDCARD, &[0x19, 75]].concat();
        let asked = match self {
            Self::Denied => &[0x19, 75][..],
            _ => &by_wildcard,
        };
        if service != ConfirmedServiceChoice::READ_PROPERTY.to_raw() || !npdu.ends_with(asked) {
            return None;
        }
        let ack = |object: [u8; 4], value: [u8; 4]| {
            let head = [0x30, invoke_id, service, 0x0C];
            [&head[..], &object, &[0x19, 75, 0x3E, 0xC4], &value, &[0x3F]].concat()
        };
        let error = |class, code| vec![0x50, invoke_id, service, 0x91, class, 0x91, code];
        Some(match self {
            Self::Refused => error(1, 31),
            Self::OtherObject => ack(LAB, VALUE_1),
            Self::WildcardAck => ack(WILDCARD, LAB),
            Self::Denied => error(2, 27),
        })
    }
}

/// How a server's port departs from a well-behaved device.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Quirks {
    /// Reject every ReadPropertyMultiple as an unknown service.
    pub(super) refuse_rpm: bool,
    /// Abort the first ReadPropertyMultiple as too large to send.
    pub(super) abort_first_rpm: bool,
    /// Abort the first confirmed request of this service (its number) as
    /// out of resources, in place of the device, which never sees it.
    pub(super) abort_first: Option<u8>,
    /// Answer no confirmed request at all.
    pub(super) silent: bool,
    /// Reject SubscribeCOV and SubscribeCOVProperty as unknown services: a
    /// device without COV.
    pub(super) refuse_cov: bool,
    /// Swallow the first COV subscription requests of either flavor, retries included.
    pub(super) swallow_first_cov: u8,
    /// After the first SubscribeCOV, swallow this many more, retries
    /// included: a renewal that times out.
    pub(super) lose_cov_after_first: u8,
    /// Answer every ReadPropertyMultiple with an OBJECT / UNKNOWN_OBJECT
    /// error, as a device that fails a whole request for one bad object.
    pub(super) fail_rpm: bool,
    /// Never answer WriteProperty or WritePropertyMultiple: a write still
    /// in flight when the session ends.
    pub(super) swallow_writes: bool,
    /// Fail any ReadProperty or ReadPropertyMultiple that asks for
    /// State_Text with PROPERTY / UNKNOWN_PROPERTY, as a device without it.
    pub(super) refuse_state_text: bool,
    /// Fail any ReadProperty or ReadPropertyMultiple that asks for
    /// Object_Name the same way, as a device that won't give names.
    pub(super) refuse_object_name: bool,
    /// Swallow this many confirmed requests, retries included, then
    /// answer: a device that was away for a while.
    pub(super) swallow_first: u8,
    /// Fail a ReadProperty of Object_List by the wildcard instance with an
    /// OBJECT / UNKNOWN_OBJECT error, as a device that answers it for its
    /// own instance alone.
    pub(super) refuse_wildcard_list: bool,
    /// Don't say which device it is, this way.
    pub(super) own_id: Option<OwnId>,
    /// How long frames take to reach this port: a slow device, whose
    /// requests stay outstanding that long.
    pub(super) latency: Duration,
    /// How much longer this device's acknowledgements of SubscribeCOV take
    /// than its other frames: its first notification arrives before them.
    pub(super) slow_cov_ack: Duration,
    /// Give this number as the Time_Of_Device_Restart, read alone, that the
    /// served device doesn't have (#3233).
    pub(super) restarts: Option<u8>,
    /// Refuse to say which device this is: the wildcard instance is no
    /// object there.
    pub(super) nameless: bool,
    /// Name this device, asked for that alone, and be no other: another one
    /// took the address of the served one.
    pub(super) names: Option<u8>,
}

struct Port {
    mac: MacAddr,
    inbox: mpsc::Sender<ReceivedNpdu>,
    quirks: Quirks,
    /// SubscribeCOV requests answered so far.
    cov_answered: usize,
}

#[derive(Default)]
struct Ports {
    ports: Vec<Port>,
    /// Confirmed requests outstanding per destination, and the most seen.
    outstanding: HashMap<MacAddr, (usize, usize)>,
    /// Every confirmed request: its destination, service and when it went.
    requests: Vec<(MacAddr, u8, tokio::time::Instant)>,
    /// Every confirmed request's destination, service and service data.
    bodies: Vec<(MacAddr, u8, Vec<u8>)>,
    /// Frames each port has sent, broadcasts and replies included.
    sent: HashMap<MacAddr, usize>,
}

/// Every port sees every broadcast; a unicast reaches the port with that MAC.
#[derive(Default)]
pub(super) struct Hub {
    inner: Mutex<Ports>,
}

impl Hub {
    /// Stop answering confirmed requests after the device's initial behavior was observed.
    pub(super) fn silence(&self, mac: &[u8]) {
        self.quirks(mac, |quirks| quirks.silent = true);
    }

    /// Change how the port with `mac` departs from a well-behaved device.
    pub(super) fn quirks(&self, mac: &[u8], change: impl FnOnce(&mut Quirks)) {
        let mut inner = self.inner.lock().unwrap();
        let port = inner
            .ports
            .iter_mut()
            .find(|port| port.mac.as_slice() == mac)
            .expect("known test device");
        change(&mut port.quirks);
    }

    /// Device `instance` announces itself from `mac`, whoever is there.
    pub(super) fn announce(&self, mac: &[u8], instance: u32) {
        let mut npdu = bytes::BytesMut::from(&[0x01, 0x00, 0x10, 0x00][..]);
        IAmRequest {
            object_identifier: ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap(),
            max_apdu_length: 1476,
            segmentation_supported: Segmentation::NO_SEGMENTATION,
            vendor_id: 0,
        }
        .encode(&mut npdu);
        deliver(self, &MacAddr::from_slice(mac), &npdu, None);
    }

    /// The most confirmed requests that were ever outstanding at once to
    /// the port with `mac`.
    pub(super) fn most_outstanding(&self, mac: &[u8]) -> usize {
        let inner = self.inner.lock().unwrap();
        inner
            .outstanding
            .get(&MacAddr::from_slice(mac))
            .map_or(0, |(_, most)| *most)
    }

    /// Every frame the port with `mac` has put on the hub.
    pub(super) fn frames_from(&self, mac: &[u8]) -> usize {
        let inner = self.inner.lock().unwrap();
        inner
            .sent
            .get(&MacAddr::from_slice(mac))
            .copied()
            .unwrap_or(0)
    }

    /// The services of the confirmed requests sent to `mac`, in order,
    /// retries included.
    pub(super) fn services_to(&self, mac: &[u8]) -> Vec<u8> {
        let inner = self.inner.lock().unwrap();
        inner
            .requests
            .iter()
            .filter(|(to, ..)| to.as_slice() == mac)
            .map(|(_, service, _)| *service)
            .collect()
    }

    /// The service data of each `service` request sent to `mac`, in order,
    /// retries included.
    pub(super) fn bodies_to(&self, mac: &[u8], service: ConfirmedServiceChoice) -> Vec<Vec<u8>> {
        let inner = self.inner.lock().unwrap();
        inner
            .bodies
            .iter()
            .filter(|(to, choice, _)| to.as_slice() == mac && *choice == service.to_raw())
            .map(|(.., body)| body.clone())
            .collect()
    }

    /// The confirmed requests sent to `mac`: each one's service and when
    /// it went, retries included.
    pub(super) fn requests_to(&self, mac: &[u8]) -> Vec<(u8, tokio::time::Instant)> {
        let inner = self.inner.lock().unwrap();
        inner
            .requests
            .iter()
            .filter(|(to, ..)| to.as_slice() == mac)
            .map(|(_, service, at)| (*service, *at))
            .collect()
    }
}

/// The APDU's PDU type and, for an unsegmented confirmed request, its
/// invoke id and service.
fn apdu_kind(npdu: &[u8]) -> Option<(u8, Option<(u8, u8)>)> {
    let decoded = decode_npdu(Bytes::copy_from_slice(npdu)).ok()?;
    if decoded.is_network_message() {
        return None;
    }
    let apdu = decoded.payload;
    let pdu_type = apdu.first()? >> 4;
    let request = (pdu_type == 0 && apdu[0] & 0x08 == 0)
        .then(|| Some((*apdu.get(2)?, *apdu.get(3)?)))
        .flatten();
    Some((pdu_type, request))
}

/// The service a SimpleAck acknowledges.
fn simple_ack_service(npdu: &[u8]) -> Option<u8> {
    let decoded = decode_npdu(Bytes::copy_from_slice(npdu)).ok()?;
    let apdu = decoded.payload;
    (apdu.first()? >> 4 == 2).then(|| apdu.get(2).copied())?
}

/// A port on the hub at `ip`: it takes what the hub hands it, and every send
/// (either kind) is delivered through the hub, with the quirks of the port it
/// reaches.
pub(super) fn hub_port(hub: &Arc<Hub>, ip: [u8; 4], quirks: Quirks) -> TestTransport {
    let mac = MacAddr::from_slice(&[ip[0], ip[1], ip[2], ip[3], 0xBA, 0xC0]);
    let (inbox, rx) = mpsc::channel(256);
    hub.inner.lock().unwrap().ports.push(Port {
        mac: mac.clone(),
        inbox,
        quirks,
        cov_answered: 0,
    });
    let (hub, source) = (Arc::clone(hub), mac.clone());
    TestTransport::builder()
        .local_mac(&mac)
        .inbound(rx)
        .on_send(move |frame| {
            #[cfg(feature = "mcp")]
            if !frame.broadcast {
                super::mcp_attach::panic_if_armed();
            }
            deliver(
                &hub,
                &source,
                &frame.npdu,
                (!frame.broadcast).then_some(frame.mac.as_slice()),
            );
            async { Ok(()) }
        })
        .build()
}

fn deliver(hub: &Hub, source: &MacAddr, npdu: &[u8], to: Option<&[u8]>) {
    let mac = source.clone();
    let kind = apdu_kind(npdu);
    let mut inner = hub.inner.lock().unwrap();
    *inner.sent.entry(mac.clone()).or_default() += 1;
    if let (Some(to), Some((pdu_type, request))) = (to, kind) {
        let to = MacAddr::from_slice(to);
        match (pdu_type, request) {
            (0, Some((invoke_id, service))) => {
                inner
                    .requests
                    .push((to.clone(), service, tokio::time::Instant::now()));
                // An unsegmented request's service data follows its
                // four-octet header.
                if let Ok(decoded) = decode_npdu(Bytes::copy_from_slice(npdu)) {
                    let body = decoded.payload.get(4..).unwrap_or_default().to_vec();
                    inner.bodies.push((to.clone(), service, body));
                }
                let rpm = service == ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE.to_raw();
                let cov = [
                    ConfirmedServiceChoice::SUBSCRIBE_COV.to_raw(),
                    ConfirmedServiceChoice::SUBSCRIBE_COV_PROPERTY.to_raw(),
                ]
                .contains(&service);
                let Some(port) = inner.ports.iter_mut().find(|port| port.mac == to) else {
                    return;
                };
                let write = [
                    ConfirmedServiceChoice::WRITE_PROPERTY.to_raw(),
                    ConfirmedServiceChoice::WRITE_PROPERTY_MULTIPLE.to_raw(),
                ]
                .contains(&service);
                if port.quirks.silent || (write && port.quirks.swallow_writes) {
                    return;
                }
                if port.quirks.swallow_first > 0 {
                    port.quirks.swallow_first -= 1;
                    return;
                }
                if cov && port.quirks.swallow_first_cov > 0 {
                    port.quirks.swallow_first_cov -= 1;
                    return;
                }
                if service == ConfirmedServiceChoice::SUBSCRIBE_COV.to_raw() {
                    if port.cov_answered > 0 && port.quirks.lose_cov_after_first > 0 {
                        port.quirks.lose_cov_after_first -= 1;
                        return;
                    }
                    port.cov_answered += 1;
                }
                // Answer for the device, with no NPDU options.
                let read = rpm || service == ConfirmedServiceChoice::READ_PROPERTY.to_raw();
                // State_Text (110) as an RPM [0] or an RP [1] property.
                let state_text = [[0x09, 110], [0x19, 110]]
                    .iter()
                    .any(|tag| npdu.windows(2).any(|pair| pair == tag));
                // Object_Name (77), likewise.
                let object_name = [[0x09, 77], [0x19, 77]]
                    .iter()
                    .any(|tag| npdu.windows(2).any(|pair| pair == tag));
                // The wildcard Device as an RP's [0], then Object_List (76)
                // as its [1].
                let wildcard_list = [0x0C, 0x02, 0x3F, 0xFF, 0xFF, 0x19, 76];
                let no_list = port.quirks.refuse_wildcard_list
                    && npdu.windows(7).any(|octets| octets == wildcard_list);
                let restarts = port.quirks.restarts.filter(|_| {
                    let alone = service == ConfirmedServiceChoice::READ_PROPERTY.to_raw();
                    alone && npdu.ends_with(&[0x19, 203])
                });
                let named = npdu.windows(4).any(|octets| octets == WILDCARD_DEVICE);
                // Object_Identifier (75) of a Device object, read alone.
                let another = port.quirks.names.filter(|_| {
                    let alone = service == ConfirmedServiceChoice::READ_PROPERTY.to_raw();
                    alone && npdu.ends_with(&[0x19, 75])
                });
                let its = |device: &u8| named || npdu.ends_with(&[*device, 0x19, 75]);
                let nameless = match another {
                    Some(device) => !its(&device),
                    None => read && named && port.quirks.nameless,
                };
                let refused = (port.quirks.refuse_state_text && state_text)
                    || (port.quirks.refuse_object_name && object_name);
                let own_id = port.quirks.own_id;
                let own_id = own_id.and_then(|how| how.answer(npdu, invoke_id, service));
                let answer = if let Some(apdu) = own_id {
                    Some([vec![0x01, 0x00], apdu].concat())
                } else if (rpm && port.quirks.refuse_rpm) || (cov && port.quirks.refuse_cov) {
                    Some(vec![0x01, 0x00, 0x60, invoke_id, UNRECOGNIZED_SERVICE])
                } else if read && refused {
                    // Error PDU: class PROPERTY (2), code UNKNOWN_PROPERTY (32).
                    Some(vec![
                        0x01, 0x00, 0x50, invoke_id, service, 0x91, 2, 0x91, 32,
                    ])
                } else if let Some(value) = restarts
                    .map(|restarts| vec![0x3E, 0x19, restarts, 0x3F])
                    .or(another
                        .filter(its)
                        .map(|device| vec![0x3E, 0xC4, 0x02, 0, 0, device, 0x3F]))
                {
                    // A ComplexACK of what was asked with a sequence number,
                    // or with the identifier of a Device object.
                    let asked = &npdu[npdu.len() - 7..];
                    let mut answer = vec![0x01, 0x00, 0x30, invoke_id, service];
                    answer.extend_from_slice(asked);
                    answer.extend_from_slice(&value);
                    Some(answer)
                } else if nameless {
                    // Error PDU: class OBJECT (1), code UNKNOWN_OBJECT (31).
                    Some(vec![
                        0x01, 0x00, 0x50, invoke_id, service, 0x91, 1, 0x91, 31,
                    ])
                } else if rpm && port.quirks.abort_first_rpm {
                    port.quirks.abort_first_rpm = false;
                    Some(vec![
                        0x01,
                        0x00,
                        0x71,
                        invoke_id,
                        SEGMENTATION_NOT_SUPPORTED,
                    ])
                } else if port.quirks.abort_first == Some(service) {
                    port.quirks.abort_first = None;
                    Some(vec![0x01, 0x00, 0x71, invoke_id, OUT_OF_RESOURCES])
                } else if (rpm && port.quirks.fail_rpm) || no_list {
                    // Error PDU: class OBJECT (1), code UNKNOWN_OBJECT (31).
                    Some(vec![
                        0x01, 0x00, 0x50, invoke_id, service, 0x91, 1, 0x91, 31,
                    ])
                } else {
                    None
                };
                if let Some(answer) = answer {
                    let back = ReceivedNpdu::unverified(
                        Bytes::copy_from_slice(&answer),
                        to,
                        false,
                        Vec::new(),
                        None,
                    );
                    if let Some(me) = inner.ports.iter().find(|port| port.mac == mac) {
                        let _ = me.inbox.try_send(back);
                    }
                    return;
                }
                let (now, most) = inner.outstanding.entry(to).or_default();
                *now += 1;
                *most = (*most).max(*now);
            }
            // A reply ends the request outstanding at its sender.
            (2 | 3 | 5 | 6 | 7, _) => {
                if let Some((now, _)) = inner.outstanding.get_mut(&mac) {
                    *now = now.saturating_sub(1);
                }
            }
            _ => {}
        }
    }
    let cov_ack = simple_ack_service(npdu) == Some(ConfirmedServiceChoice::SUBSCRIBE_COV.to_raw());
    let slow = inner
        .ports
        .iter()
        .find(|port| cov_ack && port.mac == mac)
        .map_or(Duration::ZERO, |port| port.quirks.slow_cov_ack);
    let targets: Vec<_> = inner
        .ports
        .iter()
        .filter(|port| port.mac != mac && to.is_none_or(|to| port.mac.as_slice() == to))
        .map(|port| (port.inbox.clone(), port.quirks.latency + slow))
        .collect();
    drop(inner);
    for (tx, latency) in targets {
        let npdu = ReceivedNpdu::unverified(
            Bytes::copy_from_slice(npdu),
            mac.clone(),
            to.is_none(),
            Vec::new(),
            None,
        );
        if latency.is_zero() {
            let _ = tx.try_send(npdu);
        } else {
            tokio::spawn(async move {
                tokio::time::sleep(latency).await;
                let _ = tx.send(npdu).await;
            });
        }
    }
}

/// How long one step of an in-process TUI test may take: these tests keep
/// the 60 s they have had since #963, longer than the shared default.
const TUI_STEP: Duration = Duration::from_secs(60);

/// `future`'s output, or a panic naming the caller after [`TUI_STEP`].
#[track_caller]
pub(super) fn bounded<F: IntoFuture>(future: F) -> impl Future<Output = F::Output> {
    bacnet_test_support::bounded_for(TUI_STEP, future)
}

/// A device with only its Device object, vendor 0, that doesn't segment.
fn bare_device(instance: u32) -> (bacnet_objects::DeviceIdentity, ObjectDatabase) {
    let identity = bacnet_objects::DeviceIdentity::new(instance, 0)
        .expect("valid Device identity")
        .with_segmentation(bacnet_types::enums::Segmentation::NO_SEGMENTATION)
        .with_name(format!("Lab device {instance}"));
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        DeviceObject::new(DeviceConfig {
            identity: identity.clone(),
            ..Default::default()
        })
        .unwrap(),
    ))
    .unwrap();
    (identity, db)
}

/// One server on the hub.
pub(super) struct Server {
    /// Last octet of its 10.0.0.x address.
    pub(super) octet: u8,
    /// Its device instance.
    pub(super) instance: u32,
    /// Its objects; a bare Device object when `None`. The Device claims
    /// the revision the database was built for.
    pub(super) database: Option<ObjectDatabase>,
    /// How its port misbehaves.
    pub(super) quirks: Quirks,
    /// Deny every write by mutation policy (SERVICE_REQUEST_DENIED).
    pub(super) deny_writes: bool,
    /// Its Max_APDU_Length_Accepted, when not the default.
    pub(super) max_apdu: Option<u16>,
    /// Accept DeviceCommunicationControl and ReinitializeDevice with this
    /// password, and refuse them without it; refuse both when `None`.
    pub(super) password: Option<&'static str>,
}

impl Server {
    /// A device with only its Device object.
    pub(super) fn bare(octet: u8, instance: u32) -> Self {
        Self {
            octet,
            instance,
            database: None,
            quirks: Quirks::default(),
            deny_writes: false,
            max_apdu: None,
            password: None,
        }
    }

    /// The lab device.
    pub(super) fn lab(octet: u8, instance: u32) -> Self {
        Self {
            database: Some(lab_database(instance)),
            ..Self::bare(octet, instance)
        }
    }
}

/// The client's limits.
pub(super) struct ClientLimits {
    /// Max APDU length accepted.
    pub(super) max_apdu: u16,
    /// Whether it takes segmented replies.
    pub(super) segmented: bool,
}

impl Default for ClientLimits {
    fn default() -> Self {
        Self {
            max_apdu: 1476,
            segmented: true,
        }
    }
}

/// A site: servers on the hub, the client's worker, and the UI state.
pub(super) struct Site {
    pub(super) hub: Arc<Hub>,
    servers: Vec<BACnetServer<TestTransport>>,
    pub(super) app: App,
    events: mpsc::Receiver<WorkerEvent>,
    commands: Option<mpsc::Sender<Command>>,
    worker: Option<JoinHandle<()>>,
    /// A router and the device behind it, for a routed site.
    routed: Option<routed::Routed>,
}

impl Site {
    /// Bare servers `(last IP octet, device instance)`, and a connected
    /// client at 10.0.0.1.
    pub(super) async fn start(devices: &[(u8, u32)]) -> Self {
        let servers = devices
            .iter()
            .map(|&(octet, instance)| Server::bare(octet, instance))
            .collect();
        Self::start_with(servers, ClientLimits::default()).await
    }

    /// `servers` and a connected client at 10.0.0.1 with `limits`.
    pub(super) async fn start_with(servers: Vec<Server>, limits: ClientLimits) -> Self {
        Self::start_with_options(servers, limits, SessionOptions::default()).await
    }

    /// `servers` and a connected client at 10.0.0.1 with `limits`, its
    /// session run with `options`.
    ///
    /// Boxed, as [`Self::stop`] is: a debug build keeps a copy of every
    /// future a test awaits in the test's poll frame, under everything the
    /// test then does (#2656).
    pub(super) fn start_with_options(
        servers: Vec<Server>,
        limits: ClientLimits,
        options: SessionOptions,
    ) -> Pin<Box<impl Future<Output = Self>>> {
        boxed(move || Self::start_inline(servers, limits, options))
    }

    async fn start_inline(
        servers: Vec<Server>,
        limits: ClientLimits,
        options: SessionOptions,
    ) -> Self {
        let hub = Arc::new(Hub::default());
        let mut started = Vec::new();
        for server in servers {
            let (identity, database) = match server.database {
                // The Device claims the revision its database was built for.
                Some(database) => {
                    let claim = database.protocol_revision();
                    let identity = lab_identity(server.instance).with_protocol_revision(claim);
                    (identity, database)
                }
                None => bare_device(server.instance),
            };
            let identity = match server.max_apdu {
                Some(max_apdu) => identity.with_max_apdu(max_apdu).unwrap(),
                None => identity,
            };

            let policy = if server.deny_writes {
                bacnet_server::mutation::MutationPolicy::DenyAll
            } else {
                bacnet_server::mutation::MutationPolicy::Permissive
            };
            let builder = BACnetServer::generic_builder()
                .device(identity)
                .transport(hub_port(&hub, [10, 0, 0, server.octet], server.quirks))
                .database(database)
                .mutation_policy(policy);
            let builder = match server.password {
                Some(password) => builder
                    .dcc_password(password)
                    .dcc_policy(bacnet_server::server::DccPolicy::RequirePassword)
                    .reinit_password(password)
                    .on_reinitialize(|_, _| Ok(())),
                None => builder,
            };
            started.push(bounded(boxed(|| builder.build())).await.unwrap());
        }
        let client = BACnetClient::generic_builder()
            .transport(hub_port(&hub, [10, 0, 0, 1], Quirks::default()))
            .apdu_timeout_ms(2_000)
            .max_apdu_length(limits.max_apdu)
            .segmentation(if limits.segmented {
                Segmentation::SEGMENTED_BOTH
            } else {
                Segmentation::SEGMENTED_TRANSMIT
            });
        let client = bounded(boxed(|| client.build())).await.unwrap();
        boxed(|| Self::launch(hub, started, client, options)).await
    }

    /// Serve `client`'s session with `options`, beside `servers` on `hub`,
    /// and wait until it is connected.
    async fn launch<T: TransportPort + 'static>(
        hub: Arc<Hub>,
        servers: Vec<BACnetServer<TestTransport>>,
        client: BACnetClient<T>,
        options: SessionOptions,
    ) -> Self {
        let (sink, events) = EventSink::channel(EVENT_CHANNEL_CAPACITY);
        let (commands, command_rx) = mpsc::channel(16);
        let worker = tokio::spawn(Box::pin(session::serve(
            client,
            AddressStyle::Bip,
            sink,
            command_rx,
            options,
        )));
        let mut site = Self {
            hub,
            servers,
            app: new_app(None),
            events,
            commands: Some(commands),
            worker: Some(worker),
            routed: None,
        };
        site.pump_until(|app| matches!(app.link, Link::Up { .. }))
            .await;
        site
    }

    /// Hand commands to the worker, as the UI loop does.
    pub(super) async fn send(&self, commands: Vec<Command>) {
        for command in commands {
            self.commands.as_ref().unwrap().send(command).await.unwrap();
        }
    }

    /// Press a key, as the UI loop does, and hand its commands on.
    pub(super) async fn press(&mut self, code: KeyCode) {
        let commands = press(&mut self.app, code);
        self.send(commands).await;
    }

    /// Apply worker events until `done` holds.
    pub(super) async fn pump_until(&mut self, done: impl Fn(&App) -> bool) {
        bounded(async {
            while !done(&self.app) {
                let event = self.events.recv().await.expect("worker stopped");
                let commands = worker(&mut self.app, event);
                self.send(commands).await;
            }
        })
        .await;
    }

    /// Apply worker events until `task` ends, and return what it gave.
    #[cfg(feature = "mcp")]
    pub(super) async fn pump_while<R>(&mut self, task: &mut JoinHandle<R>) -> R {
        bounded(async {
            loop {
                tokio::select! {
                    biased;
                    done = &mut *task => return done.expect("the task panicked"),
                    event = self.events.recv() => {
                        let commands = worker(&mut self.app, event.expect("worker stopped"));
                        self.send(commands).await;
                    }
                }
            }
        })
        .await
    }

    /// Apply worker events until one satisfies `done`, which sees each first.
    pub(super) async fn pump_events_until(&mut self, mut done: impl FnMut(&WorkerEvent) -> bool) {
        bounded(async {
            loop {
                let event = self.events.recv().await.expect("worker stopped");
                let finished = done(&event);
                let commands = worker(&mut self.app, event);
                self.send(commands).await;
                if finished {
                    return;
                }
            }
        })
        .await;
    }

    /// Fill in the Who-Is form through the keymap, with a 2 s listen window,
    /// send it (confirming the warning if one appears), wait out the window,
    /// and then until the table holds at least `rows` devices.
    pub(super) async fn who_is(&mut self, range: &str, rows: usize) {
        self.who_is_in(false, range, rows, "2").await;
    }

    /// [`Self::who_is`] with a window of one second, for a test on the
    /// real clock, which waits the window out. Its caller is the attached
    /// MCP test, so it has that test's cfg.
    #[cfg(feature = "mcp")]
    pub(super) async fn who_is_briefly(&mut self, range: &str, rows: usize) {
        self.who_is_in(false, range, rows, "1").await;
    }

    /// [`Self::who_is`] as a global broadcast, which routers pass on.
    pub(super) async fn global_who_is(&mut self, range: &str, rows: usize) {
        self.who_is_in(true, range, rows, "2").await;
    }

    async fn who_is_in(&mut self, global: bool, range: &str, rows: usize, window: &str) {
        press(&mut self.app, KeyCode::Char('d'));
        if global {
            press(&mut self.app, KeyCode::Right);
        }
        press(&mut self.app, KeyCode::Tab);
        type_text(&mut self.app, range);
        press(&mut self.app, KeyCode::Tab);
        press(&mut self.app, KeyCode::Backspace);
        type_text(&mut self.app, window);
        let mut commands = press(&mut self.app, KeyCode::Enter);
        if commands.is_empty() {
            commands = press(&mut self.app, KeyCode::Enter);
        }
        assert_eq!(commands.len(), 1, "{commands:?}");
        self.send(commands).await;
        self.pump_until(|app| app.op.as_ref().is_some_and(|op| !op.running()))
            .await;
        assert_eq!(self.app.op.as_ref().unwrap().state, OpState::Done);
        // With paused time every reply is in before the window ends; this is
        // a second guard that costs nothing when it already holds.
        self.pump_until(|app| app.devices.len() >= rows).await;
    }

    /// The server at index `i` of those the site started with.
    pub(super) fn server(&self, i: usize) -> &BACnetServer<TestTransport> {
        &self.servers[i]
    }

    /// Apply worker events, and hand on their commands, for `span` of
    /// (paused) time.
    pub(super) async fn run_for(&mut self, span: Duration) {
        let end = tokio::time::Instant::now() + span;
        loop {
            tokio::select! {
                event = self.events.recv() => {
                    let commands = worker(&mut self.app, event.expect("worker stopped"));
                    self.send(commands).await;
                }
                () = tokio::time::sleep_until(end) => return,
            }
        }
    }

    /// Quit as the UI does: drop the command sender and wait for the
    /// worker, which cancels the watch list's subscriptions and stops the
    /// client. The servers keep running.
    pub(super) async fn quit(&mut self) {
        self.commands = None;
        if let Some(worker) = self.worker.take() {
            bounded(worker).await.unwrap();
        }
    }

    /// Quit, then stop the servers and any router. Boxed, as
    /// [`Self::start_with_options`] is.
    pub(super) fn stop(self) -> Pin<Box<impl Future<Output = ()>>> {
        boxed(move || self.stop_inline())
    }

    async fn stop_inline(mut self) {
        // Dropping the command sender stops the worker, which stops the client.
        self.quit().await;
        for server in &mut self.servers {
            bounded(boxed(|| server.stop())).await.unwrap();
        }
        if let Some(routed) = self.routed.take() {
            boxed(|| routed.stop()).await;
        }
    }
}

#[path = "site_routed.rs"]
mod routed;
pub(super) use routed::{ROUTED_NETWORK, routed_parts};
