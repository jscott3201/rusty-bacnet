//! What a hub learns of a device from one of its requests, on requests that
//! end as told (#3188).

use bacnet_types::error::{RemoteError, SegmentationError};

use super::*;

/// A router on the client's own link.
fn router(last: u8) -> MacAddr {
    MacAddr::from_slice(&[10, 0, 0, last, 0xBA, 0xC0])
}

/// A device's answer to one of the hub's requests, an error of its own too,
/// ends the doubt and shows the way that request went. One that never got
/// there says nothing of either: the client failed it, or it was too long
/// for the link, the path or the device.
#[tokio::test(start_paused = true)]
async fn only_an_answer_says_something_of_the_device() {
    let device = DeviceAddress::new(5, &[1]).unwrap();
    let limits = RequestLimits::new(0);
    let (limit, length) = (480, 500);
    let segments = SegmentationError::TooManySegments { segments: 300 };
    let unsent = [
        Error::SendTooLong { length, limit },
        Error::RoutedPathTooLong { dnet: 5 },
        Error::Segmentation(segments),
        Error::UnknownDevice {
            device: device.to_string(),
        },
    ];
    let reason = bacnet_types::enums::RejectReason::OTHER;
    let refused = Error::Remote(RemoteError::Reject { reason });
    let ends = unsent.map(|error| (Err(error), false));
    for (end, answers) in ends
        .into_iter()
        .chain([(Ok(()), true), (Err(refused), true)])
    {
        let contact = Arc::new(Contact::new(device.clone(), NonZeroU8::MIN));
        contact.doubt();
        contact.learn(&router(9));
        let what = format!("{end:?}");
        let mut end = Some(end);
        let request = in_turns(&limits, &device, || {
            takes_router(&device, &router(8));
            std::future::ready(end.take().expect("it goes once"))
        });
        let _ = Job::new(Arc::clone(&contact), false).run(request).await;
        assert_eq!(contact.in_doubt(), !answers, "{what}");
        let way = if answers { 8 } else { 9 };
        assert_eq!(contact.router(), Some(router(way)), "{what}");
    }
}
