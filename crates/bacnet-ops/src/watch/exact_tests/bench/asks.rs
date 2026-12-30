//! What the requests of a hub ask for, for the [`bench`](super).

use bacnet_services::cov::SubscribeCOVRequest;
use bacnet_services::read_property::ReadPropertyRequest;
use bacnet_services::rpm::ReadPropertyMultipleRequest;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;

use crate::watch::test_lab::{RP, RPM, SUBSCRIBE_COV};

/// What a request asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::watch::exact_tests) enum Asks {
    /// The Object_Identifier of this instance's Device object, by
    /// ReadProperty.
    Proof(u32),
    /// The same of the wildcard instance.
    Wildcard,
    /// A property, by ReadProperty.
    Value(ObjectIdentifier, PropertyIdentifier),
    /// By ReadPropertyMultiple: the instance of the proof in front, and the
    /// objects after it, with how many properties of each.
    Batch(Option<u32>, Vec<(ObjectIdentifier, usize)>),
    /// A subscription, or its renewal, of this process.
    Subscribe(u32),
    Cancel(u32),
}

impl Asks {
    /// Whether it asks for any value of a point.
    pub(in crate::watch::exact_tests) fn reads(&self) -> bool {
        match self {
            Self::Value(..) => true,
            Self::Batch(_, objects) => !objects.is_empty(),
            _ => false,
        }
    }

    /// The Analog Inputs it asks for a value of.
    pub(super) fn inputs(&self) -> Vec<u32> {
        let objects = match self {
            Self::Value(object, _) => vec![*object],
            Self::Batch(_, objects) => objects.iter().map(|(object, _)| *object).collect(),
            _ => Vec::new(),
        };
        let inputs = objects.iter();
        let inputs = inputs.filter(|object| object.object_type() == ObjectType::ANALOG_INPUT);
        inputs.map(ObjectIdentifier::instance_number).collect()
    }

    /// Whether it asks for the proof and nothing else.
    pub(in crate::watch::exact_tests) fn proves(&self) -> bool {
        match self {
            Self::Proof(_) => true,
            Self::Batch(Some(_), objects) => objects.is_empty(),
            _ => false,
        }
    }
}

/// What a request of `service` with `data` asks for.
pub(super) fn asks(service: u8, data: &[u8]) -> Asks {
    match service {
        RP => {
            let asked = ReadPropertyRequest::decode(data).unwrap();
            let (object, property) = (asked.object_identifier, asked.property_identifier);
            match instance_of(object).filter(|_| property == PropertyIdentifier::OBJECT_IDENTIFIER)
            {
                Some(ObjectIdentifier::WILDCARD_INSTANCE) => Asks::Wildcard,
                Some(instance) => Asks::Proof(instance),
                None => Asks::Value(object, property),
            }
        }
        RPM => {
            let asked = ReadPropertyMultipleRequest::decode(data).unwrap();
            let mut specs = asked.list_of_read_access_specs.iter().peekable();
            let proof = specs.next_if(|spec| {
                let references = &spec.list_of_property_references;
                let own =
                    references[0].property_identifier == PropertyIdentifier::OBJECT_IDENTIFIER;
                instance_of(spec.object_identifier).is_some() && own && references.len() == 1
            });
            let properties = specs.map(|spec| {
                let properties = spec.list_of_property_references.len();
                (spec.object_identifier, properties)
            });
            let proof = proof.and_then(|spec| instance_of(spec.object_identifier));
            Asks::Batch(proof, properties.collect())
        }
        SUBSCRIBE_COV => {
            let asked = SubscribeCOVRequest::decode(data).unwrap();
            let process = asked.subscriber_process_identifier;
            match asked.is_cancellation() {
                true => Asks::Cancel(process),
                false => Asks::Subscribe(process),
            }
        }
        _ => panic!("no hub sends service {service}"),
    }
}

/// The instance of `object`, if that is a Device object.
fn instance_of(object: ObjectIdentifier) -> Option<u32> {
    let is_device = object.object_type() == ObjectType::DEVICE;
    is_device.then(|| object.instance_number())
}
