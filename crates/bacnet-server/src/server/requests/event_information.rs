use super::*;
use bacnet_device_core::event::{
    EventInformationFailure, EventSummaryFault, handle_get_event_information_configured,
};

pub(super) fn can_segment(segmentation: Segmentation) -> bool {
    matches!(
        segmentation,
        Segmentation::SEGMENTED_BOTH | Segmentation::SEGMENTED_TRANSMIT
    )
}

pub(super) fn limit(peer: u16, local: u32) -> u16 {
    peer.min(u16::try_from(local).unwrap_or(u16::MAX))
}

pub(super) async fn response(
    db: &RwLock<ObjectDatabase>,
    request: &ConfirmedRequestPdu,
    mut budget: GetEventInformationBudget,
    effective_max_apdu: u16,
    segmented_response_available: bool,
) -> Apdu {
    if !segmented_response_available {
        budget.max_service_ack_bytes =
            budget
                .max_service_ack_bytes
                .min(unsegmented_complex_ack_service_budget(
                    request.invoke_id,
                    request.service_choice,
                    effective_max_apdu,
                ));
    }
    let mut service_ack = BytesMut::new();
    let db = db.read().await;
    match handle_get_event_information_configured(
        &db,
        &request.service_request,
        &mut service_ack,
        budget,
    ) {
        Ok(()) => Apdu::ComplexAck(ComplexAck {
            segmented: false,
            more_follows: false,
            invoke_id: request.invoke_id,
            sequence_number: None,
            proposed_window_size: None,
            service_choice: request.service_choice,
            service_ack: service_ack.freeze(),
        }),
        Err(EventInformationFailure::Service(error)) => {
            bacnet_device_core::reply::error_apdu(request.invoke_id, request.service_choice, &error)
        }
        Err(EventInformationFailure::Projection(problem)) => {
            warn!(
                object_identifier = ?problem.object_identifier,
                reason = %describe(&problem.fault),
                "GetEventInformation projection failed"
            );
            bacnet_device_core::reply::error_apdu(
                request.invoke_id,
                request.service_choice,
                &problem.to_error(),
            )
        }
        Err(failure) => Apdu::Abort(AbortPdu {
            sent_by_server: true,
            invoke_id: request.invoke_id,
            abort_reason: match failure {
                EventInformationFailure::Objects => AbortReason::OUT_OF_RESOURCES,
                _ => AbortReason::BUFFER_OVERFLOW,
            },
        }),
    }
}

pub(super) fn unsegmented_complex_ack_service_budget(
    invoke_id: u8,
    service_choice: ConfirmedServiceChoice,
    max_apdu: u16,
) -> usize {
    let envelope = Apdu::ComplexAck(ComplexAck {
        segmented: false,
        more_follows: false,
        invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice,
        service_ack: Bytes::new(),
    });
    let mut encoded = BytesMut::new();
    encode_apdu(&mut encoded, &envelope).expect("valid empty ComplexACK encoding");
    usize::from(max_apdu).saturating_sub(encoded.len())
}

