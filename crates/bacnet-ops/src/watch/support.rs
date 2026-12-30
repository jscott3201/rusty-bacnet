//! [`CovSupport`]: what is known of a device's COV subscriptions, learned
//! from its Protocol_Services_Supported and from the hub's own requests,
//! and remembered by the [`Client`] per address, as its RPM refusals are.

use std::collections::VecDeque;

use bacnet_transport::port::TransportPort;
use bacnet_types::bitstring::ServicesSupported;
use bacnet_types::enums::{ErrorClass, ErrorCode, RejectReason, ServiceSupported};
use bacnet_types::error::{Error, RemoteError};
use tokio::time::Instant;

use super::Watched;
use crate::client::{Client, REMEMBERED_FOR, failed_locally, lock, unreachable};
use crate::device::DeviceAddress;

/// What is known of COV for a device or one of its points.
///
/// For a device ([`Device::cov_support`](crate::Device::cov_support)) it
/// is about SubscribeCOV, which an object watch sends; for a watched point
/// ([`Update::cov`](super::Update::cov)), about the subscription that
/// point's watch sends. What the device did outranks what it declared:
/// its Protocol_Services_Supported is noted when
/// [`Device::describe_device`](crate::Device::describe_device) reads it.
///
/// Serialized as its name in kebab case: `"unknown"`, `"not-offered"`,
/// `"offered"`, `"accepted"`, `"refused"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum CovSupport {
    /// Nothing yet: the device's Protocol_Services_Supported wasn't read
    /// and no subscription was asked for.
    #[default]
    Unknown,
    /// Its Protocol_Services_Supported leaves the service out. The hub
    /// still asks once: a device's list can be wrong.
    NotOffered,
    /// Its Protocol_Services_Supported lists the service.
    Offered,
    /// It took a subscription.
    Accepted,
    /// It refused one. For a device: it refused the service itself (an
    /// unknown service, or a services-class denial), so the hub polls its
    /// later points without asking. For a point: it refused that point's
    /// subscription, for any reason.
    Refused,
}

/// The most addresses whose COV support a client remembers; past it, one
/// goes to make room, and is learned again.
const REMEMBERED: usize = 4096;

/// The most instances at one address whose support it remembers apart; past
/// it, the one that taught nothing for longest goes.
const EXACT: usize = 64;

/// What a client knows of one address's two COV services and whether its
/// device refused the wildcard instance, and of which device: it goes when
/// the discovery table loses its row at the address or a device there
/// announces another instance (#2603), as the instance read for the address
/// does, and all of it when the client missed a burst of the table's changes
/// ([`Client::forget_cov`]).
///
/// A device that proved to be one of a given instance (#3234) has a memory of
/// its own beside that: what another device at the address refused says
/// nothing of it.
#[derive(Debug, Clone, Default)]
pub(crate) struct CovMemory {
    /// The instance of the device it was learned from, when known; else
    /// the first one announced at the address after.
    instance: Option<u32>,
    services: Services,
    /// The services of the devices that proved to be these instances, the one
    /// that taught something last at the end.
    exact: VecDeque<(u32, Services)>,
    /// The device refused a read by the wildcard instance
    /// ([`refuses_wildcard`]): it isn't asked so again until then.
    no_wildcard: Option<Instant>,
}

/// What is known of a device's two COV services.
#[derive(Debug, Clone, Copy, Default)]
struct Services {
    /// SubscribeCOV, an object watch's.
    object: Known,
    /// SubscribeCOVProperty, a property watch's.
    property: Known,
}

#[derive(Debug, Clone, Copy, Default)]
struct Known {
    /// Whether Protocol_Services_Supported lists the service.
    declared: Option<bool>,
    /// Whether the device took a subscription (true) or refused the
    /// service itself (false), whichever came last.
    observed: Option<bool>,
}

impl Known {
    fn support(self) -> CovSupport {
        match (self.observed, self.declared) {
            (Some(true), _) => CovSupport::Accepted,
            (Some(false), _) => CovSupport::Refused,
            (None, Some(true)) => CovSupport::Offered,
            (None, Some(false)) => CovSupport::NotOffered,
            (None, None) => CovSupport::Unknown,
        }
    }
}

impl CovMemory {
    /// What is known of the services of the device that proved to be
    /// `instance`.
    fn known_of(&mut self, instance: u32) -> Option<&mut Services> {
        let mut exact = self.exact.iter_mut();
        exact.find_map(|(of, services)| (*of == instance).then_some(services))
    }

