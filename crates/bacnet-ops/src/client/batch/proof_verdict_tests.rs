//! What a proof's answer says and what it teaches (#3234): another device
//! answers under its own identifier, or a read ends for want of the proof
//! while rows read by ReadProperty wait for one. The lab and the other device
//! are [`tests`](super::tests)'s.

use std::time::Duration;

use bacnet_client::client::{ClientConfig, ClientOptions};
use bacnet_services::rpm::{ReadAccessResult, ReadPropertyMultipleACK, ReadResultElement};
use bacnet_types::enums::AbortReason;
use bacnet_types::request_settings::RequestSettings;

use super::super::Room;
use super::super::isolate::{self, Isolated, ProbeEnd, Probes, Way};
use super::tests::Went::{Ask as Asks, Proof as Alone, Proven};
use super::tests::{Link, UNITS, another, keys, proof, read, rows, went};
use super::*;
use crate::client::read_many_tests::{Script, Service, scripted};
use crate::client::tests::{LAB, lab_at, lab_on, lab_with, stop};
use crate::client::tries::{Attempts, Tries};
use crate::client::write_tests::failing;
use crate::limits::RequestLimits;

fn device(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap()
}

fn identifier(object: ObjectIdentifier) -> Vec<u8> {
    let mut value = BytesMut::new();
    encode_app_object_id(&mut value, &object);
    value.to_vec()
}

/// The answer to `data` for the proof alone, as the Object_Identifier of
/// `object`: `value`. The rest of a ReadPropertyMultiple isn't answered.
fn under(service: Service, object: ObjectIdentifier, value: ObjectIdentifier) -> Script {
    let mut ack = BytesMut::new();
    match service {
        Service::Rp => ReadPropertyACK {
            object_identifier: object,
            property_identifier: READS.0,
            property_array_index: READS.1,
            property_value: identifier(value),
        }
        .encode(&mut ack)
        .unwrap(),
        Service::Rpm => ReadPropertyMultipleACK {
            list_of_read_access_results: vec![ReadAccessResult {
                object_identifier: object,
                list_of_results: vec![ReadResultElement {
                    property_identifier: READS.0,
                    property_array_index: READS.1,
                    property_value: Some(Bytes::from(identifier(value))),
                    error: None,
                }],
            }],
        }
        .encode(&mut ack)
        .unwrap(),
    }
    Script::Ack(ack.to_vec())
}

/// The issue's "or answers with another identifier", by either service: some
/// devices answer for whatever Device object is asked for under their own
/// identifier, which matches no request. It is another device all the same.
/// One that names another object but this device says neither.
#[tokio::test(start_paused = true)]
async fn an_answer_under_another_device_identifier_is_another_devices() {
    let own: Link = |inner| {
        scripted(inner, |service, _, _| {
            under(service, device(LAB + 1), device(LAB + 1))
        })
    };
    let muddled: Link = |inner| {
        scripted(inner, |service, _, _| {
            under(service, device(LAB + 1), device(LAB))
        })
    };
    for (link, says) in [(own, Unproven::Refuted), (muddled, Unproven::Unclear)] {
        for (rpm, went) in [(true, Proven(2)), (false, Alone)] {
            let (Isolated { read, .. }, sent) = read(link, &rows(2), rpm).await;
            assert_eq!((sent, keys(&read)), (vec![went], vec![]));
            assert_eq!(read.unproven, Some(says), "{rpm}");
        }
    }
    // Nor does an answer for another object.
    let other: Link = |inner| {
        scripted(inner, |service, _, _| {
            let input = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
            under(service, input, device(LAB + 1))
        })
    };
    let (Isolated { read, .. }, _) = read(other, &rows(2), true).await;
    assert_eq!(read.unproven, Some(Unproven::Unclear));
}

