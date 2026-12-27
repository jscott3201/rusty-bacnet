//! Failed reads a test puts in front of a real UDP socket (#3161). Each
//! receiver has a script, empty unless a test fills it, which is asked where
//! the operating system would be: everything above that call, Tokio's
//! readiness and its cooperative budget included, runs as in production.
//!
//! A waiting read asks its script only once the socket is readable, so a
//! test sends the socket a datagram, which stays queued while the script
//! fails.

use std::cell::RefCell;
use std::io;
use std::sync::{Arc, Mutex};

use bacnet_types::sync::MutexExt;
use tokio::time::Instant;

/// The most reads a script serves. The next one panics, which ends the
/// receive task: a loop that nothing ends would otherwise keep a test busy,
/// and its record of reads growing, until the test times out.
pub(crate) const MOST_READS: usize = 1_000_000;

/// One read: the number of the error it fails with, or `None` to read the
/// socket.
pub(crate) type Step = Option<i32>;

/// What the next reads of one socket do.
#[derive(Default)]
pub(crate) struct ReadScript(Mutex<State>);

#[derive(Default)]
struct State {
    steps: Option<Box<dyn Iterator<Item = Step> + Send>>,
    /// When each read since the steps were set was made.
    reads: Vec<Instant>,
}

thread_local! {
    static OPENED: RefCell<Vec<Arc<ReadScript>>> = const { RefCell::new(Vec::new()) };
}

impl ReadScript {
    /// The script of a receiver opened on this thread.
    pub(super) fn open() -> Arc<Self> {
        let script = Arc::new(Self::default());
        OPENED.with_borrow_mut(|opened| opened.push(Arc::clone(&script)));
        script
    }

    /// The scripts of the receivers opened on this thread since the last
    /// call, in that order. On a current-thread runtime, the
    /// `#[tokio::test]` default, a transport opens all of its sockets there.
    pub(crate) fn opened() -> Vec<Arc<Self>> {
        OPENED.take()
    }

    /// Have the next reads do `steps`, one each, and read the socket after
    /// them.
    pub(crate) fn set<I>(&self, steps: I)
    where
        I: IntoIterator<Item = Step>,
        I::IntoIter: Send + 'static,
    {
        *self.0.locked() = State {
            steps: Some(Box::new(steps.into_iter())),
            reads: Vec::new(),
        };
    }

    /// When each read since [`set`](Self::set) was made, on Tokio's clock.
    pub(crate) fn reads(&self) -> Vec<Instant> {
        self.0.locked().reads.clone()
    }

    /// The error the next read fails with, if the script has one for it.
    pub(super) fn next_error(&self) -> Option<io::Error> {
        let mut state = self.0.locked();
        let state = &mut *state;
        let steps = state.steps.as_mut()?;
        assert!(state.reads.len() < MOST_READS, "nothing ends this loop");
        state.reads.push(Instant::now());
        steps.next()?.map(io::Error::from_raw_os_error)
    }
}

/// Error numbers of this platform, by class (udp_receive_errors.rs).
pub(crate) mod numbers {
    #[cfg(windows)]
    use windows_sys::Win32::Networking::WinSock as ws;

    /// About one datagram.
    #[cfg(unix)]
    pub(crate) const ONE_DATAGRAM_ALL: &[i32] = &[
        libc::ECONNREFUSED,
        libc::ECONNRESET,
        libc::EHOSTUNREACH,
        libc::ENETUNREACH,
        libc::EMSGSIZE,
    ];
    #[cfg(windows)]
    pub(crate) const ONE_DATAGRAM_ALL: &[i32] = &[
        ws::WSAECONNRESET,
        ws::WSAENETRESET,
        ws::WSAEHOSTUNREACH,
        ws::WSAENETUNREACH,
        ws::WSAEMSGSIZE,
    ];

    /// Passing: the ones the rule names, and one it doesn't list.
    #[cfg(unix)]
    pub(crate) const PASSING_ALL: &[i32] =
        &[libc::ENOBUFS, libc::ENOMEM, libc::ENETDOWN, libc::EPROTO];
    #[cfg(windows)]
    pub(crate) const PASSING_ALL: &[i32] = &[ws::WSAENOBUFS, ws::WSAENETDOWN, ws::WSAECONNREFUSED];

    /// The socket is unusable.
    #[cfg(unix)]
    pub(crate) const UNUSABLE_ALL: &[i32] = &[
        libc::EBADF,
        libc::ENOTSOCK,
        libc::EFAULT,
        libc::EINVAL,
        libc::ENOTCONN,
        libc::EOPNOTSUPP,
    ];
    #[cfg(windows)]
    pub(crate) const UNUSABLE_ALL: &[i32] = &[
        ws::WSAENOTSOCK,
        ws::WSAEFAULT,
        ws::WSAEINVAL,
        ws::WSAENOTCONN,
        ws::WSAEOPNOTSUPP,
        ws::WSANOTINITIALISED,
        ws::WSA_OPERATION_ABORTED,
    ];

    /// One of each: a report of an earlier datagram's closed port, a
    /// shortage of buffers, and a descriptor that is no socket.
    pub(crate) const ONE_DATAGRAM: i32 = ONE_DATAGRAM_ALL[0];
    pub(crate) const PASSING: i32 = PASSING_ALL[0];
    pub(crate) const UNUSABLE: i32 = UNUSABLE_ALL[1];
}
