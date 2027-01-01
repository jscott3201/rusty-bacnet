//! What one caller's requests cost, and the caller's own rate.
//!
//! A front end serving several callers (the MCP server's principals, #2066)
//! runs each call under an [`Account`] with [`charged`]. Every request the
//! call sends through [`RequestLimits`](super::RequestLimits) then counts
//! against it, with the time it waited for the limits, and first takes a
//! token from the caller's [`TokenBucket`], when the account has one. The
//! account rides in a task-local, so the client's read paths charge it
//! without passing it along; a request made outside [`charged`] (the TUI's)
//! charges nothing. An [`agent`](Account::agent)'s account marks its
//! requests on the request-rate meter as an agent's, so a front end that
//! shares its client with agents (the TUI, #2185) shows their share.

use bacnet_types::sync::MutexExt;
use std::future::Future;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;

tokio::task_local! {
    static CALL: Call;
}

/// What rides with a [`charged`] call: its account, and how long its
/// requests waited for the limits since the last request record it made
/// (#3149), in microseconds.
struct Call {
    account: Arc<Account>,
    unrecorded_wait_us: AtomicU64,
}

/// One caller's tally: the requests it sent and how long they waited for
/// the limits, and the caller's token bucket, if it has one.
#[derive(Debug, Default)]
pub struct Account {
    requests: AtomicU32,
    throttled_us: AtomicU64,
    bucket: Option<Arc<TokenBucket>>,
    agent: bool,
}

impl Account {
    /// An empty tally, whose requests also take tokens from `bucket`.
    pub fn new(bucket: Option<Arc<TokenBucket>>) -> Self {
        Self {
            requests: AtomicU32::new(0),
            throttled_us: AtomicU64::new(0),
            bucket,
            agent: false,
        }
    }

    /// [`new`](Self::new), for an agent's call: the meter counts its
    /// requests as an agent's ([`RequestLimits::recent_agents`]).
    ///
    /// [`RequestLimits::recent_agents`]: super::RequestLimits::recent_agents
    pub fn agent(bucket: Option<Arc<TokenBucket>>) -> Self {
        Self {
            agent: true,
            ..Self::new(bucket)
        }
    }

    /// Whether it is an agent's ([`agent`](Self::agent)).
    pub fn is_agent(&self) -> bool {
        self.agent
    }

    /// Requests counted so far.
    pub fn requests(&self) -> u32 {
        self.requests.load(Ordering::Relaxed)
    }

    /// Time the requests spent waiting for a device's gate, the caller's
    /// bucket, a network's rate or the global rate.
    pub fn throttled(&self) -> Duration {
        Duration::from_micros(self.throttled_us.load(Ordering::Relaxed))
    }

    pub(super) fn count_request(&self) {
        self.requests.fetch_add(1, Ordering::Relaxed);
    }

    /// Take back a request counted for a send that never left.
    fn uncount_request(&self) {
        // The refunded request was counted just before, by this call's
        // own task, so the count is above zero here.
        if self.requests.load(Ordering::Relaxed) > 0 {
            self.requests.fetch_sub(1, Ordering::Relaxed);
        }
    }

    fn add_wait(&self, waited: Duration) {
        let micros = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX);
        self.throttled_us.fetch_add(micros, Ordering::Relaxed);
    }

    pub(super) fn bucket(&self) -> Option<&TokenBucket> {
        self.bucket.as_deref()
    }
}

/// Run `future` with every request it sends charged to `account`.
pub async fn charged<F: Future>(account: Arc<Account>, future: F) -> F::Output {
    let call = Call {
        account,
        unrecorded_wait_us: AtomicU64::new(0),
    };
    CALL.scope(call, future).await
}

/// Take back the last request this task's call was charged for, when its
/// send failed before anything left (the transport refused it).
pub fn refund() {
    if let Some(account) = current() {
        account.uncount_request();
    }
}

/// The account of the call running on this task, if any.
pub(super) fn current() -> Option<Arc<Account>> {
    CALL.try_with(|call| Arc::clone(&call.account)).ok()
}

/// Whether `account`, the running call's, is an agent's.
pub(super) fn is_agent(account: Option<&Account>) -> bool {
    account.is_some_and(Account::is_agent)
}

/// The call running on this task waited `waited` for the limits: counted
/// on its account, and kept for the record of the request it waited for.
pub(super) fn waited(account: &Account, waited: Duration) {
    account.add_wait(waited);
    let micros = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX);
    let _ = CALL.try_with(|call| call.unrecorded_wait_us.fetch_add(micros, Ordering::Relaxed));
}

/// The account of the call running on this task and the limits wait
/// [`waited`] kept since this was last asked, for a request's record.
pub(super) fn for_record() -> Option<(Arc<Account>, Duration)> {
    CALL.try_with(|call| {
        let micros = call.unrecorded_wait_us.swap(0, Ordering::Relaxed);
        (Arc::clone(&call.account), Duration::from_micros(micros))
    })
    .ok()
}