/// Rows read by ReadProperty wait for a proof as the next batch goes. Its
/// answer has none, or it fails and the proof after that never comes, or it
/// goes unanswered with the proof it carries: the rows aren't given, whatever
/// the device says later.
#[tokio::test(start_paused = true)]
async fn a_batch_that_proves_nothing_gives_no_row_before_it() {
    /// The first batch fails as a whole, the second as `then` says; the
    /// ReadProperties are answered up to the `lost`.
    fn after(service: Service, n: usize, then: Script, lost: std::ops::Range<usize>) -> Script {
        match (service, n) {
            (Service::Rpm, 0) => Script::Abort(AbortReason::OTHER),
            (Service::Rpm, 1) => then,
            (Service::Rp, n) if lost.contains(&n) => Script::Silent,
            _ => Script::Forward,
        }
    }
    let mut first = vec![Proven(16), Alone];
    first.extend([Asks; 16]);
    first.push(Proven(4));
    let sent = |more: &[_]| [&first[..], more].concat();

    let unclear: Link = |inner| {
        scripted(inner, |s, n, _| {
            let input = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
            after(s, n, under(s, input, input), 0..0)
        })
    };
    let (Isolated { read: none, .. }, went) = read(unclear, &rows(20), true).await;
    assert_eq!(went, sent(&[]));
    assert_eq!(none.unproven, Some(Unproven::Unclear));
    assert!(none.rows.is_empty());

    let gone: Link = |inner| {
        scripted(inner, |s, n, _| {
            after(s, n, Script::Abort(AbortReason::OTHER), 17..99)
        })
    };
    let (Isolated { read: none, .. }, went) = read(gone, &rows(20), true).await;
    assert_eq!(went, sent(&[Alone, Alone, Alone]));
    assert!(none.stopped.is_some());
    assert!(none.rows.is_empty());

    let once: Link = |inner| {
        scripted(inner, |s, n, _| {
            after(s, n, Script::Abort(AbortReason::OTHER), 17..18)
        })
    };
    let silent: Link = |inner| scripted(inner, |s, n, _| after(s, n, Script::Silent, 0..0));
    for (link, probes) in [(once, 2), (silent, 1)] {
        let (Isolated { read: some, found }, went) = read(link, &rows(20), true).await;
        let probes = vec![Alone; probes];
        assert_eq!(went, sent(&[&probes[..], &[Proven(1); 4]].concat()));
        assert_eq!(keys(&some), [16, 17, 18, 19]);
        assert_eq!(found.unwrap().unasked, Vec::from_iter(0..16), "named");
        assert!(some.stopped.is_none() && some.unproven.is_none());
    }
}

/// A row that fails its request and leaves the proof after that unanswered
/// has cost an ask as any: the read ends after four.
#[tokio::test(start_paused = true)]
async fn proofs_lost_among_rows_alone_end_the_read() {
    let link: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rpm, 0) => Script::Silent,
            (Service::Rpm, _) => Script::Abort(AbortReason::OTHER),
            (Service::Rp, 0) => Script::Forward,
            (Service::Rp, _) => Script::Silent,
        })
    };
    let (Isolated { read, found }, sent) = read(link, &rows(8), true).await;
    let asked = [Proven(1), Alone].repeat(4);
    assert_eq!(sent, [&[Proven(8), Alone], &asked[..]].concat());
    let unasked = found.unwrap().unasked;
    assert_eq!((keys(&read), unasked), (vec![], Vec::from_iter(0..8)));
}

/// The client's own failure to send the proof is no answer to it: the read
/// fails with that, and no device was unclear.
#[tokio::test(start_paused = true)]
async fn a_proof_the_client_cannot_send_says_nothing_of_the_device() {
    let link: Link = |inner| {
        failing(inner, |service, _| {
            (service == Service::Rp).then(|| Error::invalid_argument("the link refused the send"))
        })
    };
    let (client, server) = lab_on(link).await;
    let (tries, at) = (Tries::default(), lab_at());
    let way = Way::to(client.low_level(), client.limits(), &at, &tries).await;
    let way = way.unwrap().proving(proof());
    let probes = Probes::of_the_proof(2, false, tries.clone());
    let read = isolate::read(&way, Room::default(), &rows(2), false, &probes).await;
    assert!(matches!(read, Err(Error::InvalidArgument(_))), "{read:?}");
    let probed = way.probe(&probes, |_: &usize| false).await;
    assert!(matches!(probed.end, ProbeEnd::Failed(_)), "{probed:?}");
    drop(way);
    stop(client, server).await;
}

