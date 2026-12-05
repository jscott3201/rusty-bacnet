//! A read that doesn't decode is answered while a writer holds the
//! database. ReadPropertyMultiple (#2918) decodes its request before it
//! takes the read guard. ReadProperty (#2943) does so only when the guard is
//! contended; when the guard is free, it takes the guard and decodes under
//! it. The answer is the Reject either gives with no writer, and so is the
//! answer to one sent while a writer waits behind a reader. A read that
//! decodes waits for the writer, and is answered once it is done; behind a
//! queued writer it doesn't join the reader, which `try_read` on
//! ReadProperty's common path must not allow.
use super::*;

/// An object identifier and nothing after it: no property identifier for a
/// ReadProperty, no list of references for a ReadPropertyMultiple.
const OBJECT_ONLY: [u8; 5] = [0x0C, 0x00, 0x00, 0x00, 0x01];

/// The APDU of the one frame in `sent`.
fn only_answer(sent: &[test_transport::SentFrame]) -> Bytes {
    assert_eq!(sent.len(), 1, "{sent:?}");
    sent[0].decode_npdu().payload
}

#[tokio::test(start_paused = true)]
async fn a_read_that_does_not_decode_is_answered_while_a_writer_holds_the_database() {
    let mut parity = Parity::start().await;
    let database = Arc::clone(parity.server.database());
    for service in [
        ConfirmedServiceChoice::READ_PROPERTY,
        ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE,
    ] {
        let malformed = confirmed(10, service, &OBJECT_ONLY, 1476);
        let unheld = only_answer(&parity.deliver(&malformed).await);
        // Reject, invoke ID 10, MISSING_REQUIRED_PARAMETER.
        assert_eq!(&unheld[..], [0x60, 0x0A, 0x05], "{service:?}");
        let writer = database.write().await;
        let held = parity.deliver(&malformed).await;
        drop(writer);
        assert_eq!(only_answer(&held), unheld, "{service:?}");
    }

    // A ReadProperty that decodes waits for the writer.
    let writer = database.write().await;
    let read = read_property(11, oid(ObjectType::ANALOG_INPUT, 1), P::PRESENT_VALUE, None);
    let held = parity.deliver(&read).await;
    assert!(held.is_empty(), "answered under the writer: {held:?}");
    drop(writer);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let answer = bacnet_encoding::apdu::decode_apdu(only_answer(&parity.sent.take())).unwrap();
    assert!(
        matches!(&answer, Apdu::ComplexAck(ack) if ack.invoke_id == 11),
        "{answer:?}"
    );
    parity.server.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_read_that_decodes_does_not_pass_a_queued_writer() {
    let mut parity = Parity::start().await;
    let database = Arc::clone(parity.server.database());
    // A reader holds the database and a writer queues behind it.
    let reader = database.read().await;
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let writer = tokio::spawn({
        let database = Arc::clone(&database);
        async move {
            let held = database.write().await;
            released.await.ok();
            drop(held);
        }
    });
    let mut polls = 0;
    while database.try_read().is_ok() {
        polls += 1;
        assert!(polls < 64, "the writer never queued");
        tokio::task::yield_now().await;
    }

    // Behind a queued writer, a read that doesn't decode is still answered
    // at once, with the Reject it draws unheld.
    for service in [
        ConfirmedServiceChoice::READ_PROPERTY,
        ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE,
    ] {
        let malformed = confirmed(12, service, &OBJECT_ONLY, 1476);
        let answer = only_answer(&parity.deliver(&malformed).await);
        assert_eq!(&answer[..], [0x60, 0x0C, 0x05], "{service:?}");
    }

    // A ReadProperty that decodes neither joins the reader nor passes the
    // writer: it is answered only once the writer is done.
    let read = read_property(13, oid(ObjectType::ANALOG_INPUT, 1), P::PRESENT_VALUE, None);
    let held = parity.deliver(&read).await;
    assert!(held.is_empty(), "answered beside the reader: {held:?}");
    drop(reader);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let held = parity.sent.take();
    assert!(held.is_empty(), "answered under the writer: {held:?}");
    release.send(()).unwrap();
    writer.await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let answer = bacnet_encoding::apdu::decode_apdu(only_answer(&parity.sent.take())).unwrap();
    assert!(
        matches!(&answer, Apdu::ComplexAck(ack) if ack.invoke_id == 13),
        "{answer:?}"
    );
    parity.server.stop().await.unwrap();
}
