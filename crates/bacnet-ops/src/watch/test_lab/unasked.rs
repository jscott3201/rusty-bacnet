//! What the lab device's MAC sends the client unasked: an I-Am and COV
//! notifications.

use bacnet_encoding::apdu::{Apdu, UnconfirmedRequest, encode_apdu};
use bacnet_services::cov::CovNotificationRequest;
use bacnet_services::who_is::IAmRequest;
use bacnet_types::constructed::BACnetPropertyValue;
use bacnet_types::enums::{ObjectType, PropertyIdentifier, Segmentation, UnconfirmedServiceChoice};
use bacnet_types::primitives::ObjectIdentifier;
use bytes::BytesMut;

use super::link::inject;
use super::{Lab, oid};

impl Lab {
    /// An I-Am for device `instance` from the lab device's MAC: another
    /// device announcing itself there when `instance` isn't [`LAB`].
    pub(in crate::watch) fn announce(&self, instance: u32) {
        let mut service = BytesMut::new();
        IAmRequest {
            object_identifier: oid(ObjectType::DEVICE, instance),
            max_apdu_length: 1476,
            segmentation_supported: Segmentation::NO_SEGMENTATION,
            vendor_id: 42,
        }
        .encode(&mut service);
        self.unconfirmed(UnconfirmedServiceChoice::I_AM, service);
    }

    /// An UnconfirmedCOVNotification from the lab device's MAC to
    /// subscriber `process`, as from device `instance`: `object`'s
    /// Present_Value is `value`.
    pub(in crate::watch) fn notify(
        &self,
        process: u32,
        instance: u32,
        object: ObjectIdentifier,
        value: f32,
    ) {
        let real = [&[0x44][..], &value.to_be_bytes()].concat();
        let values = vec![(PropertyIdentifier::PRESENT_VALUE, real)];
        self.notify_values(process, instance, object, values);
    }

    /// An UnconfirmedCOVNotification from the lab device's MAC to
    /// subscriber `process`, as from device `instance`, about `object`,
    /// carrying `values` (encoded).
    pub(in crate::watch) fn notify_values(
        &self,
        process: u32,
        instance: u32,
        object: ObjectIdentifier,
        values: Vec<(PropertyIdentifier, Vec<u8>)>,
    ) {
        let mut service = BytesMut::new();
        CovNotificationRequest {
            subscriber_process_identifier: process,
            initiating_device_identifier: oid(ObjectType::DEVICE, instance),
            monitored_object_identifier: object,
            time_remaining: 300,
            list_of_values: values
                .into_iter()
                .map(|(property_identifier, value)| BACnetPropertyValue {
                    property_identifier,
                    property_array_index: None,
                    value,
                    priority: None,
                })
                .collect(),
        }
        .encode(&mut service)
        .unwrap();
        self.unconfirmed(
            UnconfirmedServiceChoice::UNCONFIRMED_COV_NOTIFICATION,
            service,
        );
    }

    fn unconfirmed(&self, service_choice: UnconfirmedServiceChoice, service: BytesMut) {
        let apdu = Apdu::UnconfirmedRequest(UnconfirmedRequest {
            service_choice,
            service_request: service.freeze(),
        });
        let mut frame = BytesMut::from(&[1u8, 0][..]);
        encode_apdu(&mut frame, &apdu).unwrap();
        inject(&self.link, frame.to_vec());
    }
}
