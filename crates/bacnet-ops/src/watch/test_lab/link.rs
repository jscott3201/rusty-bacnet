//! The client's link to the lab device, which records each confirmed
//! request and plays the [`Quirks`].

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_encoding::npdu::decode_npdu;
use bacnet_services::cov::SubscribeCOVRequest;
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SendMode, StartMode, TestTransport, TestTransportHandle};
use bacnet_types::MacAddr;
use bacnet_types::enums::{
    AbortReason, ErrorClass, ErrorCode, ObjectType, PropertyIdentifier, RejectReason,
};
use bacnet_types::primitives::ObjectIdentifier;
use bytes::{Bytes, BytesMut};
use tokio::time::Instant;

use super::quirks::take;
use super::{
    ELSEWHERE, LAB, NETWORK, Quirks, READ_PROPERTY, RPM, SUBSCRIBE_COV, SUBSCRIBE_COV_PROPERTY,
    altered, oid,
};
use crate::device::test_bus::failure::asks_name;

/// Whether `npdu` acknowledges a SubscribeCOV.
fn is_cov_ack(npdu: &ReceivedNpdu) -> bool {
    is_ack_of(npdu, 2, SUBSCRIBE_COV)
}

/// Whether `npdu` is an UnconfirmedCOVNotification.
fn is_notification(npdu: &ReceivedNpdu) -> bool {
    decode_npdu(npdu.npdu.clone()).is_ok_and(|decoded| decoded.payload.get(..2) == Some(&[0x10, 2]))
}

/// Whether `npdu` is an answer of PDU type `kind` (2 simple, 3 complex) to
/// `service`.
pub(super) fn is_ack_of(npdu: &ReceivedNpdu, kind: u8, service: u8) -> bool {
    decode_npdu(npdu.npdu.clone()).is_ok_and(|decoded| {
        let apdu = &decoded.payload;
        apdu.len() >= 3 && apdu[0] >> 4 == kind && apdu[2] == service
    })
}

/// How late the device answers with `npdu`, as [`Quirks::late`] says.
fn lateness(npdu: &ReceivedNpdu, quirks: &Quirks) -> Duration {
    let Ok(decoded) = decode_npdu(npdu.npdu.clone()) else {
        return Duration::ZERO;
    };
    match decoded.payload[..] {
        // An acknowledgement, an Error, a Reject or an Abort.
        [kind, invoke, ..] if matches!(kind >> 4, 2 | 3 | 5..=7) => {
            quirks.late.lock().unwrap().answers(invoke)
        }
        _ => Duration::ZERO,
    }
}

/// `npdu`, an unconfirmed COV notification the lab device sent, naming
/// device `named` as its sender in place of [`LAB`].
fn renamed(mut npdu: ReceivedNpdu, named: u32) -> ReceivedNpdu {
    // Context tag 1, four octets: the initiating device's identifier.
    let sender = |instance: u32| {
        let mut value = BytesMut::new();
        let device = oid(ObjectType::DEVICE, instance);
        bacnet_encoding::primitives::encode_app_object_id(&mut value, &device);
        [&[0x1C][..], &value[1..]].concat()
    };
    let (from, to) = (sender(LAB), sender(named));
    let mut bytes = npdu.npdu.to_vec();
    if bytes.get(..4) == Some(&[1, 0, 0x10, 0x02][..])
        && let Some(at) = bytes.windows(from.len()).position(|w| w == from.as_slice())
    {
        bytes[at..at + to.len()].copy_from_slice(&to);
        npdu.npdu = Bytes::from(bytes);
    }
    npdu
}

/// What answers in the device's place, through the client's link.
pub(super) struct Answers {
    link: TestTransportHandle,
    /// The device is behind a router, and so are they.
    routed: bool,
}

