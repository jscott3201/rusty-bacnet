//! What a watch names and reports: a [`Point`] by what its device is
//! bound to ([`Binding`]), [`Why`] a point is polled, unreachable or given
//! up, where a followed device [`Moved`], and that a device [`Restarted`].

use std::fmt;
use std::time::SystemTime;

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Refusal;
use bacnet_types::primitives::{BACnetTimeStamp, ObjectIdentifier};

use super::WatchError;
use crate::client::batch::proof::Proof;
use crate::device::DeviceAddress;
use crate::label::kebab;

/// What a watched point's device is bound to (#2795): an address, a device
/// instance the hub follows from address to address, or an instance at an
/// address.
///
/// [`Device::point`](crate::Device::point) picks by the handle: a pinned
/// handle's points are [`At`](Self::At) its address, a following handle's
/// [`Follows`](Self::Follows) its instance. [`Point::exactly`] makes a pinned
/// point one of an instance at its address. Either way the point is its own
/// identity: an [`Update`](super::Update) carries the point as watched, and
/// says where its device answers now ([`Update::at`](super::Update::at)).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Binding {
    /// The device at this address, whichever it is: given up as
    /// [`Why::Moved`] when its device answers elsewhere, or
    /// [`Why::Replaced`] when another answers here.
    At(DeviceAddress),
    /// The device of this instance, wherever it answers: on `network` when
    /// named with one (0, or the client's own network's number, is the
    /// local network), on any otherwise. The hub watches it at the one
    /// address claiming it when the watch starts, and moves its watch to
    /// another address once its own reads there and here say the device
    /// went there ([`Update::moved`](super::Update::moved)).
    Follows {
        /// The device instance.
        instance: u32,
        /// The network it is looked for on; any for `None`.
        network: Option<u16>,
    },
    /// The device of this instance at this address, and no other (#3234):
    /// no value, name or state of another device that answers there is ever
    /// taken for its. Each read carries a proof, the Object_Identifier of
    /// that instance's own Device object, and gives nothing without it; a
    /// notification counts only if it names the instance as its sender. So
    /// it also holds for a device that refuses to be asked which instance it
    /// is, and a gateway that answers for the instance is taken for it.
    ///
    /// While another device answers there the point is
    /// [`State::Unreachable`](super::State::Unreachable) as
    /// [`Why::Replaced`], and it goes on by itself once the proof holds
    /// again. The hub looks for the device nowhere else. Instance 4194303 is
    /// refused, as every device answers for it. [`Point::exactly`] makes such
    /// a point.
    ///
    /// [`max_subscriptions`](super::WatchSettings::max_subscriptions) counts
    /// for each instance named at an address. The address may hold more: with
    /// points that name it alone, with several instances named there, and for
    /// one lifetime after an exchange. A host that names several there divides
    /// the number itself.
    Exactly {
        /// Where the device is.
        address: DeviceAddress,
        /// The instance that has to answer there.
        instance: u32,
    },
}

impl Binding {
    /// The address the point is at; `None` for a following one, whose
    /// address is state ([`Update::at`](super::Update::at)).
    pub fn address(&self) -> Option<&DeviceAddress> {
        match self {
            Self::At(address) | Self::Exactly { address, .. } => Some(address),
            Self::Follows { .. } => None,
        }
    }

    /// The instance the point names; `None` for one that names an address
    /// alone.
    pub fn instance(&self) -> Option<u32> {
        match self {
            Self::At(_) => None,
            Self::Follows { instance, .. } | Self::Exactly { instance, .. } => Some(*instance),
        }
    }

    /// The instance that has to prove itself at the point's address.
    pub(crate) fn exact(&self) -> Option<u32> {
        match self {
            Self::At(_) | Self::Follows { .. } => None,
            Self::Exactly { instance, .. } => Some(*instance),
        }
    }

    /// Refused for an instance no device can prove to be: 4194303, for which
    /// every device answers, and anything past it.
    pub(super) fn validate(&self) -> Result<(), WatchError> {
        match self.exact() {
            Some(named) if Proof::of(named).is_none() => Err(WatchError::Settings(Refusal::new(
                "a point that names its device's instance needs one from 0 to 4194302: every \
                     device answers for 4194303",
            ))),
            _ => Ok(()),
        }
    }

