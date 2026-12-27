//! What follows a failed read of a B/IP or B/IPv6 socket (#3161): the one
//! rule for the socket every send leaves from and for each broadcast
//! listener, which keep one [`ReadErrors`] each.
//!
//! The operating system's error falls into one of three classes, by its
//! number and not by its [`io::ErrorKind`]: two numbers can share a kind, and
//! some have none.
//!
//! | Class | What follows | Linux, macOS and the other Unixes | Windows |
//! |---|---|---|---|
//! | [About one datagram](ErrorClass::OneDatagram) | read on at once | `ECONNREFUSED`, `ECONNRESET`, `EHOSTUNREACH`, `ENETUNREACH`, `EMSGSIZE` | `WSAECONNRESET`, `WSAENETRESET`, `WSAEMSGSIZE` |
//! | [Passing](ErrorClass::Passing) | read on after [`PAUSE`], for at most [`LONGEST_RUN`] in a row | `ENOBUFS`, `ENOMEM`, `ENETDOWN` and any number not listed here | `WSAENOBUFS`, `WSAENETDOWN` and any number not listed here |
//! | [The socket is unusable](ErrorClass::Unusable) | the socket closes | `EBADF`, `ENOTSOCK`, `EFAULT`, `EINVAL`, `ENOTCONN`, `EOPNOTSUPP` | `WSAENOTSOCK`, `WSAEFAULT`, `WSAEINVAL`, `WSAENOTCONN`, `WSAEOPNOTSUPP`, `WSANOTINITIALISED`, `WSA_OPERATION_ABORTED` |
//!
//! **About one datagram.** The system reports what became of a datagram sent
//! earlier (its port was closed, its host or network out of reach, the
//! datagram too large for the path), or, with `WSAEMSGSIZE`, that it cut
//! short the one it read. The socket is as good as before, and each read
//! takes one report off it. Another station can cause these at will, so they
//! have no pause, which would let it slow the link, and no limit, which would
//! let it end the link. They leave a run of passing errors as it is, neither
//! ending it nor drawing it out, so that station has no hand in that either.
//!
//! **Passing.** A shortage of memory or an interface that is down says
//! nothing about the socket and usually goes away by itself. The read fails
//! again at once until it does, so a pause keeps the loop from spinning. An
//! error nobody listed is taken for one of these: the systems' manuals name
//! more errors in more places than any one list, so an unknown one must not
//! end the link at once. One with no number at all, which comes from this
//! process and not from the system, is treated the same. An error that never
//! goes away does end the link, or the host would take a dead one for a quiet
//! one: a run of them ends when a datagram is read, or when a read waits
//! longer than [`QUIET`] without another, and a run that lasts
//! [`LONGEST_RUN`] closes the socket.
//!
//! **The socket is unusable.** The descriptor or the call itself is wrong,
//! and no later read can go better.
//!
//! Two failures are not in the table. A read a signal interrupted took
//! nothing off the socket: it is read again and not even counted (#3166). And
//! the transport refuses a datagram it can't use itself, with an
//! `InvalidData` error that has no number: one cut short, or without usable
//! metadata (udp_metadata.rs). That datagram was read and is dropped, and
//! reading goes on.
//!
//! When the socket every send leaves from closes, the transport's receive
//! side ends and the network layer's queue closes, which a client tells its
//! host (#3160). A broadcast listener closes alone.
//!
//! With no run under way, reading a datagram arms no timer and reads no
//! clock.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::time::Instant;
use tracing::debug;

use crate::warn_throttle::WarnThrottle;

/// How long a socket isn't read after a passing error.
pub(crate) const PAUSE: Duration = Duration::from_millis(100);

/// How long passing errors may go on in a row before the socket closes.
pub(crate) const LONGEST_RUN: Duration = Duration::from_secs(10);

/// How long a read waits without another passing error before the run is
/// over.
pub(crate) const QUIET: Duration = Duration::from_secs(1);

/// What an error the operating system returned from a read says; the module
/// documentation has the numbers and the reasons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ErrorClass {
    /// It concerns one datagram, mostly one sent earlier.
    OneDatagram,
    /// It should go away by itself, or nobody listed it.
    Passing,
    /// No later read of the socket can go better.
    Unusable,
}

/// One platform's error numbers. A number in neither list is passing.
struct ErrorNumbers {
    one_datagram: &'static [i32],
    unusable: &'static [i32],
}