    /// The same, for it to be taught something.
    fn services_of(&mut self, instance: u32) -> &mut Services {
        let services = self.known_of(instance).copied().unwrap_or_default();
        self.exact.retain(|(of, _)| *of != instance);
        if self.exact.len() >= EXACT {
            self.exact.pop_front();
        }
        &mut self.exact.push_back_mut((instance, services)).1
    }
}

impl Services {
    fn of(&mut self, watched: &Watched) -> &mut Known {
        match watched {
            Watched::Object => &mut self.object,
            Watched::Property { .. } => &mut self.property,
        }
    }
}

/// Whether `error`, a device's answer to a subscription, refuses the
/// service itself rather than this object or property: a reject for an
/// unknown service, or a services-class Error PDU denying the request.
/// Anything else (an unknown object, a property without COV, a full
/// subscription table) is about the one point.
pub(super) fn refuses_service(error: &Error) -> bool {
    match error.remote() {
        Some(RemoteError::Reject { reason }) => reason == RejectReason::UNRECOGNIZED_SERVICE,
        Some(RemoteError::Error { class, code }) => {
            class == ErrorClass::SERVICES && code == ErrorCode::SERVICE_REQUEST_DENIED
        }
        _ => false,
    }
}

/// Whether `error`, a device's answer to a subscription, says its
/// subscription table is full (a resources-class Error PDU): not a
/// refusal, since a full table frees up; the point is polled meanwhile and
/// subscribed again after a backoff.
pub(super) fn fills_table(error: &Error) -> bool {
    matches!(
        error.remote(),
        Some(RemoteError::Error { class, .. }) if class == ErrorClass::RESOURCES
    )
}

/// Whether `error`, what came of a read by the wildcard instance alone or in
/// a ReadPropertyMultiple, says that the device doesn't take that read, so it
/// isn't asked so again for [`REMEMBERED_FOR`] (#2833): an Error of class
/// `object` or `property`, a Reject for anything but a full buffer, or an
/// answer that names no device or can't be read. An Abort, a full buffer or
/// an Error of another class may be over by the next time: the device was
/// short of resources, say. Every other error is no answer to the question:
/// the client's own, the link's or a router's.
pub(crate) fn refuses_wildcard(error: &Error) -> bool {
    match error.remote() {
        Some(RemoteError::Error { class, .. }) => {
            class == ErrorClass::OBJECT || class == ErrorClass::PROPERTY
        }
        Some(RemoteError::Reject { reason }) => reason != RejectReason::BUFFER_OVERFLOW,
        Some(RemoteError::Abort { .. }) => false,
        None => matches!(
            error,
            Error::Decoding(_) | Error::BufferTooShort { .. } | Error::UnexpectedAck { .. }
        ),
    }
}

/// What came of asking a device which instance it is, by one read of its
/// Device object by the wildcard instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameAnswer {
    /// It named itself this instance.
    Named(u32),
    /// It refused the read ([`refuses_wildcard`]), and its address is marked
    /// for that.
    Refused,
    /// It answered with an error that may pass, or the request failed in a
    /// way that says nothing of it.
    Unsaid,
    /// It didn't answer.
    Silent,
    /// It didn't have the question: its address was marked, or the client
    /// failed the read itself.
    Unasked,
}

impl NameAnswer {
    /// The instance it named itself, if it did.
    pub(crate) fn instance(self) -> Option<u32> {
        match self {
            Self::Named(found) => Some(found),
            _ => None,
        }
    }
}

impl From<&Result<u32, Error>> for NameAnswer {
    fn from(asked: &Result<u32, Error>) -> Self {
        match asked {
            Ok(found) => Self::Named(*found),
            Err(error) if unreachable(error) => Self::Silent,
            Err(error) if failed_locally(error) => Self::Unasked,
            Err(error) if refuses_wildcard(error) => Self::Refused,
            Err(_) => Self::Unsaid,
        }
    }
}

