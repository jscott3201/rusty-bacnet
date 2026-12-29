//! Reads that carry a proof (#3234) and go on past a request left
//! unanswered: the proof is the probe, each row asked alone has its own, and
//! neither a value read by ReadProperty nor a silence counts without one
//! after it. The lab and the other device are [`tests`](super::tests)'s.

use bacnet_services::read_property::ReadPropertyRequest;
use bacnet_services::rpm::ReadPropertyMultipleRequest;
use bacnet_types::enums::{AbortReason, RejectReason};

use super::super::Room;
use super::super::isolate::{Ask, Isolated, Probes, Way};
use super::tests::Went::{Ask as Asks, Proof as Alone, Proven};
use super::tests::{
    Link, UNITS, VALUE, another, assert_own, input, keys, output, proof, read, row, rows, went,
};
use super::*;
use crate::client::read_many_tests::{Script, Service, scripted};
use crate::client::tests::{lab_at, lab_on, stop};
use crate::client::tries::{Attempts, Tries};

/// Whether the request asks for something of the output.
fn asks_output(service: Service, data: &[u8]) -> bool {
    match service {
        Service::Rp => {
            let asked = ReadPropertyRequest::decode(data).unwrap();
            asked.object_identifier == output()
        }
        Service::Rpm => {
            let asked = ReadPropertyMultipleRequest::decode(data).unwrap();
            let mut specs = asked.list_of_read_access_specs.iter();
            specs.any(|spec| spec.object_identifier == output())
        }
    }
}

/// Acceptance: rows asked alone after a silence each carry the proof, and it
/// is the probe before them. An object is silent only with a proof after
/// that, which the next row's request brings, or a probe after the last.
#[tokio::test(start_paused = true)]
async fn rows_asked_alone_carry_the_proof() {
    let link: Link = |inner| {
        scripted(inner, |service, _, data| match asks_output(service, data) {
            true => Script::Silent,
            false => Script::Forward,
        })
    };
    let (Isolated { read: some, found }, sent) = read(link, &rows(3), true).await;
    let first = [Proven(3), Alone, Proven(1), Proven(1), Asks, Proven(1)];
    assert_eq!(sent, first);
    let found = found.unwrap();
    assert_eq!((keys(&some), found.silent), (vec![0, 2], vec![1]));
    assert_eq!(found.probed.len(), 1);

    let (Isolated { read: some, found }, sent) = read(link, &rows(2), true).await;
    let last = [Proven(2), Alone, Proven(1), Proven(1), Asks, Alone];
    assert_eq!(sent, last);
    let found = found.unwrap();
    assert_eq!((keys(&some), found.silent), (vec![0], vec![1]));

    // The same, but another device answers that last probe.
    let exchanged: Link = |inner| {
        scripted(inner, |service, n, data| {
            match (asks_output(service, data), service, n) {
                (true, ..) => Script::Silent,
                (false, Service::Rp, 2) => another(service, data),
                _ => Script::Forward,
            }
        })
    };
    let (Isolated { read: none, found }, sent) = read(exchanged, &rows(2), true).await;
    assert_eq!(sent, last);
    assert_eq!(none.unproven, Some(Unproven::Refuted));
    let found = found.unwrap();
    assert_eq!((keys(&none), found.silent), (vec![], vec![]));
}

/// What was found silent is taken back with the rows if the proof doesn't
/// hold after it, however much else the device answered since; if another
/// device answers, so is what a proof came after.
#[tokio::test(start_paused = true)]
async fn an_object_is_silent_only_with_a_proof_after_it() {
    let rows = [row(0, output(), &[VALUE]), row(1, input(), &[VALUE])];
    // The first ReadProperty of the output, the probe, and the second, which
    // settles it; then the input, and the proof after that.
    let sent = [Alone, Asks, Alone, Asks, Asks, Alone];
    let silent: Link = |inner| {
        scripted(inner, |service, _, data| match asks_output(service, data) {
            true => Script::Silent,
            false => Script::Forward,
        })
    };
    let (Isolated { read: some, found }, went) = read(silent, &rows, false).await;
    assert_eq!(went, sent);
    assert_eq!((keys(&some), found.unwrap().silent), (vec![1], vec![0]));

    let unclear: Link = |inner| {
        scripted(inner, |service, n, data| {
            match (asks_output(service, data), n) {
                (true, _) => Script::Silent,
                (false, 5) => Script::Reject(RejectReason::OTHER),
                _ => Script::Forward,
            }
        })
    };
    let (Isolated { read: none, found }, went) = read(unclear, &rows, false).await;
    assert_eq!(went, sent);
    let found = found.unwrap();
    assert_eq!((keys(&none), found.silent), (vec![], vec![]));
    assert_eq!(
        (none.unproven, found.unasked),
        (Some(Unproven::Unclear), vec![])
    );

    let exchanged: Link = |inner| {
        scripted(inner, |service, n, data| {
            match (asks_output(service, data), service, n) {
                (true, ..) => Script::Silent,
                (false, Service::Rpm, 3) => another(service, data),
                _ => Script::Forward,
            }
        })
    };
    let rows = [&rows[..], &[row(2, input(), &[UNITS])]].concat();
    let (Isolated { read: none, found }, went) = read(exchanged, &rows, true).await;
    let batches = [Proven(3), Alone, Proven(1), Asks, Proven(1), Proven(1)];
    assert_eq!(went, batches);
    let found = found.unwrap();
    assert_eq!((keys(&none), found.silent), (vec![], vec![]));
}