impl ErrorNumbers {
    /// This platform's.
    #[cfg(unix)]
    const HOST: Self = Self {
        one_datagram: &[
            libc::ECONNREFUSED,
            libc::ECONNRESET,
            libc::EHOSTUNREACH,
            libc::ENETUNREACH,
            libc::EMSGSIZE,
        ],
        unusable: &[
            libc::EBADF,
            libc::ENOTSOCK,
            libc::EFAULT,
            libc::EINVAL,
            libc::ENOTCONN,
            libc::EOPNOTSUPP,
        ],
    };
    /// This platform's.
    #[cfg(windows)]
    const HOST: Self = Self::WINDOWS;
    /// This platform's, where no UDP receive is supported.
    #[cfg(not(any(unix, windows)))]
    const HOST: Self = Self {
        one_datagram: &[],
        unusable: &[],
    };

    /// Windows', built on every host for its tests.
    #[cfg(any(windows, test))]
    const WINDOWS: Self = Self {
        one_datagram: &[
            winsock::WSAECONNRESET,
            winsock::WSAENETRESET,
            winsock::WSAEMSGSIZE,
        ],
        unusable: &[
            winsock::WSAENOTSOCK,
            winsock::WSAEFAULT,
            winsock::WSAEINVAL,
            winsock::WSAENOTCONN,
            winsock::WSAEOPNOTSUPP,
            winsock::WSANOTINITIALISED,
            winsock::WSA_OPERATION_ABORTED,
        ],
    };

    /// The class of the error with this number, or with none.
    fn class(&self, number: Option<i32>) -> ErrorClass {
        match number {
            Some(number) if self.one_datagram.contains(&number) => ErrorClass::OneDatagram,
            Some(number) if self.unusable.contains(&number) => ErrorClass::Unusable,
            _ => ErrorClass::Passing,
        }
    }
}

/// Winsock's error numbers, spelled out so that every host builds and tests
/// the Windows table; on Windows each is pinned to windows-sys.
#[cfg(any(windows, test))]
mod winsock {
    pub(super) const WSA_OPERATION_ABORTED: i32 = 995;
    pub(super) const WSAEFAULT: i32 = 10014;
    pub(super) const WSAEINVAL: i32 = 10022;
    pub(super) const WSAENOTSOCK: i32 = 10038;
    pub(super) const WSAEMSGSIZE: i32 = 10040;
    pub(super) const WSAEOPNOTSUPP: i32 = 10045;
    pub(super) const WSAENETRESET: i32 = 10052;
    pub(super) const WSAECONNRESET: i32 = 10054;
    pub(super) const WSAENOTCONN: i32 = 10057;
    pub(super) const WSANOTINITIALISED: i32 = 10093;

    #[cfg(windows)]
    const _: () = {
        use windows_sys::Win32::Networking::WinSock as ws;
        assert!(WSA_OPERATION_ABORTED == ws::WSA_OPERATION_ABORTED);
        assert!(WSAEFAULT == ws::WSAEFAULT);
        assert!(WSAEINVAL == ws::WSAEINVAL);
        assert!(WSAENOTSOCK == ws::WSAENOTSOCK);
        assert!(WSAEMSGSIZE == ws::WSAEMSGSIZE);
        assert!(WSAEOPNOTSUPP == ws::WSAEOPNOTSUPP);
        assert!(WSAENETRESET == ws::WSAENETRESET);
        assert!(WSAECONNRESET == ws::WSAECONNRESET);
        assert!(WSAENOTCONN == ws::WSAENOTCONN);
        assert!(WSANOTINITIALISED == ws::WSANOTINITIALISED);
    };
}

/// Whether the transport refused the datagram itself (udp_metadata.rs)
/// rather than the operating system the read.
fn refused_datagram(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::InvalidData && error.raw_os_error().is_none()
}

/// Whether a failed read cost one datagram at most, so that the next can be
/// read at once whatever else is going on: it was interrupted, the transport
/// refused what it read, or the error is
/// [about one datagram](ErrorClass::OneDatagram).
#[cfg(any(feature = "ipv6", test))]
pub(crate) fn costs_one_datagram(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Interrupted
        || refused_datagram(error)
        || ErrorNumbers::HOST.class(error.raw_os_error()) == ErrorClass::OneDatagram
}

/// A transport's count of failed reads, over all of its sockets, and the
/// throttles on the warnings about them. The two classes that read on warn
/// apart, so that a station causing the first can't hide the second.
#[derive(Debug, Default)]
pub(crate) struct ReadErrorCount {
    pub(crate) count: AtomicU64,
    one_datagram: WarnThrottle,
    passing: WarnThrottle,
}

/// What a socket's owner does after a failed read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AfterError {
    /// Read the socket again. A pause, if one is due, comes with the next
    /// read ([`ReadErrors::pausing`]).
    ReadOn,
    /// Close the socket, with the error as the last one it returned.
    Close,
}

/// One socket's failed reads: the run of passing errors it is in, if any.
/// Its owner calls [`failed`](Self::failed) after each failed read and
/// [`datagram_read`](Self::datagram_read) after each datagram, and before a
/// read that waits, waits out a pause that is due ([`pausing`](Self::pausing),
/// [`pause`](Self::pause)).
///
/// The run is boxed and there is none on a socket without errors, so the
/// receive path pays for a null check.
#[derive(Debug, Default)]
pub(crate) struct ReadErrors(Option<Box<Run>>);