impl<T: TransportPort + 'static> Client<T> {
    /// What this client knows of the COV service `watched` sends at
    /// `device`. Sends nothing.
    pub(crate) fn cov_known(&self, device: &DeviceAddress, watched: &Watched) -> CovSupport {
        self.cov_known_of(device, None, watched)
    }

    /// The same of the device there that proved to be `exact`, if one is
    /// named.
    pub(super) fn cov_known_of(
        &self,
        device: &DeviceAddress,
        exact: Option<u32>,
        watched: &Watched,
    ) -> CovSupport {
        self.sweep();
        let mut known = lock(&self.shared.cov);
        let services = known.get_mut(device).and_then(|memory| match exact {
            Some(instance) => memory.known_of(instance),
            None => Some(&mut memory.services),
        });
        services.map_or(CovSupport::Unknown, |services| {
            services.of(watched).support()
        })
    }

    /// Note what `device`'s Protocol_Services_Supported lists of the two
    /// COV services.
    pub(crate) fn cov_declared(&self, device: &DeviceAddress, services: ServicesSupported) {
        self.cov_remember(device, |memory| {
            let known = &mut memory.services;
            known.object.declared = Some(services.contains(ServiceSupported::SUBSCRIBE_COV));
            known.property.declared =
                Some(services.contains(ServiceSupported::SUBSCRIBE_COV_PROPERTY));
        });
    }

    /// Note that `device`, instance `instance` when known, took the
    /// subscription `watched` sends (`accepted`), or refused that service
    /// itself. What another instance there left is forgotten first.
    pub(super) fn cov_observed(
        &self,
        device: &DeviceAddress,
        watched: &Watched,
        accepted: bool,
        instance: Option<u32>,
    ) {
        self.cov_remember(device, |memory| {
            if let Some(instance) = instance {
                if memory.instance.is_some_and(|known| known != instance) {
                    *memory = CovMemory::default();
                }
                memory.instance = Some(instance);
            }
            memory.services.of(watched).observed = Some(accepted);
        });
    }

    /// The same of the device there that proved to be `exact`: that leaves
    /// what is known of whichever is there as it was.
    pub(super) fn cov_observed_of(
        &self,
        device: &DeviceAddress,
        exact: u32,
        watched: &Watched,
        accepted: bool,
    ) {
        self.cov_remember(device, |memory| {
            let services = memory.services_of(exact);
            services.of(watched).observed = Some(accepted);
        });
    }

    /// Whether the device at `device` refused a read by the wildcard
    /// instance in the last [`REMEMBERED_FOR`]: it isn't asked so again
    /// until that is over. Sends nothing.
    pub(crate) fn wildcard_refused(&self, device: &DeviceAddress) -> bool {
        self.wildcard_refused_until(device).is_some()
    }

    /// Until when it isn't, if so ([`wildcard_refused`](Self::wildcard_refused)).
    pub(crate) fn wildcard_refused_until(&self, device: &DeviceAddress) -> Option<Instant> {
        self.sweep();
        lock(&self.shared.cov)
            .get(device)
            .and_then(|memory| memory.no_wildcard)
            .filter(|until| *until > Instant::now())
    }

    /// Note that the device at `device` refused a read by the wildcard
    /// instance.
    pub(crate) fn refuse_wildcard(&self, device: &DeviceAddress) {
        let until = Instant::now() + REMEMBERED_FOR;
        self.cov_remember(device, |memory| memory.no_wildcard = Some(until));
    }

    /// A read of the device at `device` by the wildcard instance ended with
    /// `error`, which names no device: its address is marked if that refuses
    /// the read ([`refuses_wildcard`]). Whether it does.
    pub(crate) fn unnamed(&self, device: &DeviceAddress, error: &Error) -> bool {
        let refused = refuses_wildcard(error);
        if refused {
            self.refuse_wildcard(device);
        }
        refused
    }

    /// Forget what the discovery table's `changed` addresses (each with
    /// the instance announced there, `None` for a row lost) may have made
    /// stale: an address's memory goes when its row was lost (aged out, or
    /// replaced by another device's announcement) or another instance than
    /// the one it was learned from announced itself there; an address
    /// whose instance wasn't known takes the one announced, but not a refused
    /// wildcard read, which may be another device's. All of it goes
    /// after a burst of changes the client `missed`. As for the no-RPM
    /// memory, nothing but a refused wildcard read goes by time alone: a
    /// device that keeps announcing itself keeps the rest for the client's
    /// life.
    pub(crate) fn forget_cov(&self, changed: &[(DeviceAddress, Option<u32>)], missed: bool) {
        let mut known = lock(&self.shared.cov);
        if missed {
            known.clear();
        }
        for (address, named) in changed {
            let Some(memory) = known.get_mut(address) else {
                continue;
            };
            match (memory.instance, *named) {
                (None, Some(named)) => {
                    memory.instance = Some(named);
                    memory.no_wildcard = None;
                }
                (Some(learned), Some(named)) if learned == named => {}
                _ => {
                    known.remove(address);
                }
            }
        }
    }

    fn cov_remember(&self, device: &DeviceAddress, note: impl FnOnce(&mut CovMemory)) {
        self.sweep();
        let mut known = lock(&self.shared.cov);
        if known.len() >= REMEMBERED
            && !known.contains_key(device)
            && let Some(any) = known.keys().next().cloned()
        {
            known.remove(&any);
        }
        note(known.entry(device.clone()).or_default());
    }
}