/// A token bucket: at most `burst` requests at once, refilled at
/// `per_second`. A caller that finds it empty waits for its token, which
/// is booked as it starts waiting, so callers are served in turn. A
/// request through [`RequestLimits`](super::RequestLimits) holds its token
/// until it goes: withdrawn before, waiting for the bucket, its device's
/// gate or a place, it gives the token back (#2202).
#[derive(Debug)]
pub struct TokenBucket {
    per_second: f64,
    burst: f64,
    state: Mutex<Tokens>,
}

#[derive(Debug)]
struct Tokens {
    /// Tokens left; below zero, tokens already promised to waiters.
    left: f64,
    at: Instant,
}

impl TokenBucket {
    /// A bucket of `burst` tokens (at least one), refilled at `per_second`;
    /// 0 means no limit.
    pub fn new(per_second: u32, burst: u32) -> Self {
        let burst = f64::from(burst.max(1));
        Self {
            per_second: f64::from(per_second),
            burst,
            state: Mutex::new(Tokens {
                left: burst,
                at: Instant::now(),
            }),
        }
    }

    /// Take a token, waiting for one when the bucket is empty.
    pub async fn take(&self) {
        if let Some(token) = self.hold().await {
            token.keep();
        }
    }

    /// [`take`](Self::take), the token held by the guard returned: dropped
    /// before [`Refund::keep`] (the request withdrawn before it went), the
    /// token goes back. `None` when the bucket doesn't limit.
    pub(super) async fn hold(&self) -> Option<Refund<'_>> {
        // Booked now: a wait dropped from here on gives it back.
        let (token, wait) = self.book()?;
        if let Some(wait) = wait {
            tokio::time::sleep(wait).await;
        }
        Some(token)
    }

    /// Book a token, and how long it takes to come if the bucket is empty.
    /// A request that goes before that owes it: those that come later wait
    /// for it. `None` when the bucket doesn't limit.
    pub(super) fn book(&self) -> Option<(Refund<'_>, Option<Duration>)> {
        if self.per_second == 0.0 {
            return None;
        }
        let mut tokens = self.state.locked();
        let now = Instant::now();
        let refill = now.saturating_duration_since(tokens.at).as_secs_f64() * self.per_second;
        tokens.left = (tokens.left + refill).min(self.burst) - 1.0;
        tokens.at = now;
        let wait =
            (tokens.left < 0.0).then(|| Duration::from_secs_f64(-tokens.left / self.per_second));
        let token = Refund {
            bucket: self,
            armed: true,
        };
        Some((token, wait))
    }
}

/// A token booked for a request that hasn't gone yet: dropped before
/// [`keep`](Self::keep), the token goes back to the bucket.
pub(super) struct Refund<'a> {
    bucket: &'a TokenBucket,
    armed: bool,
}

impl Refund<'_> {
    /// The request is going: the token is spent.
    pub(super) fn keep(mut self) {
        self.armed = false;
    }
}

impl Drop for Refund<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut tokens = self.bucket.state.locked();
            tokens.left += 1.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full bucket gives its burst at once, then one token every
    /// `1 / per_second`; after an idle spell it is full again.
    #[tokio::test(start_paused = true)]
    async fn a_bucket_gives_its_burst_then_its_rate() {
        let bucket = TokenBucket::new(5, 3);
        let start = Instant::now();
        let mut times = Vec::new();
        for _ in 0..5 {
            bucket.take().await;
            times.push((Instant::now() - start).as_millis());
        }
        assert_eq!(times, [0, 0, 0, 200, 400]);
        tokio::time::sleep(Duration::from_secs(10)).await;
        let before = Instant::now();
        for _ in 0..3 {
            bucket.take().await;
        }
        assert_eq!(Instant::now(), before, "refilled to the burst, no more");
        bucket.take().await;
        assert_eq!(Instant::now() - before, Duration::from_millis(200));
        let unlimited = TokenBucket::new(0, 1);
        let before = Instant::now();
        for _ in 0..100 {
            unlimited.take().await;
        }
        assert_eq!(Instant::now(), before);
    }

    /// A wait dropped before its token comes gives the token back: the
    /// next caller waits for one token, not for those of the dropped waits.
    #[tokio::test(start_paused = true)]
    async fn a_dropped_wait_gives_its_token_back() {
        use std::future::Future as _;
        use std::task::{Context, Poll, Waker};
        let bucket = TokenBucket::new(1, 1);
        let start = Instant::now();
        bucket.take().await;
        for _ in 0..3 {
            let mut wait = std::pin::pin!(bucket.take());
            let polled = wait.as_mut().poll(&mut Context::from_waker(Waker::noop()));
            assert_eq!(polled, Poll::Pending, "the bucket is empty");
        }
        bucket.take().await;
        assert_eq!(Instant::now() - start, Duration::from_secs(1));
    }

    /// A charged future sees its account; one outside sees none.
    #[tokio::test]
    async fn the_account_rides_with_the_call() {
        assert!(current().is_none());
        let account = Arc::new(Account::new(None));
        charged(Arc::clone(&account), async {
            current().expect("an account").count_request();
        })
        .await;
        assert_eq!(account.requests(), 1);
    }
}