/// The client's link to the lab device: `inner`, behind a router if so,
/// relayed through a channel the link can also inject answers into,
/// recording each confirmed request in `sent` and playing `quirks`; with a
/// handle a test injects frames from the lab device's MAC through.
pub(super) fn link(
    (inner, routed): (LoopbackTransport, bool),
    quirks: Arc<Quirks>,
    sent: Arc<Mutex<Vec<(u8, Instant, u8)>>>,
) -> (TestTransport, Answers) {
    let builder = TestTransport::builder()
        .inner(inner)
        .unicast(SendMode::Forward)
        .broadcast(SendMode::Forward)
        .start(StartMode::Relay(256));
    let late = builder.handle();
    let [injecting, test] =
        [builder.handle(), builder.handle()].map(|link| Answers { link, routed });
    let inbound_quirks = Arc::clone(&quirks);
    let send_quirks = Arc::clone(&quirks);
    let sent_before = Arc::clone(&sent);
    let link = builder
        .on_send(move |frame| {
            let reads = send_quirks.unsent_reads.load(Ordering::Relaxed);
            let cov = send_quirks.unsent_cov.load(Ordering::Relaxed);
            let read = !frame.broadcast
                && decode_npdu(frame.npdu.clone()).is_ok_and(|decoded| {
                    let apdu = &decoded.payload;
                    let confirmed = apdu.len() >= 4 && apdu[0] >> 4 == 0;
                    confirmed
                        && ((reads && [READ_PROPERTY, RPM].contains(&apdu[3]))
                            || (cov && [SUBSCRIBE_COV, SUBSCRIBE_COV_PROPERTY].contains(&apdu[3])))
                });
            if read {
                let unsent = send_quirks.unsent.fetch_add(1, Ordering::Relaxed) + 1;
                send_quirks.tried(unsent + sent_before.lock().unwrap().len());
            }
            async move {
                match read {
                    true => Err(bacnet_types::error::Error::invalid_argument(
                        "the link refused the send",
                    )),
                    false => Ok(()),
                }
            }
        })
        .on_inbound(move |npdu| {
            let quirks = Arc::clone(&inbound_quirks);
            let late = late.clone();
            let sender = *quirks.sender.lock().unwrap();
            let named = sender.or(*quirks.named.lock().unwrap());
            let npdu = match named {
                Some(named) => renamed(npdu, named),
                None => npdu,
            };
            let npdu = altered::rpm(&quirks, npdu);
            if let Some(acks) = quirks.rpm_acks.lock().unwrap().as_mut()
                && is_ack_of(&npdu, 3, RPM)
            {
                acks.push(npdu.npdu.clone());
            }
            quirks.held.lock().unwrap().answered(&npdu);
            async move {
                if quirks.drop_cov.load(Ordering::Relaxed) && is_notification(&npdu) {
                    return None;
                }
                if is_cov_ack(&npdu) && take(&quirks.lose_cov_ack) {
                    return None;
                }
                if quirks.slow_cov_ack.load(Ordering::Relaxed) && is_cov_ack(&npdu) {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                if quirks.slow_rpm_ack.load(Ordering::Relaxed) && is_ack_of(&npdu, 3, RPM) {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                let takes = *quirks.rpm_takes.lock().unwrap();
                if !takes.is_zero() && is_ack_of(&npdu, 3, RPM) {
                    tokio::time::sleep(takes).await;
                }
                let overtaken = quirks.late_cov_ack.load(Ordering::Relaxed) && is_cov_ack(&npdu);
                let by = match overtaken {
                    true => Duration::from_millis(500),
                    false => lateness(&npdu, &quirks),
                };
                if !by.is_zero() {
                    if let Some(sender) = late.inbound() {
                        tokio::spawn(async move {
                            tokio::time::sleep(by).await;
                            let _ = sender.send(npdu).await;
                        });
                    }
                    return None;
                }
                Some(npdu)
            }
        })
        .intercept(move |frame| {
            let verdict = if frame.broadcast {
                !quirks.away.load(Ordering::Relaxed)
            } else {
                forwards(&frame, &quirks, &sent, &injecting)
            };
            if verdict {
                quirks.called.notify_one();
            }
            async move { verdict }
        })
        .build();
    (link, test)
}

/// Answer request `invoke` with `apdu`'s tail, as the device would.
fn answer(handle: &Answers, apdu: Vec<u8>) {
    let mut frame = vec![1, 0];
    frame.extend(apdu);
    inject(handle, frame);
}

/// Answer a request to [`routed_at`] with `apdu`, from that station
/// through the lab device's MAC.
fn answer_routed(handle: &Answers, apdu: Vec<u8>) {
    // SNET 9, SADR 7.
    let mut frame = vec![1, 0x08, 0, 9, 1, 7];
    frame.extend(apdu);
    inject(handle, frame);
}

pub(super) fn inject(handle: &Answers, frame: Vec<u8>) {
    let from_device = frame.starts_with(&[1, 0]) && handle.routed;
    let frame = match from_device {
        // From MAC 2 of its network.
        true => {
            let [high, low] = NETWORK.to_be_bytes();
            [&[1, 0x08, high, low, 1, 2], &frame[2..]].concat()
        }
        false => frame,
    };
    inject_from(handle, frame, 2);
}

/// `frame` from the station at MAC `station`.
fn inject_from(handle: &Answers, frame: Vec<u8>, station: u8) {
    if let Some(inject) = handle.link.inbound() {
        let _ = inject.try_send(ReceivedNpdu::unverified(
            Bytes::from(frame),
            MacAddr::from_slice(&[station]),
            false,
            Vec::new(),
            None,
        ));
    }
}

/// Answer request `invoke`, a read of the lab device's own Device object's
/// Object_Identifier, as [`Quirks::own_device`] says.
fn answer_own(handle: &Answers, invoke: u8, own: Result<u32, ErrorCode>) {
    let read = READ_PROPERTY;
    let code = match own {
        Ok(instance) => {
            let mut value = BytesMut::new();
            let named = oid(ObjectType::DEVICE, instance);
            bacnet_encoding::primitives::encode_app_object_id(&mut value, &named);
            let mut ack = BytesMut::from(&[0x30, invoke, read][..]);
            ReadPropertyACK {
                object_identifier: oid(ObjectType::DEVICE, LAB),
                property_identifier: PropertyIdentifier::OBJECT_IDENTIFIER,
                property_array_index: None,
                property_value: value.to_vec(),
            }
            .encode(&mut ack)
            .unwrap();
            return answer(handle, ack.to_vec());
        }
        Err(code) => code,
    };
    let class = match code == ErrorCode::UNKNOWN_OBJECT {
        true => ErrorClass::OBJECT,
        false => ErrorClass::PROPERTY,
    };
    let (class, code) = (class.to_raw() as u8, code.to_raw() as u8);
    answer(handle, vec![0x50, invoke, read, 0x91, class, 0x91, code]);
}

/// The answer to a request to [`ELSEWHERE`] or [`routed_at`] that asks which
/// instance the device is, as [`Quirks::elsewhere`] says.
fn elsewhere(quirks: &Quirks, apdu: &[u8]) -> Option<Vec<u8>> {
    let wildcard = asks_name(apdu);
    let named = (*quirks.elsewhere.lock().unwrap())?;
    if apdu[3] != READ_PROPERTY || !wildcard {
        return None;
    }
    let device = oid(ObjectType::DEVICE, named);
    let mut value = BytesMut::new();
    bacnet_encoding::primitives::encode_app_object_id(&mut value, &device);
    let mut ack = BytesMut::from(&[0x30, apdu[2], READ_PROPERTY][..]);
    ReadPropertyACK {
        object_identifier: device,
        property_identifier: PropertyIdentifier::OBJECT_IDENTIFIER,
        property_array_index: None,
        property_value: value.to_vec(),
    }
    .encode(&mut ack)
    .unwrap();
    Some(ack.to_vec())
}

/// The value the quirks answer `request` with in place of the device: its
/// Time_Of_Device_Restart, or the instance it names itself by the
/// wildcard.
fn faked(quirks: &Quirks, request: &ReadPropertyRequest) -> Option<Vec<u8>> {
    let device = request.object_identifier;
    match request.property_identifier {
        PropertyIdentifier::TIME_OF_DEVICE_RESTART => {
            let time = (*quirks.restart_time.lock().unwrap())?;
            Some(vec![0x21, time])
        }
        PropertyIdentifier::OBJECT_IDENTIFIER
            if device.object_type() == ObjectType::DEVICE
                && device.instance_number() != ObjectIdentifier::WILDCARD_INSTANCE
                && device.instance_number() != LAB
                && (quirks.any_device.load(Ordering::Relaxed)
                    || quirks.self_device.load(Ordering::Relaxed)) =>
        {
            let answered = match quirks.any_device.load(Ordering::Relaxed) {
                true => device,
                false => oid(ObjectType::DEVICE, LAB),
            };
            let mut value = BytesMut::new();
            bacnet_encoding::primitives::encode_app_object_id(&mut value, &answered);
            Some(value.to_vec())
        }
        PropertyIdentifier::OBJECT_IDENTIFIER
            if device.object_type() == ObjectType::DEVICE
                && device.instance_number() == ObjectIdentifier::WILDCARD_INSTANCE =>
        {
            let named = (*quirks.named.lock().unwrap())?;
            let mut value = BytesMut::new();
            bacnet_encoding::primitives::encode_app_object_id(
                &mut value,
                &oid(ObjectType::DEVICE, named),
            );
            Some(value.to_vec())
        }
        _ => None,
    }
}

/// Whether a unicast goes on to the device, after the quirks have had their
/// say: a confirmed request is recorded, and the ones the device would
/// refuse or abort are answered here instead.
fn forwards(
    frame: &bacnet_transport::test_transport::SentFrame,
    quirks: &Quirks,
    sent: &Mutex<Vec<(u8, Instant, u8)>>,
    handle: &Answers,
) -> bool {
    let Ok(decoded) = decode_npdu(frame.npdu.clone()) else {
        return true;
    };
    let apdu = &decoded.payload;
    if !decoded.is_network_message() && apdu.len() >= 4 && apdu[0] >> 4 == 0 {
        let (invoke, service) = (apdu[2], apdu[3]);
        let station = frame.mac.first().copied().unwrap_or_default();
        let count = {
            let mut sent = sent.lock().unwrap();
            sent.push((service, Instant::now(), station));
            sent.len()
        };
        quirks.tried(count + quirks.unsent.load(Ordering::Relaxed));
        let to = decoded.destination.as_ref();
        let beyond = to.is_some_and(|to| to.network != NETWORK);
        if frame.mac.as_slice() == [2] && !beyond {
            let mut held = quirks.held.lock().unwrap();
            held.asked((station, invoke), service, &apdu[4..]);
        }
        if frame.mac.as_slice() == [ELSEWHERE] {
            if let Some(ack) = elsewhere(quirks, apdu) {
                inject_from(handle, [vec![1, 0], ack].concat(), ELSEWHERE);
            }
            return false;
        }
        if service == READ_PROPERTY
            && let Ok(asked) = ReadPropertyRequest::decode(&apdu[4..])
            && asked.property_identifier == PropertyIdentifier::TIME_OF_DEVICE_RESTART
        {
            quirks.timed.lock().unwrap().push(Instant::now());
        }
        if quirks.muted.load(Ordering::Relaxed)
            || quirks.silent.lock().unwrap().takes(service, &apdu[4..])
        {
            return false;
        }
        quirks
            .late
            .lock()
            .unwrap()
            .asked(invoke, service, &apdu[4..]);
        if beyond {
            // The lab device routes nothing. For the station behind it, an
            // RPM gets AI 1's Present_Value (10.0) as if from the station,
            // any other read the station's refusal of the object, but its
            // own name if it has one, and a subscription no answer.
            match service {
                RPM => answer_routed(
                    handle,
                    vec![
                        0x30, invoke, RPM, 0x0C, 0, 0, 0, 1, 0x1E, 0x29, 0x55, 0x4E, 0x44, 0x41,
                        0x20, 0, 0, 0x4F, 0x1F,
                    ],
                ),
                SUBSCRIBE_COV => {}
                _ => {
                    let class = ErrorClass::OBJECT.to_raw() as u8;
                    let code = ErrorCode::UNKNOWN_OBJECT.to_raw() as u8;
                    let refusal = || vec![0x50, invoke, service, 0x91, class, 0x91, code];
                    let named = elsewhere(quirks, apdu);
                    answer_routed(handle, named.unwrap_or_else(refusal));
                }
            }
            return false;
        }
        if service == READ_PROPERTY
            && let Some(own) = *quirks.own_device.lock().unwrap()
            && let Ok(request) = ReadPropertyRequest::decode(&apdu[4..])
            && request.object_identifier == oid(ObjectType::DEVICE, LAB)
            && request.property_identifier == PropertyIdentifier::OBJECT_IDENTIFIER
        {
            answer_own(handle, invoke, own);
            return false;
        }
        if service == READ_PROPERTY
            && quirks.deny_missing.load(Ordering::Relaxed)
            && let Ok(request) = ReadPropertyRequest::decode(&apdu[4..])
            && request.object_identifier.object_type() == ObjectType::DEVICE
            && ![LAB, ObjectIdentifier::WILDCARD_INSTANCE]
                .contains(&request.object_identifier.instance_number())
        {
            let class = ErrorClass::PROPERTY.to_raw() as u8;
            let code = ErrorCode::UNKNOWN_PROPERTY.to_raw() as u8;
            answer(handle, vec![0x50, invoke, service, 0x91, class, 0x91, code]);
            return false;
        }
        if let Some(failure) = quirks.unnamed.lock().unwrap().fails(service, apdu) {
            answer(handle, failure.apdu(invoke, service));
            return false;
        }
        if service == READ_PROPERTY
            && let Ok(request) = ReadPropertyRequest::decode(&apdu[4..])
            && let Some(value) = faked(quirks, &request)
        {
            let mut ack = BytesMut::from(&[0x30, invoke, READ_PROPERTY][..]);
            // A device read by the wildcard instance answers as itself.
            let named = *quirks.named.lock().unwrap();
            let object = match (request.property_identifier, named) {
                (PropertyIdentifier::OBJECT_IDENTIFIER, Some(named)) => {
                    oid(ObjectType::DEVICE, named)
                }
                _ => request.object_identifier,
            };
            ReadPropertyACK {
                object_identifier: object,
                property_identifier: request.property_identifier,
                property_array_index: None,
                property_value: value,
            }
            .encode(&mut ack)
            .unwrap();
            answer(handle, ack.to_vec());
            return false;
        }
        let wildcard = asks_name(apdu);
        if service == READ_PROPERTY && wildcard && quirks.refuse_wildcard.load(Ordering::Relaxed) {
            let class = ErrorClass::OBJECT.to_raw() as u8;
            let code = ErrorCode::UNKNOWN_OBJECT.to_raw() as u8;
            answer(handle, vec![0x50, invoke, service, 0x91, class, 0x91, code]);
            return false;
        }
        if service == RPM && wildcard && quirks.reject_wildcard_rpm.load(Ordering::Relaxed) {
            let reason = RejectReason::UNRECOGNIZED_SERVICE.to_raw();
            answer(handle, vec![0x60, invoke, reason]);
            return false;
        }
        if service == RPM {
            if quirks.refuse_rpm.load(Ordering::Relaxed) {
                let reason = RejectReason::UNRECOGNIZED_SERVICE.to_raw();
                answer(handle, vec![0x60, invoke, reason]);
                return false;
            }
            let above = quirks.rpm_above.lock().unwrap();
            if let Some((_, failure)) = above.filter(|(most, _)| apdu.len() - 4 > *most) {
                answer(handle, failure.apdu(invoke, service));
                return false;
            }
            if take(&quirks.abort_rpm) {
                let reason = AbortReason::SEGMENTATION_NOT_SUPPORTED.to_raw();
                answer(handle, vec![0x71, invoke, reason]);
                return false;
            }
            if quirks.fail_rpm.load(Ordering::Relaxed) {
                let class = ErrorClass::OBJECT.to_raw() as u8;
                let code = ErrorCode::UNKNOWN_OBJECT.to_raw() as u8;
                answer(handle, vec![0x50, invoke, RPM, 0x91, class, 0x91, code]);
                return false;
            }
        }
        if service == SUBSCRIBE_COV && take(&quirks.swallow_cov) {
            return false;
        }
        if service == SUBSCRIBE_COV && take(&quirks.full_cov) {
            let class = ErrorClass::RESOURCES.to_raw() as u8;
            let code = ErrorCode::NO_SPACE_TO_ADD_LIST_ELEMENT.to_raw() as u8;
            answer(
                handle,
                vec![0x50, invoke, SUBSCRIBE_COV, 0x91, class, 0x91, code],
            );
            return false;
        }
        // A cancel has no lifetime to refuse.
        let lasts = || SubscribeCOVRequest::decode(&apdu[4..]).is_ok_and(|r| r.lifetime.is_some());
        if service == SUBSCRIBE_COV && quirks.short_lifetimes.load(Ordering::Relaxed) && lasts() {
            let class = ErrorClass::SERVICES.to_raw() as u8;
            let code = ErrorCode::VALUE_OUT_OF_RANGE.to_raw() as u8;
            answer(
                handle,
                vec![0x50, invoke, SUBSCRIBE_COV, 0x91, class, 0x91, code],
            );
            return false;
        }
        let refused = quirks.refuse_cov.load(Ordering::Relaxed)
            || (quirks.refuse_cov_property.load(Ordering::Relaxed)
                && service == SUBSCRIBE_COV_PROPERTY);
        if [SUBSCRIBE_COV, SUBSCRIBE_COV_PROPERTY].contains(&service) && refused {
            let reason = RejectReason::UNRECOGNIZED_SERVICE.to_raw();
            answer(handle, vec![0x60, invoke, reason]);
            return false;
        }
        true
    } else {
        !quirks.muted.load(Ordering::Relaxed)
    }
}