    /// The instance the hub follows from address to address: a point's of
    /// any other binding stays at the address it is watched at.
    pub(crate) fn follows(&self) -> Option<u32> {
        match self {
            Self::At(_) | Self::Exactly { .. } => None,
            Self::Follows { instance, .. } => Some(*instance),
        }
    }
}

impl From<DeviceAddress> for Binding {
    fn from(address: DeviceAddress) -> Self {
        Self::At(address)
    }
}

impl fmt::Display for Binding {
    /// In the target grammar: the address, or the instance (`1234`, or
    /// `2:1234` on network 2). One with both has the instance before the
    /// address (`1234@192.168.1.10:47808`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::At(address) => write!(f, "{address}"),
            Self::Follows {
                instance,
                network: Some(network),
            } => write!(f, "{network}:{instance}"),
            Self::Follows { instance, .. } => write!(f, "{instance}"),
            Self::Exactly { address, instance } => write!(f, "{instance}@{address}"),
        }
    }
}

/// A followed device's move, as the hub took it (#2795): its reads named
/// the device at `to`, and its device was gone from `from`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    /// Where the device answered before.
    pub from: DeviceAddress,
    /// Where it answers now.
    pub to: DeviceAddress,
    /// When the hub took the move, by the wall clock.
    pub when: SystemTime,
    /// How many moves the hub has taken for the point, this one included:
    /// a consumer that fell behind compares it to tell a new move, whatever
    /// the wall clock did meanwhile.
    pub count: u64,
}

/// A restart of a point's device, as the hub took it (#3233): the device's
/// Time_Of_Device_Restart, which the hub read itself, isn't the one it read
/// before. What was commanded there may be lost.
///
/// The hub finds a restart only when it asks: after the device's I-Am or
/// restart notification, for a call of
/// [`read_again`](super::WatchControl::read_again), and in its polls and check
/// reads, if the device takes ReadPropertyMultiple and gives the time in it,
/// and says which device it is when asked or has its instance named by the
/// points ([`Binding::Exactly`]). So where every point of a device is
/// subscribed, a restart that it doesn't announce isn't found until such a
/// call, though the points are subscribed again at their renewal.
/// [`check_every`](super::WatchSettings::check_every) finds it too, but not for
/// a device whose polls don't give the time.
///
/// A device that takes ReadPropertyMultiple may refuse to say which device it
/// is. Watched by its address alone, its polls don't give the time (#3343): a
/// restart that it announces is told at once, but one that nothing announces
/// only after such a call. Name its instance ([`Binding::Exactly`]) to have the
/// polls find that too. If the discovery table had no instance for its address
/// as the points were added, and none of them is subscribed, none of its
/// restarts is told without that.
///
/// A device whose first request of a poll fits only without the time is asked
/// for it once an hour, and for no cue. So its restarts are told up to an hour
/// late, and two in that hour as one.
///
/// Nor can it tell every restart. A device without that property, or
/// without a clock that moves, gives none: its points are subscribed again at
/// their renewal. One whose restart time moves by itself, as it works it out
/// anew for each answer, is taken to have restarted at the first four such
/// changes. After those the hub tells nothing, and subscribes nothing again
/// before its renewal, whether the device announces itself or not, until two
/// readings an hour apart agree. A device that corrects its restart time once
/// its clock was set gives one too many. Two units with the same instance
/// at one address, a fault of the installation, can't be told apart: each change
/// between them is taken for a restart.
#[derive(Debug, Clone, PartialEq)]
pub struct Restarted {
    /// How many restarts the hub has taken for the point, this one included:
    /// a consumer that fell behind compares it to tell a new one, whatever
    /// the wall clock did meanwhile.
    pub count: u64,
    /// When the hub learnt of it, by the wall clock.
    pub when: SystemTime,
    /// What made the hub look.
    pub told_by: ToldBy,
    /// When the device restarted, as it gives that itself: by its own clock,
    /// which may be wrong, or as a number that only another one follows.
    pub at: BACnetTimeStamp,
}

/// What made the hub read a device's restart time, when it found a restart
/// ([`Restarted::told_by`]). An announcement alone is no restart, as any
/// station can send one: only the time read after it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ToldBy {
    /// Nothing but the hub itself: a poll, a read that a call of
    /// [`read_again`](super::WatchControl::read_again) asked for, or a read of
    /// the time alone that the hub makes by itself: once an hour from a device
    /// that can't be asked for it in its polls, and a minute after a restart.
    Poll,
    /// The device announced itself (I-Am).
    IAm,
    /// The device sent a restart notification.
    RestartNotification,
}

