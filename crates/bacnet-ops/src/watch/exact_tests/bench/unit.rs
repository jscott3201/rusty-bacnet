//! What a device of the [`bench`](super) is and does.

use std::collections::{BTreeMap, BTreeSet};

use bacnet_encoding::primitives;
use bacnet_types::primitives::{BACnetTimeStamp, Date, Time};
use bytes::BytesMut;

use crate::device::test_bus::failure::Failure;

/// How a device answers a ReadPropertyMultiple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::watch::exact_tests) enum Rpm {
    Takes,
    /// Rejects the service.
    Refuses,
    /// Fails one that asks for an object it doesn't have as a whole.
    AllOrNothing,
}

/// How it answers a subscription, or its renewal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::watch::exact_tests) enum Cov {
    Takes,
    /// It doesn't have the service.
    Refuses,
    /// It has no room for one more.
    Full,
}

/// What it gives as the time of its last restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::watch::exact_tests) enum Since {
    /// A sequence number.
    Number(u16),
    /// So many seconds after a midnight, with the date.
    Seconds(u64),
    /// An Unsigned with the tag of its type, which is no time.
    Unsigned(u8),
}

impl Since {
    pub(super) fn encoded(self) -> BytesMut {
        let mut value = BytesMut::new();
        let at = match self {
            Self::Unsigned(at) => {
                primitives::encode_app_unsigned(&mut value, at.into());
                return value;
            }
            Self::Number(at) => BACnetTimeStamp::SequenceNumber(at),
            Self::Seconds(at) => {
                let part = |of: u64| u8::try_from(of).unwrap();
                BACnetTimeStamp::DateTime {
                    date: Date {
                        year: 126,
                        month: 12,
                        day: part(1 + at / 86_400),
                        day_of_week: Date::UNSPECIFIED,
                    },
                    time: Time {
                        hour: part(at / 3600 % 24),
                        minute: part(at / 60 % 60),
                        second: part(at % 60),
                        hundredths: 0,
                    },
                }
            }
        };
        primitives::encode_timestamp_choice(&mut value, &at).unwrap();
        value
    }
}

/// What it does with a request for the time of its last restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::watch::exact_tests) enum Timed {
    Takes,
    /// It fails the request as a whole.
    Fails(Failure),
    /// It leaves it unanswered.
    Ignores,
}

/// One device, that answers all it has at once.
#[derive(Debug, Clone)]
pub(in crate::watch::exact_tests) struct Unit {
    /// Its number on the bench, in every value it gives.
    pub(super) mark: u32,
    pub(in crate::watch::exact_tests) instance: u32,
    /// The Device objects it answers for besides its own, as a gateway.
    pub(in crate::watch::exact_tests) also: BTreeSet<u32>,
    /// It refuses the wildcard instance.
    pub(in crate::watch::exact_tests) unnamed: bool,
    /// It answers the read of any Device object with an error that may pass.
    pub(in crate::watch::exact_tests) unclear: bool,
    /// The instance its notifications name.
    pub(in crate::watch::exact_tests) sender: u32,
    pub(in crate::watch::exact_tests) rpm: Rpm,
    /// An answer for more properties than so many is too large, and it says
    /// so, or leaves the request unanswered.
    pub(in crate::watch::exact_tests) most: usize,
    pub(in crate::watch::exact_tests) drops: bool,
    pub(in crate::watch::exact_tests) cov: Cov,
    /// It sends a notification after each subscription.
    pub(in crate::watch::exact_tests) notifies: bool,
    /// The Analog Inputs that answer nothing, and those it doesn't have.
    pub(in crate::watch::exact_tests) silent: BTreeSet<u32>,
    pub(in crate::watch::exact_tests) missing: BTreeSet<u32>,
    /// Those its answers to a batch leave out.
    pub(in crate::watch::exact_tests) omitted: BTreeSet<u32>,
    /// Its values never change.
    pub(in crate::watch::exact_tests) steady: bool,
    /// When it last restarted, as it says, if it has that property.
    pub(in crate::watch::exact_tests) restarted: Option<Since>,
    /// The same for the instances of `also` that have a time of their own.
    pub(in crate::watch::exact_tests) times: BTreeMap<u32, Since>,
    /// It gives that for whichever Device object it is asked of.
    pub(in crate::watch::exact_tests) tells: bool,
    /// What it does if it is asked for that in a poll, and alone.
    pub(in crate::watch::exact_tests) timed: Timed,
    pub(in crate::watch::exact_tests) time_alone: Timed,
}

impl Unit {
    pub(in crate::watch::exact_tests) fn new(instance: u32) -> Self {
        Self {
            mark: 0,
            instance,
            also: BTreeSet::new(),
            unnamed: false,
            unclear: false,
            sender: instance,
            rpm: Rpm::Takes,
            most: usize::MAX,
            drops: false,
            cov: Cov::Takes,
            notifies: true,
            silent: BTreeSet::new(),
            missing: BTreeSet::new(),
            omitted: BTreeSet::new(),
            steady: false,
            restarted: None,
            times: BTreeMap::new(),
            tells: false,
            timed: Timed::Takes,
            time_alone: Timed::Takes,
        }
    }

    pub(in crate::watch::exact_tests) fn with(mut self, change: impl FnOnce(&mut Self)) -> Self {
        change(&mut self);
        self
    }
}