/// The device answers its proof, or another answers there: a probe says
/// which, under the key of no row.
#[tokio::test(start_paused = true)]
async fn a_probe_says_whether_the_proof_held() {
    let own: Link = |inner| scripted(inner, |_, _, _| Script::Forward);
    let others: Link = |inner| scripted(inner, |service, _, data| another(service, data));
    for (link, says) in [(own, Ok(())), (others, Err(Unproven::Refuted))] {
        let (client, server) = lab_on(link).await;
        let (tries, at) = (Tries::default(), lab_at());
        let way = Way::to(client.low_level(), client.limits(), &at, &tries).await;
        let way = way.unwrap().proving(proof());
        let probes = Probes::<usize>::of_the_proof(3, false, tries.clone());
        let probed = way.probe(&probes, |_| false).await;
        assert!(matches!(probed.end, ProbeEnd::Proved(proved) if proved == says));
        assert_eq!((probed.missed, probed.lost), (vec![], 0));
        assert_eq!(went(&client), [Alone]);
        drop(way);
        stop(client, server).await;
    }
}

/// How often the device's requests have to be sent is learnt from its own
/// answers: another device's, slow as they come, teach nothing, by a read, a
/// probe or a row asked alone; its own do with the proof after them.
#[tokio::test(start_paused = true)]
async fn another_device_teaches_no_attempts() {
    /// The first of each service is heard only when sent again.
    fn slow(n: usize, then: Script) -> Script {
        if n == 0 { Script::Silent } else { then }
    }
    let others: Link = |inner| scripted(inner, |s, n, d| slow(n, another(s, d)));
    let own: Link = |inner| scripted(inner, |_, n, _| slow(n, Script::Forward));
    let config = || ClientConfig {
        requests: RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(1))
            .with_apdu_retries(1),
        ..ClientConfig::default()
    };
    for (link, needed) in [(others, 1), (own, 2)] {
        for (what, rpm) in [("batch", true), ("one by one", false), ("probe", false)] {
            let limits = RequestLimits::new(0);
            let options = ClientOptions::default();
            let (client, server) = lab_with(link, config(), limits, options).await;
            let (tries, at) = (Tries::default(), lab_at());
            let way = Way::to(client.low_level(), client.limits(), &at, &tries).await;
            let way = way.unwrap().proving(proof());
            let probes = Probes::of_the_proof(1, true, tries.clone());
            let refuted = match what {
                "probe" => {
                    let probed = way.probe(&probes, |_: &usize| false).await;
                    matches!(probed.end, ProbeEnd::Proved(Err(_)))
                }
                _ => {
                    let read = isolate::read(&way, Room::default(), &rows(2), rpm, &probes).await;
                    read.unwrap().read.unproven.is_some()
                }
            };
            assert_eq!(refuted, needed == 1, "{what}");
            assert_eq!(tries.needed().get(), needed, "{what}");
            drop(way);
            stop(client, server).await;
        }
    }
}

/// What a slow answer without a proof taught counts within its read, and
/// after it only once a proof holds.
#[tokio::test]
async fn attempts_wait_for_the_proof() {
    let tries = Tries::default();
    let slow = |tries: &Tries| {
        let tries = tries.clone();
        async move {
            let sent = async {
                tries.sent_again_for_test(1);
                Ok(())
            };
            tries.send(Attempts::Budget, sent).await.unwrap();
        }
    };
    let proving = tries.proving();
    slow(&proving).await;
    assert_eq!((proving.needed().get(), tries.needed().get()), (2, 1));
    proving.proved(false);
    assert_eq!((proving.needed().get(), tries.needed().get()), (1, 1));
    // One of a poll's, which the poll's end hands on.
    let poll = proving.of_a_poll();
    slow(&poll).await;
    proving.learn(&poll, false);
    assert_eq!((proving.needed().get(), tries.needed().get()), (2, 1));
    proving.proved(true);
    assert_eq!((proving.needed().get(), tries.needed().get()), (2, 2));
}

/// Rows of several properties, so that every way to read one is taken.
#[tokio::test(start_paused = true)]
async fn a_row_of_two_properties_is_dropped_whole() {
    let link: Link = |inner| {
        scripted(inner, |service, n, data| match (service, n) {
            (Service::Rpm, _) => Script::Silent,
            (Service::Rp, 0 | 1) => Script::Forward,
            (Service::Rp, _) => another(service, data),
        })
    };
    let mut rows = rows(1);
    rows[0].wanted.push((UNITS, None));
    let (Isolated { read, .. }, sent) = read(link, &rows, true).await;
    assert_eq!(sent, [Proven(2), Alone, Asks, Asks, Alone]);
    assert_eq!(
        (keys(&read), read.unproven),
        (vec![], Some(Unproven::Refuted))
    );
}