/// What a watch follows on an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Watched {
    /// The object: SubscribeCOV, what [`Reads::object`](super::hub::Reads::object)
    /// names read and polled. Its value is the Present_Value.
    Object,
    /// One property, or one element of it: SubscribeCOVProperty.
    Property {
        /// The property.
        property: PropertyIdentifier,
        /// The array element, if one.
        index: Option<u32>,
    },
}

/// A watched point: an object, whole or one property, of the device its
/// [`Binding`] names: at an address, or followed by its instance. The hub
/// keys its entries on it, so two devices sharing an instance, each named
/// by its address, are two points, and a followed device's point stays the
/// same point when the device moves (#2795).
///
/// [`Device::point`](crate::Device::point) makes one from the grammar
/// (`"ai:1"`, `"ao:2 priority-array[8]"`). [`Display`](fmt::Display) writes
/// it back in that grammar after the target: `192.168.1.10:47808
/// analog-input:1`, `2:0x05 analog-output:2 priority-array[8]`, `1234
/// analog-input:1`, `1234@192.168.1.10:47808 analog-input:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Point {
    /// What the device is bound to: an address, an instance followed, or an
    /// instance at an address.
    pub device: Binding,
    /// The object.
    pub object: ObjectIdentifier,
    /// The object or one property.
    pub watched: Watched,
}

impl Point {
    /// This point of a pinned handle, of device `instance` at its address
    /// and no other ([`Binding::Exactly`], #3234):
    /// `device.point("ai:1")?.exactly(1234)?`. Without it, a watch of the
    /// address takes the device there when it starts, whichever it is.
    ///
    /// # Errors
    ///
    /// [`WatchError::Settings`] for an instance past 4194302, and for a
    /// point that follows its device, which has no address to be at.
    pub fn exactly(self, instance: u32) -> Result<Self, WatchError> {
        let address = match self.device {
            Binding::At(address) | Binding::Exactly { address, .. } => address,
            Binding::Follows { .. } => {
                return Err(WatchError::Settings(Refusal::new(
                    "a point that follows its device has no address to name an instance at: make \
                     it from a handle pinned to an address",
                )));
            }
        };
        let device = Binding::Exactly { address, instance };
        device.validate()?;
        Ok(Self { device, ..self })
    }

    /// The property whose value an update carries: an object watch's
    /// Present_Value, or the watched property and its element.
    pub fn property(&self) -> (PropertyIdentifier, Option<u32>) {
        match self.watched {
            Watched::Object => (PropertyIdentifier::PRESENT_VALUE, None),
            Watched::Property { property, index } => (property, index),
        }
    }
}

impl fmt::Display for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let object = self.object;
        write!(
            f,
            "{} {}:{}",
            self.device,
            kebab(object.object_type()),
            object.instance_number()
        )?;
        match self.watched {
            Watched::Object => Ok(()),
            Watched::Property {
                property,
                index: None,
            } => write!(f, " {}", kebab(property)),
            Watched::Property {
                property,
                index: Some(index),
            } => write!(f, " {}[{index}]", kebab(property)),
        }
    }
}

