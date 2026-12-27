//! What the lab device leaves unanswered while it answers the rest (#3188):
//! requests that name an object, reads of a property, requests above a
//! size, or the next few. Those requests are noted, and never arrive.

use bacnet_services::cov::{SubscribeCOVPropertyRequest, SubscribeCOVRequest};
use bacnet_services::read_property::ReadPropertyRequest;
use bacnet_services::rpm::ReadPropertyMultipleRequest;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::ObjectIdentifier;
use tokio::time::Instant;

use super::{RP, RPM, SUBSCRIBE_COV, SUBSCRIBE_COV_PROPERTY};

/// What the device leaves unanswered: nothing, by default.
#[derive(Debug, Default)]
pub(in crate::watch) struct Silent {
    /// Every request that names one of these objects.
    pub(in crate::watch) objects: Vec<ObjectIdentifier>,
    /// Every read that names this property of this object.
    pub(in crate::watch) property: Option<(ObjectIdentifier, PropertyIdentifier)>,
    /// Every read of its Device object by the wildcard instance.
    pub(in crate::watch) wildcard: bool,
    /// Every read.
    pub(in crate::watch) reads: bool,
    /// Every ReadPropertyMultiple with more than this many octets of
    /// service data.
    pub(in crate::watch) above: Option<usize>,
    /// The next confirmed requests, that many.
    pub(in crate::watch) next: usize,
    /// What went unanswered so far.
    pub(in crate::watch) lost: Vec<Lost>,
}

/// A request the device left unanswered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::watch) struct Lost {
    pub(in crate::watch) at: Instant,
    pub(in crate::watch) service: u8,
    /// The objects it named, in order.
    pub(in crate::watch) objects: Vec<ObjectIdentifier>,
}

/// What a request names: each object, and the properties read of it.
type Named = Vec<(ObjectIdentifier, Vec<PropertyIdentifier>)>;

fn named(service: u8, data: &[u8]) -> Named {
    match service {
        RP => ReadPropertyRequest::decode(data)
            .map(|r| vec![(r.object_identifier, vec![r.property_identifier])])
            .unwrap_or_default(),
        RPM => ReadPropertyMultipleRequest::decode(data)
            .map(|request| {
                let specs = request.list_of_read_access_specs.into_iter();
                specs
                    .map(|spec| {
                        let asked = spec.list_of_property_references.iter();
                        let asked = asked.map(|asked| asked.property_identifier).collect();
                        (spec.object_identifier, asked)
                    })
                    .collect()
            })
            .unwrap_or_default(),
        SUBSCRIBE_COV => SubscribeCOVRequest::decode(data)
            .map(|r| vec![(r.monitored_object_identifier, Vec::new())])
            .unwrap_or_default(),
        SUBSCRIBE_COV_PROPERTY => SubscribeCOVPropertyRequest::decode(data)
            .map(|r| vec![(r.monitored_object_identifier, Vec::new())])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

impl Silent {
    /// Whether the device leaves a confirmed request of `service`, with
    /// service data `data`, unanswered. Noted if so.
    pub(super) fn takes(&mut self, service: u8, data: &[u8]) -> bool {
        let named = named(service, data);
        let read = [RP, RPM].contains(&service);
        let objects = named.iter().any(|(object, asked)| {
            let property = self
                .property
                .is_some_and(|(of, property)| read && of == *object && asked.contains(&property));
            let wildcard = object.instance_number() == ObjectIdentifier::WILDCARD_INSTANCE;
            property || self.objects.contains(object) || (read && self.wildcard && wildcard)
        });
        let above = service == RPM && self.above.is_some_and(|most| data.len() > most);
        let next = self.next > 0;
        self.next -= usize::from(next);
        let lost = objects || above || next || (read && self.reads);
        if lost {
            self.lost.push(Lost {
                at: Instant::now(),
                service,
                objects: named.into_iter().map(|(object, _)| object).collect(),
            });
        }
        lost
    }
}