/// The services a Protocol_Services_Supported value's octets list; `None`
/// for a value that isn't a bit string.
pub(crate) fn services(raw: &[u8]) -> Option<ServicesSupported> {
    use bacnet_types::primitives::PropertyValue;
    match bacnet_encoding::primitives::decode_application_value(raw, 0) {
        Ok((PropertyValue::BitString { data, .. }, _)) => {
            Some(ServicesSupported::from_bacnet(&data))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the device did outranks what it declared, the last thing it
    /// did wins, and the two services are kept apart.
    #[test]
    fn an_observation_outranks_a_declaration() {
        let mut memory = Services::default();
        let object = Watched::Object;
        let property = Watched::Property {
            property: bacnet_types::enums::PropertyIdentifier::PRESENT_VALUE,
            index: None,
        };
        assert_eq!(memory.of(&object).support(), CovSupport::Unknown);
        memory.of(&object).declared = Some(false);
        assert_eq!(memory.of(&object).support(), CovSupport::NotOffered);
        memory.of(&object).observed = Some(true);
        assert_eq!(memory.of(&object).support(), CovSupport::Accepted);
        memory.of(&object).declared = Some(true);
        assert_eq!(memory.of(&object).support(), CovSupport::Accepted);
        memory.of(&object).observed = Some(false);
        assert_eq!(memory.of(&object).support(), CovSupport::Refused);
        assert_eq!(memory.of(&property).support(), CovSupport::Unknown);
    }

    /// With no room for another instance the one that taught nothing for
    /// longest goes, whatever their numbers.
    #[test]
    fn the_instance_learnt_longest_ago_makes_room() {
        let mut memory = CovMemory::default();
        let most = u32::try_from(EXACT).unwrap();
        for instance in (1..=most).rev() {
            memory.services_of(instance).object.observed = Some(true);
        }
        memory.services_of(most).property.observed = Some(false);
        memory.services_of(most + 1).object.observed = Some(true);
        assert!(memory.known_of(most - 1).is_none());
        assert_eq!(memory.exact.len(), EXACT);
        let first = *memory.known_of(most).expect("taught since");
        assert_eq!(
            (first.object.observed, first.property.observed),
            (Some(true), Some(false))
        );
        assert!(memory.known_of(1).is_some() && memory.known_of(most + 1).is_some());
    }

    /// Only an unknown service or a services-class denial refuses the
    /// service; an unknown object or a full table is the point's own.
    #[test]
    fn only_the_service_itself_is_remembered_as_refused() {
        let error = |class, code| Error::Remote(RemoteError::Error { class, code });
        assert!(refuses_service(&Error::reject(
            RejectReason::UNRECOGNIZED_SERVICE
        )));
        assert!(refuses_service(&error(
            ErrorClass::SERVICES,
            ErrorCode::SERVICE_REQUEST_DENIED
        )));
        assert!(!refuses_service(&error(
            ErrorClass::OBJECT,
            ErrorCode::UNKNOWN_OBJECT
        )));
        assert!(!refuses_service(&error(
            ErrorClass::RESOURCES,
            ErrorCode::NO_SPACE_TO_ADD_LIST_ELEMENT
        )));
        assert!(!refuses_service(&Error::reject(
            RejectReason::PARAMETER_OUT_OF_RANGE
        )));
        assert!(!refuses_service(&Error::Timeout(
            std::time::Duration::from_secs(1)
        )));
        // A lifetime out of the device's range is the point's own refusal.
        assert!(!refuses_service(&error(
            ErrorClass::SERVICES,
            ErrorCode::VALUE_OUT_OF_RANGE
        )));
    }

    /// Protocol_Services_Supported's bits name the two COV services.
    #[test]
    fn the_services_bit_string_names_both_cov_services() {
        // Bits 5 (SubscribeCOV) and 38 (SubscribeCOVProperty) of 40.
        let mut data = [0u8; 5];
        data[0] = 0x80 >> 5;
        data[4] = 0x80 >> 6;
        let mut raw = vec![0x85, 6, 0];
        raw.extend(data);
        let services = services(&raw).expect("a bit string");
        assert!(services.contains(ServiceSupported::SUBSCRIBE_COV));
        assert!(services.contains(ServiceSupported::SUBSCRIBE_COV_PROPERTY));
        assert!(!services.contains(ServiceSupported::READ_PROPERTY_MULTIPLE));
        assert!(super::services(&[0x21, 1]).is_none(), "an unsigned");
    }
}