/// Why a point is polled, unreachable or given up: inside a
/// [`State`](super::State), and the hub's
/// [`Snapshot::why`](super::hub::Snapshot::why).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Why {
    /// The device refused the subscription, with its error; or it refused
    /// the service itself for another point before, so it wasn't asked
    /// again ([`CovSupport::Refused`](super::CovSupport::Refused)). Not
    /// asked again.
    Refused(String),
    /// The watch's settings poll every point
    /// ([`WatchSettings::subscribe`](super::WatchSettings::subscribe) is
    /// false): no subscription is asked for.
    PollOnly,
    /// The first read or the subscription had no answer, with the error:
    /// subscribed again after a backoff. Or the point is subscribed and its
    /// device silent
    /// ([`State::Unreachable`](super::State::Unreachable)): its subscription
    /// stands.
    NoAnswer(String),
    /// The device answers, but not for this point (#3188): a request for it
    /// alone went unanswered too, after one it was part of. The device's
    /// other points are read as before. This one is
    /// [`State::Unreachable`](super::State::Unreachable) and asked for alone,
    /// by one request after a poll, less often the longer it lasts, until it
    /// answers. Then it is read and subscribed again, unless its subscription
    /// stands: one its device's silence made unreachable needs no other.
    Unanswered,
    /// The device's subscription table was full, with its error: polled
    /// meanwhile, and asked again after the COV retry's backoff.
    Full(String),
    /// A renewal failed, with its error, or stopped.
    Lapsed(Option<String>),
    /// No way to the device's address was ever known: a remote network the
    /// discovery table has held no router for since the point was watched.
    /// Once one was known, the hub keeps it.
    Missing,
    /// A pinned point's device answers at `to` now: the device there named
    /// itself so, answering the hub's read of its Device object by the
    /// wildcard instance (#2812), and it is gone from the point's address:
    /// its device, asked once more, times out or isn't that one (a device
    /// still answering as it there is a second claimant, and the point
    /// stays watched). The ask is skipped only when no route to the address
    /// is known, or when the hub's own look, after its own request there
    /// went unanswered, found `to` while the address is failing. That read
    /// is cued by the hub's look for a device that stopped answering (the
    /// row at its old address names another instance and only `to` claims
    /// this one) or by a handle following the instance moving there;
    /// neither alone gives the point up. The point is given up
    /// ([`State::Gone`](super::State::Gone)); watch the point at `to`
    /// instead, or watch it following its instance
    /// ([`Binding::Follows`]). The hub starts the point again if the old
    /// address answers for the instance again.
    ///
    /// A following point is never given up for a move: on the same
    /// answers the hub moves its watch to `to` and says so in
    /// [`Update::moved`](super::Update::moved) (#2795).
    ///
    /// A point given up already, for another device at its address
    /// ([`Replaced`](Self::Replaced)), is no longer watched there, so the
    /// old address isn't asked: any device at `to` naming the instance has
    /// it say `Moved`, at most once each turn of the hub's pace. Take `to`
    /// as a hint: a watch made there checks which device answers as any
    /// watch does.
    Moved {
        /// Where the device answers now.
        to: DeviceAddress,
    },
    /// Another device answers at the point's address now: asked (after an
    /// announcement there, the discovery table, or a notification naming
    /// another sender said so), or in a poll's own answer, the device there
    /// names itself `found`, not `watched`, the instance an earlier answer
    /// named for the point. Nothing from the address is taken as
    /// the point's from then on, its values are dropped, and nothing more
    /// is sent for it: its old subscription, which the new device never
    /// held, lapses with its lifetime. A pinned point is given up
    /// ([`State::Gone`](super::State::Gone)), becomes
    /// [`Moved`](Self::Moved) once `watched` announces itself at one other
    /// address and names itself there when read, and starts again when its
    /// address answers for `watched` again. A following point is
    /// [`State::Unreachable`](super::State::Unreachable) for this reason
    /// while the hub looks for its device, and its watch moves where the
    /// hub's reads find it (#2795).
    ///
    /// A point that names its instance with the address
    /// ([`Binding::Exactly`], #3234) is unreachable for this reason from the
    /// first answer that shows it, whether or not its device ever answered
    /// there, and so are all the points of that instance at the address. It
    /// goes on by itself once its device is there again: one read asks for it
    /// after each wait of
    /// [`poll_backoff`](super::hub::WatchOptions::poll_backoff), sooner after
    /// an announcement there.
    Replaced {
        /// The instance the point names, or else an earlier answer named for
        /// it.
        watched: u32,
        /// The instance the device there names itself by now; `None` for
        /// one that is known not to be `watched` but doesn't say which it
        /// is (#3234).
        found: Option<u32>,
    },
    /// The device's COV notifications name device `sender` as their
    /// sender, and a read at its address couldn't tell that name from
    /// another device there (one answers for it, or the device couldn't
    /// say), so they aren't taken (#2603): the point is polled instead, its
    /// subscription cancelled. Nothing is remembered of the device's COV
    /// service: the point is subscribed and the name read again when it
    /// starts again, as is another watch of the device. A point that names
    /// its device's instance with the address ([`Binding::Exactly`]) starts
    /// again by itself, first after the wait a lapsed subscription has, as
    /// another device may have sent that one and be gone, and then after ever
    /// longer ones ([`WatchOptions::retry_cov`](super::hub::WatchOptions::retry_cov)).
    ForeignSender {
        /// The instance the notifications name.
        sender: u32,
    },
    /// A following point's device can't be confirmed at the address the
    /// point was placed at (#2795): the device there didn't name itself when
    /// asked, a read of the instance's own Device object names nothing
    /// on its own (a gateway answers for any instance), and no address the
    /// device left was asked. Nothing it answers is taken and nothing is
    /// subscribed there, and the values it answered while the point ran
    /// without a name are dropped: the point is
    /// [`State::Unreachable`](super::State::Unreachable). The device is asked
    /// again later, as the point's note says: a while after an answer that
    /// may pass (it was short of resources, say) or an hour after it refused
    /// the question, and the point starts once it names itself (#2833).
    /// Watch a device that never does by its address ([`Binding::At`]).
    ///
    /// Or the device at the address of a point that names the instance too
    /// ([`Binding::Exactly`], #3234) answered, and neither proved to be that
    /// instance nor showed that it is another: its answer to the proof was an
    /// error that says nothing of it, or was missing. The point keeps the last
    /// value that came with its proof, and each poll asks again.
    Unconfirmed,
    /// The watch subscribes at most
    /// [`max_subscriptions`](super::WatchSettings::max_subscriptions) points
    /// of a device, and points the hub ranks ahead of this one hold them
    /// (#3138): a higher [`PointOptions::priority`], or the same and watched
    /// first. Polled meanwhile. Not the device's own word, which is
    /// [`Full`](Self::Full): it takes the first slot that frees up, its
    /// start read again and subscribed.
    Capped,
    /// The device refused the property subscription carrying the point's
    /// own COV increment ([`PointOptions::cov_increment`]), with its error,
    /// or refused that service for an earlier point (#3138). Polled; not
    /// asked again. Nothing is written to the object's COV_Increment: watch
    /// the point without the increment to subscribe it with the device's.
    IncrementRefused(String),
    /// A check read (#3137,
    /// [`check_every`](super::WatchSettings::check_every)) found the value
    /// further from the last one notified than the subscription's increment
    /// allows, or any change where no increment applies: the device has
    /// stopped notifying this subscription. The value read is delivered,
    /// the point polled, and subscribed again after the backoff a failed
    /// renewal takes.
    Silent,
}

