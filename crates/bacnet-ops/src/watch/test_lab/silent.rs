//! What the lab device leaves unanswered while it answers the rest (#3188):
//! requests that name an object, reads of a property, requests above a
//! size, those for some objects together, or the next few. Those requests
//! are noted, and never arrive. And how late it answers the others
//! ([`Late`]).

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use bacnet_services::cov::{SubscribeCOVPropertyRequest, SubscribeCOVRequest};
use bacnet_services::read_property::ReadPropertyRequest;
use bacnet_services::rpm::ReadPropertyMultipleRequest;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::ObjectIdentifier;
use tokio::time::Instant;

use super::{RP, RPM, SUBSCRIBE_COV, SUBSCRIBE_COV_PROPERTY};

/// Says of a read whether it goes unanswered: [`Noted::lost`] is that for all
/// other reasons.
pub(in crate::watch) type Loses = Box<dyn FnMut(&Noted) -> bool + Send>;

/// What the device leaves unanswered: nothing, by default.
#[derive(Default)]
pub(in crate::watch) struct Silent {
    /// Every request that names one of these objects.
    pub(in crate::watch) objects: Vec<ObjectIdentifier>,
    /// Every read that names this property of this object.
    pub(in crate::watch) property: Option<(ObjectIdentifier, PropertyIdentifier)>,
    /// Every read that names this property, of whichever object.
    pub(in crate::watch) every: Option<PropertyIdentifier>,
    /// Every read of its Device object by the wildcard instance.
    pub(in crate::watch) wildcard: bool,
    /// Every ReadProperty of it so, though not a ReadPropertyMultiple.
    pub(in crate::watch) wildcard_alone: bool,
    /// Every read.
    pub(in crate::watch) reads: bool,
    /// Every ReadPropertyMultiple with more than this many octets of
    /// service data.
    pub(in crate::watch) above: Option<usize>,
    /// Every ReadPropertyMultiple that names more than so many of the
    /// objects of any of these, as if its answer to them were too large to
    /// send.
    pub(in crate::watch) together: Vec<(Vec<ObjectIdentifier>, usize)>,
    /// The next confirmed requests, that many.
    pub(in crate::watch) next: usize,
    /// Those after them, one by one: whether each is.
    pub(in crate::watch) then: VecDeque<bool>,
    /// Every read this says so of, besides the rest.
    pub(in crate::watch) by: Option<Loses>,
    /// What went unanswered so far.
    pub(in crate::watch) lost: Vec<Lost>,
    /// Once `Some`, every read since, answered or not.
    pub(in crate::watch) reads_noted: Option<Vec<Noted>>,
}

/// A request the device left unanswered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::watch) struct Lost {
    pub(in crate::watch) at: Instant,
    pub(in crate::watch) service: u8,
    /// The objects it named, in order.
    pub(in crate::watch) objects: Vec<ObjectIdentifier>,
}

/// A read sent to the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::watch) struct Noted {
    pub(in crate::watch) at: Instant,
    pub(in crate::watch) service: u8,
    /// The octets of its service data.
    pub(in crate::watch) octets: usize,
    /// Each object it named, in order, and how many properties of it.
    pub(in crate::watch) objects: Vec<(ObjectIdentifier, usize)>,
    /// It was left unanswered.
    pub(in crate::watch) lost: bool,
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
    pub(in crate::watch) fn takes(&mut self, service: u8, data: &[u8]) -> bool {
        let named = named(service, data);
        let read = [RP, RPM].contains(&service);
        let objects = named.iter().any(|(object, asked)| {
            let property = self
                .property
                .is_some_and(|(of, property)| read && of == *object && asked.contains(&property));
            let every = self
                .every
                .is_some_and(|every| read && asked.contains(&every));
            let wildcard = object.instance_number() == ObjectIdentifier::WILDCARD_INSTANCE;
            let ignored = (read && self.wildcard) || (service == RP && self.wildcard_alone);
            property || every || self.objects.contains(object) || (ignored && wildcard)
        });
        let above = service == RPM && self.above.is_some_and(|most| data.len() > most);
        let together = self.together.iter().any(|(objects, most)| {
            let of = named.iter().filter(|(object, _)| objects.contains(object));
            service == RPM && of.count() > *most
        });
        let next = match self.next.checked_sub(1) {
            Some(left) => {
                self.next = left;
                true
            }
            None => self.then.pop_front().unwrap_or(false),
        };
        let mut lost = objects || above || together || next || (read && self.reads);
        if read && (self.by.is_some() || self.reads_noted.is_some()) {
            let objects = named.iter().map(|(object, asked)| (*object, asked.len()));
            let mut noted = Noted {
                at: Instant::now(),
                service,
                octets: data.len(),
                objects: objects.collect(),
                lost,
            };
            lost |= self.by.as_mut().is_some_and(|by| by(&noted));
            noted.lost = lost;
            self.reads_noted
                .iter_mut()
                .for_each(|all| all.push(noted.clone()));
        }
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

/// How late the device answers, each request by itself: none, by default.
#[derive(Debug, Default)]
pub(in crate::watch) struct Late {
    /// Every confirmed request.
    pub(in crate::watch) all: Duration,
    /// In place of that, a ReadProperty of its Device object by the
    /// wildcard instance, as from a gateway that answers for itself at once.
    pub(in crate::watch) question: Option<Duration>,
    /// At least this for each ReadPropertyMultiple with more than so many
    /// octets of service data.
    pub(in crate::watch) above: Option<(usize, Duration)>,
    /// Those that name this object.
    pub(in crate::watch) object: Option<(ObjectIdentifier, Duration)>,
    /// How late the requests out are answered, by invoke ID.
    out: HashMap<u8, Duration>,
}

impl Late {
    /// Request `invoke` of `service`, with service data `data`, goes to the
    /// device.
    pub(super) fn asked(&mut self, invoke: u8, service: u8, data: &[u8]) {
        let named = named(service, data);
        let names = |object: &ObjectIdentifier| named.iter().any(|(asked, _)| asked == object);
        let wildcard = |(object, _): &(ObjectIdentifier, _)| {
            object.instance_number() == ObjectIdentifier::WILDCARD_INSTANCE
        };
        let question = self
            .question
            .filter(|_| service == RP && named.iter().any(wildcard));
        let large = self
            .above
            .filter(|(most, _)| service == RPM && data.len() > *most);
        let slow = self.object.filter(|(object, _)| names(object));
        let late = [large.map(|(_, late)| late), slow.map(|(_, late)| late)];
        let late = late.into_iter().flatten().max().unwrap_or_default();
        let late = late.max(question.unwrap_or(self.all));
        self.out.insert(invoke, late);
    }

    /// How late the device answers request `invoke`.
    pub(super) fn answers(&self, invoke: u8) -> Duration {
        self.out.get(&invoke).copied().unwrap_or_default()
    }
}
