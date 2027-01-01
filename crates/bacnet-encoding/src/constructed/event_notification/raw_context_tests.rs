//! The raw-value walk of a notification's opaque members,
//! [`extract_raw_context`]: what it keeps, and where it refuses nesting
//! past the limit or a closing tag that closes another frame (#2916).

use bacnet_types::error::DecodingKind;

use super::property_states::extract_raw_context;
use crate::tags::MAX_CONTEXT_NESTING_DEPTH;

/// `inner` frames `[0]` nested in each other, then the closing tag of the
/// frame `[0]` the caller has already opened.
fn nested(inner: usize) -> Vec<u8> {
    let mut data = vec![0x0E; inner];
    data.extend(vec![0x0F; inner + 1]);
    data
}

#[test]
fn the_walk_keeps_the_value_and_stops_past_its_closing_tag() {
    // Unsigned 5, a [1] frame holding a BOOLEAN, then the closing [2].
    let data = [0x21, 0x05, 0x1E, 0x11, 0x1F, 0x2F, 0x21, 0x07];
    let (value, next) = extract_raw_context(&data, 0, 2).unwrap();
    assert_eq!(value, &data[..5]);
    assert_eq!(next, 6);
    // From an offset inside the data, the value starts there.
    let (value, next) = extract_raw_context(&data, 2, 2).unwrap();
    assert_eq!(value, &data[2..5]);
    assert_eq!(next, 6);
}

#[test]
fn the_walk_takes_the_nesting_limit_and_refuses_one_more() {
    assert_eq!(MAX_CONTEXT_NESTING_DEPTH, 32);
    // The caller's frame is the first of the 32.
    let deepest = nested(31);
    let (value, next) = extract_raw_context(&deepest, 0, 0).unwrap();
    assert_eq!(value, &deepest[..62]);
    assert_eq!(next, 63);

    // The 33rd frame is refused at its opening tag.
    for inner in [32, 33, 300] {
        let error = extract_raw_context(&nested(inner), 0, 0).unwrap_err();
        assert_eq!(
            error.decode_fault(),
            Some((31, DecodingKind::InvalidTag)),
            "{inner}"
        );
    }
}

#[test]
fn the_walk_refuses_a_closing_tag_of_another_frame() {
    // The caller opened [2]; a closing [1] is not its end.
    let error = extract_raw_context(&[0x21, 0x05, 0x1F], 0, 2).unwrap_err();
    assert_eq!(error.decode_fault(), Some((2, DecodingKind::InvalidTag)));
    // Inside a [1] frame, the caller's closing [2] crosses it.
    let error = extract_raw_context(&[0x1E, 0x2F, 0x1F], 0, 2).unwrap_err();
    assert_eq!(error.decode_fault(), Some((1, DecodingKind::InvalidTag)));
}
