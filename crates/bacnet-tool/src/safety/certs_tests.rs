//! Which Files a device's BACnet/SC ports name (#3117), without a network:
//! the reasons a File is for a person only, each failure's own text, and
//! the session's memory, one read for a device, apart for each instance at
//! an address and dropped once the tool changes the references.

use std::cell::Cell;
use std::time::Duration;

use bacnet_types::enums::{RejectReason, Segmentation};
use bacnet_types::error::SegmentationError;

use super::*;

fn file(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::FILE, instance).unwrap()
}

fn at(last: u8) -> DeviceAddress {
    DeviceAddress::local(&[10, 0, 0, last, 0xBA, 0xC0]).unwrap()
}

/// A File the ports name is for a person only, as is any File when they
/// couldn't be learned, with that reason; another File isn't.
#[test]
fn a_file_a_port_names_or_one_unlearned_is_for_a_person() {
    let named = [file(5), file(6), file(7)];
    assert_eq!(judged(file(5), Ok(&named)), Some(CERTIFICATE_FILE));
    assert_eq!(judged(file(9), Ok(&named)), None);
    assert_eq!(judged(file(9), Ok(&[])), None, "names none");
    assert_eq!(judged(file(9), Err(&SILENT.into())), Some(SILENT));
    let part = Unlearned {
        why: SILENT,
        named: named.to_vec(),
    };
    assert_eq!(judged(file(5), Err(&part)), Some(CERTIFICATE_FILE));
    assert_eq!(judged(file(9), Err(&part)), Some(SILENT));
}

/// A File's File_Size waits on the references; nothing else does. A write
/// to what the read reads of a Network Port changes them.
#[test]
fn what_reaches_a_file_and_what_changes_the_references() {
    use ObjectType as O;
    use PropertyIdentifier as P;
    assert!(reached(O::FILE, P::FILE_SIZE));
    assert!(!reached(O::FILE, P::DESCRIPTION));
    assert!(!reached(O::ANALOG_VALUE, P::FILE_SIZE));
    for property in ScPortFiles::PROPERTIES {
        assert!(changes_references(O::NETWORK_PORT, property), "{property}");
        assert!(!changes_references(O::FILE, property), "{property}");
    }
    assert!(!changes_references(O::NETWORK_PORT, P::DESCRIPTION));
}

/// Each way the read fails has its own text, which says the tool couldn't
/// learn whether the File holds a certificate. A timeout is silence, also
/// as the transaction's Abort; any other Abort is never the device's
/// answer; a read too long, the device's refusal and the client's own
/// failure each say so.
#[test]
fn each_failure_says_why_the_files_are_unknown() {
    let abort = |reason| Error::Remote(RemoteError::Abort { reason });
    let cases = [
        (Error::Timeout(Duration::from_secs(3)), SILENT),
        (abort(AbortReason::TSM_TIMEOUT), SILENT),
        (abort(AbortReason::SEGMENTATION_NOT_SUPPORTED), TOO_LONG),
        (abort(AbortReason::BUFFER_OVERFLOW), TOO_LONG),
        (abort(AbortReason::OTHER), ABORTED),
        (abort(AbortReason::SECURITY_ERROR), ABORTED),
        (
            Error::Segmentation(SegmentationError::PeerCannotReceive {
                capability: Segmentation::NO_SEGMENTATION,
            }),
            TOO_LONG,
        ),
        (
            Error::Remote(RemoteError::Reject {
                reason: RejectReason::UNRECOGNIZED_SERVICE,
            }),
            REFUSED,
        ),
        (
            Error::UnknownDevice {
                device: "2:0x05".into(),
            },
            UNSENT,
        ),
    ];
    for (error, why) in cases {
        assert_eq!(unlearned(&error), why, "{error}");
    }
    let all = [
        SILENT,
        ABORTED,
        TOO_LONG,
        UNNAMED,
        VENDOR_TYPE,
        REFUSED,
        PARTIAL_LIST,
        UNSENT,
        UNDECODED,
        ODD_LIST,
        ODD_REQUEST,
        FAILED,
        UNADDRESSED,
    ];
    for (i, why) in all.iter().enumerate() {
        assert!(
            why.starts_with(
                "the tool could not learn whether this File holds a BACnet/SC port's certificate ("
            ),
            "{why}"
        );
        assert!(why.ends_with("), so it is treated as one"), "{why}");
        assert!(!all[..i].contains(why), "{why} twice");
    }
}