/// Passing errors in a row.
#[derive(Debug)]
struct Run {
    /// When its first error came.
    since: Instant,
    /// When the pause after its last error is over.
    resume_at: Instant,
    /// When the socket was first read after that pause.
    reading_since: Option<Instant>,
}

impl ReadErrors {
    /// Whether the socket is in a run of passing errors.
    #[inline]
    pub(crate) fn in_run(&self) -> bool {
        self.0.is_some()
    }

    /// Whether a pause is due before the next read.
    #[inline]
    pub(crate) fn pausing(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|run| run.reading_since.is_none())
    }

    /// Wait out the pause that is due, if one is, and note that reading
    /// begins. Cancel-safe: a later call waits for the same moment. Boxed, so
    /// that the timer doesn't grow the future of a read without one.
    #[cold]
    #[inline(never)]
    pub(crate) fn pause(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {
            if let Some(run) = &mut self.0
                && run.reading_since.is_none()
            {
                tokio::time::sleep_until(run.resume_at).await;
                run.reading_since = Some(Instant::now());
            }
        })
    }

    /// Whether the socket may be read now, for a read that doesn't wait:
    /// `false` during a pause. It notes that reading begins as
    /// [`pause`](Self::pause) does.
    #[inline]
    pub(crate) fn may_read(&mut self) -> bool {
        !self.pausing() || self.pause_is_over()
    }

    #[cold]
    #[inline(never)]
    fn pause_is_over(&mut self) -> bool {
        let Some(run) = &mut self.0 else {
            return true;
        };
        let now = Instant::now();
        if now < run.resume_at {
            return false;
        }
        run.reading_since = Some(now);
        true
    }

    /// A datagram was read, which ends a run.
    #[inline]
    pub(crate) fn datagram_read(&mut self) {
        if self.in_run() {
            self.end_run();
        }
    }

    #[cold]
    #[inline(never)]
    fn end_run(&mut self) {
        self.0 = None;
    }

    /// Count and log a failed read of `socket`, the name the log gives it,
    /// and say what follows. Closing the socket is the caller's to log: only
    /// it knows what ends with it.
    #[cold]
    #[inline(never)]
    pub(crate) fn failed(
        &mut self,
        error: &io::Error,
        socket: &'static str,
        errors: &ReadErrorCount,
    ) -> AfterError {
        if error.kind() == io::ErrorKind::Interrupted {
            debug!(%error, socket, "UDP receive interrupted; reading again");
            return AfterError::ReadOn;
        }
        errors.count.fetch_add(1, Ordering::Relaxed);
        if refused_datagram(error) {
            self.datagram_read();
            debug!(%error, socket, "Dropping a UDP datagram this node can't use");
            return AfterError::ReadOn;
        }
        match ErrorNumbers::HOST.class(error.raw_os_error()) {
            ErrorClass::OneDatagram => {
                crate::warn_throttled!(
                    errors.one_datagram,
                    %error,
                    socket,
                    "UDP receive error about one datagram; reading on"
                );
                AfterError::ReadOn
            }
            ErrorClass::Passing if self.run_goes_on() => {
                crate::warn_throttled!(
                    errors.passing,
                    %error,
                    socket,
                    "UDP receive error; reading on after a pause"
                );
                AfterError::ReadOn
            }
            ErrorClass::Passing | ErrorClass::Unusable => AfterError::Close,
        }
    }

    /// Add a passing error to the run, or begin one with it, and pause the
    /// socket. `false`, with nothing changed, once the run has lasted
    /// [`LONGEST_RUN`].
    fn run_goes_on(&mut self) -> bool {
        let now = Instant::now();
        // Only an error can show that a run ended in quiet, so that is
        // checked here, with no timer.
        let since = match &self.0 {
            Some(run) if !run.was_quiet(now) => run.since,
            _ => now,
        };
        if now.saturating_duration_since(since) >= LONGEST_RUN {
            return false;
        }
        let run = Run {
            since,
            resume_at: now + PAUSE,
            reading_since: None,
        };
        match &mut self.0 {
            Some(old) => **old = run,
            None => self.0 = Some(Box::new(run)),
        }
        true
    }
}

impl Run {
    /// Whether the socket was read for longer than [`QUIET`] before `now`
    /// with no passing error.
    fn was_quiet(&self, now: Instant) -> bool {
        self.reading_since
            .is_some_and(|since| now.saturating_duration_since(since) > QUIET)
    }
}

#[cfg(test)]
#[path = "udp_receive_errors_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "udp_receive_errors_link_tests.rs"]
mod link_tests;
