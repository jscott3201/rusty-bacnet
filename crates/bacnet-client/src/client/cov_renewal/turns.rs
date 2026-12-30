//! What an application with limits of its own has to say of the renewals that
//! the client sends by itself (#3241): when each may go.

use std::fmt::Debug;
use std::future::Future;
use std::num::NonZeroU8;
use std::pin::Pin;
use std::time::Duration;

use bacnet_types::error::Error;
use tokio::time::Instant;

/// Gives the renewals of a managed subscription their turns
/// ([`ManagedCovSubscriptionOptions::with_renewal_turns`]), so that they keep
/// to the limits of an application that has some for its own requests: a rate,
/// or one request at a time to a device.
///
/// The client asks for a [`turn`](Self::turn) as a renewal falls due, and
/// sends it when that comes. It asks for none for the first request, which it
/// sends from its caller's context.
///
/// ```
/// use std::sync::Arc;
/// use bacnet_client::client::{DueRenewal, RenewalTurn, RenewalTurns, RenewalWait};
/// use bacnet_types::error::Error;
/// use tokio::sync::{OwnedSemaphorePermit, Semaphore};
///
/// /// One request at a time, renewals among them.
/// #[derive(Debug)]
/// struct OneAtATime(Arc<Semaphore>);
///
/// struct Held(Option<OwnedSemaphorePermit>);
///
/// impl RenewalTurns for OneAtATime {
///     fn turn(&self, _renewal: DueRenewal) -> RenewalWait {
///         let gate = Arc::clone(&self.0);
///         Box::pin(async move {
///             let held = Held(gate.acquire_owned().await.ok());
///             Box::new(held) as Box<dyn RenewalTurn>
///         })
///     }
/// }
///
/// impl RenewalTurn for Held {
///     // Dropped as this returns, the permit is free again.
///     fn ended(self: Box<Self>, _result: Result<(), &Error>) -> Option<RenewalWait> {
///         None
///     }
/// }
/// ```
///
/// [`ManagedCovSubscriptionOptions::with_renewal_turns`]: super::ManagedCovSubscriptionOptions::with_renewal_turns
pub trait RenewalTurns: Debug + Send + Sync {
    /// The wait for the turn of `renewal`, which is due.
    ///
    /// The client drops the wait, at any point of it, as the subscription is
    /// stopped or its client's receive side ends, and once it is too late
    /// ([`DueRenewal::ends`]): the renewal fails then, with
    /// [`Error::LimitReached`] and nothing sent. A turn that the wait was
    /// given by then has to be free again. The wait may stay pending for as
    /// long as it likes.
    fn turn(&self, renewal: DueRenewal) -> RenewalWait;
}

/// The wait for a renewal's turn ([`RenewalTurns::turn`]).
pub type RenewalWait = Pin<Box<dyn Future<Output = Box<dyn RenewalTurn>> + Send>>;

/// A renewal's turn: the client keeps it from just before the renewal is sent
/// until that has ended, and tells it how. It drops the turn instead as the
/// subscription is stopped meanwhile.
pub trait RenewalTurn: Send {
    /// How often the renewal is sent at most in this turn, as often as it goes
    /// unanswered; `None`, the default, for as often as the client's settings
    /// allow, which is the most in any case.
    fn attempts(&self) -> Option<NonZeroU8> {
        None
    }

    /// The renewal has ended with `result`. It is over with that, or, if it
    /// failed and this gives one more wait, goes again in the turn that this
    /// brings. Should that not come in time, the renewal fails with the error
    /// of this one.
    fn ended(self: Box<Self>, result: Result<(), &Error>) -> Option<RenewalWait>;
}

/// A renewal that is due ([`RenewalTurns::turn`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct DueRenewal {
    /// Since when it is due.
    pub due: Instant,
    /// The end of its subscription's lifetime, as far as the client knows: the
    /// renewal isn't sent from then on. A notification that names less moves
    /// it, and then the client drops the wait sooner than this says.
    pub ends: Instant,
    /// The [`renewal_margin`] of the subscription. A renewal is usually due
    /// that long before the end, and one that goes early, as the first may,
    /// has more time.
    ///
    /// [`renewal_margin`]: super::ManagedCovSubscriptionOptions::renewal_margin
    pub margin: Duration,
    /// How often the client's settings let a request be sent that isn't
    /// answered.
    pub attempts: NonZeroU8,
}

impl DueRenewal {
    /// One that is due since `due`, `margin` before its lifetime ends, for a
    /// client that sends a request once. The other fields can be set after.
    pub fn new(due: Instant, margin: Duration) -> Self {
        Self {
            due,
            ends: due + margin,
            margin,
            attempts: NonZeroU8::MIN,
        }
    }
}