/// What an application asks of one watched point besides the point itself
/// (#3138), given with it to
/// [`WatchControl::add_with`](super::WatchControl::add_with). The default
/// asks nothing: priority 0 and no increment of its own.
///
/// ```
/// use bacnet_ops::watch::PointOptions;
///
/// let alarm = PointOptions::default().with_priority(10);
/// let zone = PointOptions::default().with_cov_increment(0.5);
/// assert_eq!((alarm.priority, zone.cov_increment), (10, Some(0.5)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct PointOptions {
    /// Its rank for one of its device's subscriptions when the watch's
    /// settings cap them
    /// ([`max_subscriptions`](super::WatchSettings::max_subscriptions)):
    /// higher first, and points of equal priority in the order the hub was
    /// first asked to watch them. 0, the default, is the lowest. A point two
    /// watches hold takes the higher priority either gave, for as long as
    /// it is watched.
    pub priority: u32,
    /// An increment of its own: the hub subscribes the point by
    /// SubscribeCOVProperty with it (an object watch's Present_Value),
    /// so the device reports changes of at least this much without its
    /// COV_Increment being written. Where the device refuses that
    /// subscription the point is polled ([`Why::IncrementRefused`]). A
    /// finite value, zero or more; `None`, the default, subscribes as
    /// [`Device::point`](crate::Device::point) says, with the device's own
    /// increment. A point watched already with another increment, or with
    /// none, refuses one naming this.
    pub cov_increment: Option<f32>,
}

impl PointOptions {
    /// These options with `priority`.
    #[must_use]
    pub fn with_priority(mut self, priority: u32) -> Self {
        self.priority = priority;
        self
    }

    /// These options with an increment of the point's own.
    #[must_use]
    pub fn with_cov_increment(mut self, increment: f32) -> Self {
        self.cov_increment = Some(increment);
        self
    }

    /// Refused unless the increment, if any, is finite and zero or more.
    pub(super) fn validate(&self) -> Result<(), WatchError> {
        match self.cov_increment {
            Some(increment) if !increment.is_finite() || increment < 0.0 => {
                Err(WatchError::Settings(Refusal::new(
                    "a point's COV increment is a finite value of zero or more",
                )))
            }
            _ => Ok(()),
        }
    }
}