/// What `read` hands back once it is polled, counting each read.
async fn counted(
    reads: &Cell<u32>,
    files: Result<Vec<ObjectIdentifier>, &'static str>,
) -> Result<Vec<ObjectIdentifier>, Unlearned> {
    reads.set(reads.get() + 1);
    files.map_err(Unlearned::from)
}

/// One read serves every write to a device; another instance at the same
/// address (a device re-addressed, or another one there now) is read for
/// itself; a read that failed isn't kept.
#[tokio::test]
async fn the_session_reads_each_device_once() {
    let known = CertFiles::new();
    let reads = Cell::new(0);
    let named = vec![file(5)];
    for _ in 0..3 {
        let got = known.or_read((7, at(2)), counted(&reads, Ok(named.clone())));
        assert_eq!(&*got.await.unwrap(), named.as_slice());
    }
    assert_eq!(reads.get(), 1, "one read for many writes");

    let other = known.or_read((8, at(2)), counted(&reads, Ok(Vec::new())));
    assert!(other.await.unwrap().is_empty(), "device 8 names none");
    assert_eq!(reads.get(), 2, "another instance at that address is read");
    let moved = known.or_read((7, at(3)), counted(&reads, Ok(Vec::new())));
    assert!(moved.await.unwrap().is_empty());
    assert_eq!(reads.get(), 3, "device 7 at another address is read");

    for _ in 0..2 {
        let silent = known.or_read((9, at(4)), counted(&reads, Err(SILENT)));
        assert_eq!(silent.await.unwrap_err().why, SILENT);
    }
    assert_eq!(reads.get(), 5, "a failure is read again");
}

/// Once the tool changes a device, it is read again at every address
/// before its next File write, and the Files it named before stay for a
/// person only beside those it names now: what the session knew only
/// errs toward a person. Another device is left as known. A read that was
/// out across the change is kept stale: the Files it saw stay, and the
/// device is read again. One that fails after it is a failure, whatever
/// was known.
#[tokio::test]
async fn a_device_the_tool_changes_is_read_again_keeping_what_it_named() {
    let known = CertFiles::new();
    let reads = Cell::new(0);
    let read = |key, files| known.or_read(key, counted(&reads, files));
    assert_eq!(
        &*read((7, at(2)), Ok(vec![file(5)])).await.unwrap(),
        [file(5)]
    );
    assert!(read((7, at(3)), Ok(Vec::new())).await.unwrap().is_empty());
    assert!(read((8, at(2)), Ok(Vec::new())).await.unwrap().is_empty());
    assert_eq!(reads.get(), 3);

    known.forget(7);
    let again = read((7, at(2)), Ok(vec![file(9)])).await.unwrap();
    assert_eq!(&*again, [file(9), file(5)], "File 5 stays");
    let moved = read((7, at(3)), Ok(vec![file(6)])).await.unwrap();
    assert_eq!(&*moved, [file(6)], "at the other address too");
    assert_eq!(reads.get(), 5, "read again after the forget");
    let kept = read((8, at(2)), Ok(vec![file(1)])).await.unwrap();
    assert!(kept.is_empty(), "device 8 is kept");
    assert_eq!(reads.get(), 5);

    // A read out while the tool changes the device is kept, stale.
    known.forget(7);
    let racing = known.or_read((7, at(2)), async {
        known.forget(7);
        counted(&reads, Ok(vec![file(4)])).await
    });
    assert_eq!(&*racing.await.unwrap(), [file(4), file(9), file(5)]);
    let after = read((7, at(2)), Ok(Vec::new())).await.unwrap();
    assert_eq!(
        &*after,
        [file(4), file(9), file(5)],
        "read again, File 4 kept"
    );
    assert_eq!(reads.get(), 7);
    let fresh = read((7, at(2)), Ok(vec![file(1)])).await.unwrap();
    assert_eq!(&*fresh, [file(4), file(9), file(5)], "fresh: not read");
    assert_eq!(reads.get(), 7);

    known.forget(7);
    let failed = read((7, at(2)), Err(ABORTED)).await;
    assert_eq!(
        failed.unwrap_err().why,
        ABORTED,
        "a failure, whatever was known"
    );
}
