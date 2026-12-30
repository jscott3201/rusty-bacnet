//! What a device of the [`bench`](super) is and does.

use std::collections::BTreeSet;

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
    /// An Unsigned with the tag of its type, which is no time.
    Unsigned(u8),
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
        }
    }

    pub(in crate::watch::exact_tests) fn with(mut self, change: impl FnOnce(&mut Self)) -> Self {
        change(&mut self);
        self
    }
}