/// The reason a summary failed, as the projection once logged it.
fn describe(fault: &EventSummaryFault) -> String {
    use EventSummaryFault as F;
    let coordinate = |transition: &bacnet_objects::event::EventTransition| match transition {
        bacnet_objects::event::EventTransition::ToOffnormal => "TO_OFFNORMAL",
        bacnet_objects::event::EventTransition::ToFault => "TO_FAULT",
        bacnet_objects::event::EventTransition::ToNormal => "TO_NORMAL",
    };
    match fault {
        F::Unreadable { property, error } => {
            format!("required property {property:?} is unreadable: {error}")
        }
        F::NotEnumerated(property) => format!("required property {property:?} is not Enumerated"),
        F::ExceedsUnsigned32(property) => {
            format!("required property {property:?} exceeds Unsigned32")
        }
        F::NotUnsigned(property) => format!("required property {property:?} is not Unsigned"),
        F::NotTransitionBits(property) => {
            format!("required property {property:?} is not a canonical three-bit BitString")
        }
        F::DetectionEnableNotBoolean => "Event_Detection_Enable is not Boolean".to_owned(),
        F::TimestampsNotList => "Event_Time_Stamps is not a three-item List".to_owned(),
        F::TimestampsNotThree => {
            "Event_Time_Stamps does not contain exactly three items".to_owned()
        }
        F::InvalidTimestamp(transition) => {
            format!("invalid {} event timestamp", coordinate(transition))
        }
        F::DuplicateClass(class) => {
            format!("multiple Notification Class objects match {class}")
        }
        F::MissingClass(class) => format!("no Notification Class object matches {class}"),
        F::PriorityNotList => "Notification Class Priority is not a three-item List".to_owned(),
        F::PriorityNotThree => {
            "Notification Class Priority does not contain exactly three items".to_owned()
        }
        F::PriorityOver255(transition) => format!(
            "Notification Class {} Priority exceeds 255",
            coordinate(transition)
        ),
        F::PriorityNotUnsigned(transition) => format!(
            "Notification Class {} Priority is not Unsigned",
            coordinate(transition)
        ),
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[tokio::test]
    async fn get_event_information_default_rejects_4097_objects_to_read() {
        // The limit counts the objects a request reads (#2920): the ones
        // in alarm, here Binary Inputs in OFFNORMAL, and every Notification
        // Class, since the request reads each class's number. 4,095 of
        // either beside class 0 are admitted, with room for the one object
        // last borrowed mutably; 4,096 are one too many. A CreateObject
        // client can't make a request build an unbounded class map.
        for (count, in_alarm) in [(4095, false), (4096, false), (4094, true), (4096, true)] {
            let mut database = ObjectDatabase::new();
            database
                .add(Box::new(
                    bacnet_objects::notification_class::NotificationClass::new(0, "NC-0").unwrap(),
                ))
                .unwrap();
            for instance in 1..=count {
                if !in_alarm {
                    database
                        .add(Box::new(
                            bacnet_objects::notification_class::NotificationClass::new(
                                instance,
                                format!("NC-{instance}"),
                            )
                            .unwrap(),
                        ))
                        .unwrap();
                    continue;
                }
                let mut input = bacnet_objects::binary::BinaryInputObject::new(
                    instance,
                    format!("BI-{instance}"),
                )
                .unwrap();
                bacnet_objects::traits::BACnetObject::write_property(
                    &mut input,
                    PropertyIdentifier::ALARM_VALUE,
                    None,
                    PropertyValue::Enumerated(1),
                    None,
                )
                .unwrap();
                input.set_present_value(1);
                let oid = bacnet_objects::traits::BACnetObject::object_identifier(&input);
                database.add(Box::new(input)).unwrap();
                bacnet_device_core::event::after_write(
                    &mut database,
                    &oid,
                    bacnet_time::Instant::from_secs(1),
                )
                .expect("Time_Delay 0 proposes at once")
                .expect("the commit succeeds");
            }
            let request = ConfirmedRequestPdu {
                segmented: false,
                more_follows: false,
                segmented_response_accepted: true,
                max_segments: None,
                max_apdu_length: 1476,
                invoke_id: 77,
                sequence_number: None,
                proposed_window_size: None,
                service_choice: ConfirmedServiceChoice::GET_EVENT_INFORMATION,
                service_request: Bytes::new(),
            };
            let response = response(
                &RwLock::new(database),
                &request,
                GetEventInformationBudget::default(),
                1476,
                true,
            )
            .await;
            if count < 4096 && !in_alarm {
                assert!(
                    matches!(response, Apdu::ComplexAck(ack) if ack.service_ack.as_ref() == [0x0e, 0x0f, 0x19, 0])
                );
            } else if count < 4096 {
                // Admitted: the first page.
                assert!(
                    matches!(response, Apdu::ComplexAck(ack) if ack.service_ack.last() == Some(&1))
                );
            } else {
                assert!(matches!(response, Apdu::Abort(abort)
            if abort.sent_by_server && abort.abort_reason == AbortReason::OUT_OF_RESOURCES));
            }
        }
    }

    /// A summary that doesn't project answers the request with an Error PDU,
    /// DEVICE / OPERATIONAL_PROBLEM, under the request's invoke ID: here an
    /// Binary Input in OFFNORMAL names Notification Class 0 and the
    /// database has none.
    #[tokio::test]
    async fn get_event_information_projection_failure_answers_operational_problem() {
        let mut database = ObjectDatabase::new();
        let mut input = bacnet_objects::binary::BinaryInputObject::new(1, "BI-1").unwrap();
        bacnet_objects::traits::BACnetObject::write_property(
            &mut input,
            PropertyIdentifier::ALARM_VALUE,
            None,
            PropertyValue::Enumerated(1),
            None,
        )
        .unwrap();
        input.set_present_value(1);
        let oid = bacnet_objects::traits::BACnetObject::object_identifier(&input);
        database.add(Box::new(input)).unwrap();
        bacnet_device_core::event::after_write(
            &mut database,
            &oid,
            bacnet_time::Instant::from_secs(1),
        )
        .expect("Time_Delay 0 proposes at once")
        .expect("the commit succeeds");
        let request = ConfirmedRequestPdu {
            segmented: false,
            more_follows: false,
            segmented_response_accepted: true,
            max_segments: None,
            max_apdu_length: 1476,
            invoke_id: 78,
            sequence_number: None,
            proposed_window_size: None,
            service_choice: ConfirmedServiceChoice::GET_EVENT_INFORMATION,
            service_request: Bytes::new(),
        };
        let response = response(
            &RwLock::new(database),
            &request,
            GetEventInformationBudget::default(),
            1476,
            true,
        )
        .await;
        let Apdu::Error(error) = response else {
            panic!("expected a GetEventInformation Error PDU, got {response:?}");
        };
        assert_eq!(error.invoke_id, 78);
        assert_eq!(
            error.service_choice,
            ConfirmedServiceChoice::GET_EVENT_INFORMATION
        );
        assert_eq!(error.error_class, ErrorClass::DEVICE);
        assert_eq!(error.error_code, ErrorCode::OPERATIONAL_PROBLEM);
    }
}
