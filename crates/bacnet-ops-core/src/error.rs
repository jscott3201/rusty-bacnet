//! The two errors of this crate's own: [`ParseError`], text the grammar
//! refuses where the caller gets a typed error, and [`PagingFault`], a
//! device that breaks the rules of a paged read.
//!
//! `bacnet-ops` turns each into its `OpsError` (`OpsError::Parse` and
//! `OpsError::Paging`), so `?` carries them into a client call's error.
//! Most of the grammar ([`parse`](crate::parse)) returns its reason as a
//! `String`, which the caller wraps with what the text was meant to be.

use std::fmt;

use bacnet_types::primitives::ObjectIdentifier;

use crate::label::kebab;

/// Text this crate can't use as what it was meant to be: so far a command
/// priority ([`Priority`](crate::write::Priority)).
///
/// It shows as its [`reason`](Self::reason) alone, the sentence the tools
/// print.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParseError {
    /// What the text was meant to be: `"priority"`.
    pub what: &'static str,
    /// The text as given.
    pub input: String,
    /// Why it was refused, as a sentence that names the text.
    pub reason: String,
}

impl ParseError {
    /// Text refused as a `what`, for `reason`.
    pub fn new(what: &'static str, input: &str, reason: String) -> Self {
        Self {
            what,
            input: input.to_string(),
            reason,
        }
    }
}

impl fmt::Display for ParseError {
    /// The reason.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for ParseError {}

/// How a device broke the rules of a paged read (`bacnet-ops`'
/// `OpsError::Paging`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PagingFault {
    /// An answer named an object an earlier answer of the same read named:
    /// reading on would list it twice, or go round for ever.
    Repeated {
        /// The paged service, `GetEventInformation`.
        service: &'static str,
        /// The object named again.
        object: ObjectIdentifier,
    },
    /// An answer said more remain but named no new object to go on after.
    Stalled {
        /// The paged service, `GetEventInformation`.
        service: &'static str,
    },
}

impl fmt::Display for PagingFault {
    /// `GetEventInformation named analog-input:3 again`, the object as the
    /// tools' arguments write it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Repeated { service, object } => write!(
                f,
                "{service} named {}:{} again",
                kebab(object.object_type()),
                object.instance_number()
            ),
            Self::Stalled { service } => {
                write!(f, "{service} said more remain but named no new object")
            }
        }
    }
}

impl std::error::Error for PagingFault {}