/// A row asked alone fails its request and leaves the proof unanswered: it
/// isn't settled, and those after it are asked.
#[tokio::test(start_paused = true)]
async fn a_proof_lost_for_a_row_alone_leaves_that_row_unasked() {
    let link: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rpm, 0) | (Service::Rp, 1) => Script::Silent,
            (Service::Rpm, 1) => Script::Abort(AbortReason::OTHER),
            _ => Script::Forward,
        })
    };
    let (Isolated { read, found }, sent) = read(link, &rows(2), true).await;
    assert_eq!(sent, [Proven(2), Alone, Proven(1), Alone, Proven(1)]);
    assert_eq!((keys(&read), found.unwrap().unasked), (vec![1], vec![0]));
    assert!(read.stopped.is_none() && read.unproven.is_none());
}

/// Whatever the probes would ask for, on a way that proves its device they
/// ask for the proof: another answer wouldn't tell which device is there.
#[tokio::test(start_paused = true)]
async fn every_probe_asks_for_the_proof() {
    let link: Link = |inner| scripted(inner, |_, _, _| Script::Silent);
    let (client, server) = lab_on(link).await;
    let (tries, at) = (Tries::default(), lab_at());
    let way = Way::to(client.low_level(), client.limits(), &at, &tries).await;
    let way = way.unwrap().proving(proof());
    let target = |key, object| Ask {
        key,
        object,
        property: (VALUE, None),
    };
    let probes = Probes {
        targets: vec![target(0, input()), target(1, output())],
        ..Probes::of_the_proof(3, false, tries.clone())
    };
    way.probe(&probes, |_| false).await;
    assert_eq!(went(&client), [Alone; 3]);
    drop(way);
    stop(client, server).await;
}

/// A row whose request goes unanswered for its size is read one property at
/// a time: its values wait for a proof after them, and what its silence
/// taught of the size does too.
#[tokio::test(start_paused = true)]
async fn values_read_after_a_silence_wait_for_their_proof() {
    let rows = [row(0, input(), &[VALUE, UNITS])];
    let sent = [Proven(2), Alone, Asks, Asks, Alone];
    let link: Link = |inner| {
        scripted(inner, |service, _, _| match service {
            Service::Rpm => Script::Silent,
            Service::Rp => Script::Forward,
        })
    };
    let (Isolated { read: all, found }, went) = read(link, &rows, true).await;
    assert_eq!(went, sent);
    assert_eq!((keys(&all), found.unwrap().missed), (vec![0], Some(2)));
    assert_own(&all.rows);

    // The proof after them lost once: the device is there, and they are none.
    let lost: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rpm, _) | (Service::Rp, 3) => Script::Silent,
            _ => Script::Forward,
        })
    };
    let (Isolated { read: none, found }, went) = read(lost, &rows, true).await;
    assert_eq!(went, [&sent[..], &[Alone]].concat());
    assert_eq!((keys(&none), found.unwrap().unasked), (vec![], vec![0]));
    assert!(none.stopped.is_none() && none.unproven.is_none());

    let silent: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rp, 0..=2) => Script::Forward,
            _ => Script::Silent,
        })
    };
    let (Isolated { read: gone, found }, went) = read(silent, &rows, true).await;
    assert_eq!(went, [&sent[..], &[Alone]].concat());
    assert_eq!((keys(&gone), found.unwrap().missed), (vec![], None));
    assert!(gone.stopped.is_some());

    let exchanged: Link = |inner| {
        scripted(inner, |service, n, data| match (service, n) {
            (Service::Rpm, _) => Script::Silent,
            (Service::Rp, 0 | 1) => Script::Forward,
            (Service::Rp, _) => another(service, data),
        })
    };
    let (Isolated { read: none, found }, went) = read(exchanged, &rows, true).await;
    assert_eq!(went, sent);
    assert_eq!(none.unproven, Some(Unproven::Refuted));
    assert_eq!((keys(&none), found.unwrap().missed), (vec![], None));
}

