//! Which device a start's answers are from (#2603, #2795): what is known of
//! the one at the address before the point is read, and what the read says of
//! it. A start of one point and one of several ([`group`](super::group)) ask
//! and decide alike.

use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;

use super::super::place::Place;
use super::super::support::NameAnswer;
use super::super::{Binding, Point};
use super::{Shared, Skipped};
use crate::client::tries::{Attempts, Tries};
use crate::client::{Client, failed_locally, unreachable};
use crate::device::{DeviceAddress, Settled};
use crate::format::RawRow;

/// The device at an address, as a start finds it.
///
/// Of one whose points name its instance nothing is asked or known here: that
/// it is theirs is proven with each answer (#3234).
pub(super) struct There<'a, T: TransportPort + 'static> {
    pub(super) client: &'a Client<T>,
    pub(super) address: &'a DeviceAddress,
    /// Its answers have to prove that.
    proves: bool,
    pub(super) tries: &'a Tries,
    /// What it last named itself to the client.
    pub(super) said: Option<u32>,
    /// That, or what the discovery table names there.
    pub(super) before: Option<u32>,
    /// It may be asked which instance it is
    /// ([`Asking::name`](super::Asking::name)).
    pub(super) name: bool,
    /// Its last answer to that was no name.
    pub(super) unsaid: bool,
}

/// Which device answered a point's first read, as far as is known.
#[derive(Default)]
pub(super) struct Whose {
    /// [`Started::before`](super::Started::before).
    pub(super) before: Option<u32>,
    /// [`Started::vouched`](super::Started::vouched).
    pub(super) vouched: bool,
    /// Why nothing of the start is taken, if so.
    pub(super) skipped: Option<Skipped>,
    /// What came of the question, if it was asked for this.
    pub(super) asked: Option<NameAnswer>,
}

/// Settle the place of a following `point`, unless it is confirmed already,
/// as a handle's first placement is: one Who-Is for the instance before its
/// claims are asked (#2824). Why nothing is read, if so.
pub(super) async fn settle<T: TransportPort + 'static>(
    client: &Client<T>,
    point: &Point,
    address: &DeviceAddress,
) -> Option<Skipped> {
    let Binding::Follows { instance, network } = point.device else {
        return None;
    };
    let key = client.key(network, instance);
    match client.settle_place(key, address).await {
        Settled::Ambiguous => Some(Skipped::Ambiguous),
        Settled::Unsent => Some(Skipped::Unsent),
        Settled::TableFull => Some(Skipped::TableFull),
        Settled::Here | Settled::Open => None,
    }
}

impl<'a, T: TransportPort + 'static> There<'a, T> {
    /// The device at `place` now. Sends nothing.
    pub(super) async fn now(
        client: &'a Client<T>,
        place: &'a Place,
        tries: &'a Tries,
        (name, unsaid): (bool, bool),
    ) -> Self {
        let address = &place.address;
        let mut there = Self {
            client,
            address,
            proves: place.proof.is_some(),
            tries,
            said: None,
            before: None,
            name,
            unsaid,
        };
        if !there.proves {
            there.said = client.said(address);
            there.before = match there.said {
                Some(said) => Some(said),
                None => there.table().await,
            };
        }
        there
    }

    /// The instance the discovery table, or a read by the wildcard instance,
    /// names there now. Sends nothing.
    pub(super) async fn table(&self) -> Option<u32> {
        match self.proves {
            true => None,
            false => self.client.instance_at(self.address).await,
        }
    }

    /// Which device answered `shared`'s point with `first`, or didn't.
    /// `probed` is what it answered to the question which instance it is
    /// since the start began, if it did.
    pub(super) async fn whose(
        &self,
        shared: &Shared,
        first: Result<&Vec<RawRow>, &Error>,
        probed: Option<NameAnswer>,
    ) -> Whose {
        if self.proves {
            return Whose::default();
        }
        let told = probed.and_then(NameAnswer::instance);
        let said = told.or(self.said);
        let before = said.or(self.before);
        // The point's device, from what answered at its address, unless an
        // answer named it already or the device refused that read before. A
        // following point's device is its own instance (#2795): the table's row
        // names nothing of the device there, so it is asked, once an address,
        // unless it named itself to the client already.
        let marked = self.client.wildcard_refused(self.address);
        let unknown = shared.confirmed().is_none() && !marked;
        let follows = shared.point.device.follows();
        let ask = before.is_none() || (follows.is_some() && said.is_none());
        let unread = first.is_err_and(unreachable);
        // An error is an answer too, and a following point's subscription would
        // go next.
        let unsent = first.is_err_and(failed_locally);
        let answered = first.is_ok() || (follows.is_some() && !unread && !unsent);
        let unsaid = self.unsaid || marked || probed.is_some();
        let mut nameless = follows.is_some() && said.is_none() && unsaid;
        let mut naming = None;
        let (before, vouched) = match before {
            // It didn't name itself, now or before, and is asked again later.
            _ if ask && unknown && answered && (probed.is_some() || !self.name) => (None, true),
            _ if ask && unknown && answered => {
                let question = self.client.ask_instance(self.address);
                let asked = match self.address.is_local() {
                    true => question.await,
                    // The values just read wait for it, and behind a router a
                    // request may take many turns.
                    false => {
                        let once = Attempts::Most(self.tries.needed());
                        self.tries.within(once, question).await
                    }
                };
                let asked = NameAnswer::from(&asked);
                nameless = match asked {
                    NameAnswer::Named(_) => false,
                    NameAnswer::Refused | NameAnswer::Unsaid => true,
                    // No answer: the last one stands.
                    NameAnswer::Silent | NameAnswer::Unasked => nameless,
                };
                naming = Some(asked);
                (asked.instance(), true)
            }
            known => (known, said.is_some()),
        };
        // Nothing of the start is the point's, and nothing more is asked of the
        // device, when the device there named another instance than a following
        // point's, or than an answer named for a pinned one. For that one only
        // what this start was told counts: a name the client remembers may be of
        // a device that was there for a moment, and the point goes on until the
        // hub has asked. Nor, for a following point, when the device's last answer
        // to that was no name ([`naming`](super::super::device::naming)): a read of
        // the instance's own Device object names nothing, and no address the device
        // left was asked. The first read's values are dropped.
        let confirmed = || shared.confirmed().filter(|_| told.is_some());
        let skipped = match follows.or_else(confirmed) {
            Some(own) if vouched && before.is_some_and(|found| found != own) => {
                Some(Skipped::Elsewhere)
            }
            Some(_) if nameless && !unread => Some(Skipped::Unconfirmed),
            _ => None,
        };
        Whose {
            before,
            vouched,
            skipped,
            asked: naming,
        }
    }
}