/// By ReadProperty, a request in the middle goes unanswered: the proof that
/// follows it decides of the values before it. One that holds keeps them;
/// one that goes unanswered too drops them, that of a row begun included,
/// which is read anew, and the one that then holds brings none back.
#[tokio::test(start_paused = true)]
async fn the_first_proof_after_the_values_decides() {
    let rows = [row(0, input(), &[VALUE]), row(1, input(), &[VALUE, UNITS])];
    let held: Link = |inner| {
        scripted(inner, |_, n, _| match n {
            3 => Script::Silent,
            _ => Script::Forward,
        })
    };
    let (Isolated { read: all, found }, sent) = read(held, &rows, false).await;
    assert_eq!(sent, [Alone, Asks, Asks, Asks, Alone, Asks, Alone]);
    assert_eq!((keys(&all), found.unwrap().unasked), (vec![0, 1], vec![]));
    assert_own(&all.rows);

    let lost: Link = |inner| {
        scripted(inner, |_, n, _| match n {
            3 | 4 => Script::Silent,
            _ => Script::Forward,
        })
    };
    let (Isolated { read: some, found }, sent) = read(lost, &rows, false).await;
    let first = [Alone, Asks, Asks, Asks, Alone];
    assert_eq!(sent, [&first[..], &[Alone, Asks, Asks, Alone]].concat());
    assert_eq!((keys(&some), found.unwrap().unasked), (vec![1], vec![0]));
    assert_eq!(some.rows[0].1.as_ref().map(Vec::len).unwrap(), 2);
}

/// Among the rows asked alone, one fails its request and leaves the proof
/// after that unanswered, so the values read by ReadProperty before it are
/// dropped with it: the next row's proof comes too late for them.
#[tokio::test(start_paused = true)]
async fn a_proof_lost_among_rows_alone_drops_the_values_before_it() {
    let link: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rpm, 0 | 1) | (Service::Rp, 3) => Script::Silent,
            (Service::Rpm, 2) => Script::Abort(AbortReason::OTHER),
            _ => Script::Forward,
        })
    };
    let mut rows = rows(3);
    rows[0].wanted.push((UNITS, None));
    let (Isolated { read: some, found }, sent) = read(link, &rows, true).await;
    let alone = [Proven(2), Asks, Asks, Proven(1), Alone, Proven(1)];
    assert_eq!(sent, [&[Proven(4), Alone], &alone[..]].concat());
    assert_eq!((keys(&some), found.unwrap().unasked), (vec![2], vec![0, 1]));

    // So they are if that request goes unanswered, with the proof it has.
    let silent: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rpm, _) => Script::Silent,
            _ => Script::Forward,
        })
    };
    let (Isolated { read: some, found }, sent) = read(silent, &rows, true).await;
    let alone = [Proven(2), Asks, Asks, Proven(1), Asks, Asks, Alone];
    assert_eq!(sent, [&[Proven(4), Alone], &alone[..]].concat());
    assert_eq!((keys(&some), found.unwrap().unasked), (vec![1, 2], vec![0]));
}

/// Rows read a row at a time, which nothing asks further after a silence:
/// what waits for its proof then isn't given, and the read ended before it.
#[tokio::test(start_paused = true)]
async fn rows_that_wait_when_a_read_gives_up_are_not_read() {
    let link: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rpm, 1) => Script::Abort(AbortReason::BUFFER_OVERFLOW),
            (Service::Rpm, 2) => Script::Silent,
            _ => Script::Forward,
        })
    };
    let (client, server) = lab_on(link).await;
    let (tries, at) = (Tries::default(), lab_at());
    let way = Way::to(client.low_level(), client.limits(), &at, &tries).await;
    let way = way.unwrap().proving(proof());
    let read = way
        .each(&rows(4), Room::default(), (true, Attempts::Budget))
        .await;
    let read = read.unwrap();
    let sent = went(&client);
    assert_eq!(sent, [Proven(1), Proven(1), Alone, Asks, Proven(1)]);
    assert_eq!(
        (keys(&read), read.unanswered()),
        (vec![0], Some((1..1, false)))
    );
    assert!(read.stopped.is_some() && !read.partial);
    drop(way);
    stop(client, server).await;
}
