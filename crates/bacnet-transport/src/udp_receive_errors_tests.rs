//! The classes, and the pause, the limit and the end of a run, one socket's
//! errors at a time (#3161). What the transports do with them is in
//! udp_receive_errors_link_tests.rs and bip/receive_error_tests.rs.

use super::*;
use crate::log_capture::LogCapture;
use crate::udp_metadata::read_script::numbers;
use crate::warn_throttle::WARNING_INTERVAL;
use ErrorClass::{OneDatagram, Passing, Unusable};
use tracing::Level;

/// Each Winsock number the rule names, and some it doesn't, has its class on
/// every host. The numbers are written out here a second time, so that a
/// slip in the table shows wherever the tests run.
#[test]
fn each_windows_error_number_has_its_class() {
    let table = ErrorNumbers::WINDOWS;
    let expected = [
        ("WSAECONNRESET", 10054, OneDatagram),
        ("WSAENETRESET", 10052, OneDatagram),
        ("WSAEHOSTUNREACH", 10065, OneDatagram),
        ("WSAENETUNREACH", 10051, OneDatagram),
        ("WSAEMSGSIZE", 10040, OneDatagram),
        ("WSAENOBUFS", 10055, Passing),
        ("WSAENETDOWN", 10050, Passing),
        ("WSAECONNREFUSED", 10061, Passing),
        ("WSAEHOSTDOWN", 10064, Passing),
        ("WSAEINTR", 10004, Passing),
        ("WSA_NOT_ENOUGH_MEMORY", 8, Passing),
        ("WSAENOTSOCK", 10038, Unusable),
        ("WSAEFAULT", 10014, Unusable),
        ("WSAEINVAL", 10022, Unusable),
        ("WSAENOTCONN", 10057, Unusable),
        ("WSAEOPNOTSUPP", 10045, Unusable),
        ("WSANOTINITIALISED", 10093, Unusable),
        ("WSA_OPERATION_ABORTED", 995, Unusable),
    ];
    classes_are(&table, &expected);
}

/// Each number the rule names for the Unixes, under this one's own value for
/// it, and some it doesn't name.
#[cfg(unix)]
#[test]
fn each_unix_error_number_has_its_class() {
    let expected = [
        ("ECONNREFUSED", libc::ECONNREFUSED, OneDatagram),
        ("ECONNRESET", libc::ECONNRESET, OneDatagram),
        ("EHOSTUNREACH", libc::EHOSTUNREACH, OneDatagram),
        ("ENETUNREACH", libc::ENETUNREACH, OneDatagram),
        ("EMSGSIZE", libc::EMSGSIZE, OneDatagram),
        ("ENOBUFS", libc::ENOBUFS, Passing),
        ("ENOMEM", libc::ENOMEM, Passing),
        ("ENETDOWN", libc::ENETDOWN, Passing),
        ("EHOSTDOWN", libc::EHOSTDOWN, Passing),
        ("EPROTO", libc::EPROTO, Passing),
        ("EACCES", libc::EACCES, Passing),
        ("EBADF", libc::EBADF, Unusable),
        ("ENOTSOCK", libc::ENOTSOCK, Unusable),
        ("EFAULT", libc::EFAULT, Unusable),
        ("EINVAL", libc::EINVAL, Unusable),
        ("ENOTCONN", libc::ENOTCONN, Unusable),
        ("EOPNOTSUPP", libc::EOPNOTSUPP, Unusable),
    ];
    classes_are(&ErrorNumbers::HOST, &expected);
}

/// Every number in `expected` has its class in `table`, `table` lists no
/// other, and an error with no number is passing.
#[track_caller]
fn classes_are(table: &ErrorNumbers, expected: &[(&str, i32, ErrorClass)]) {
    for (name, number, class) in expected {
        assert_eq!(table.class(Some(*number)), *class, "{name}");
    }
    for (listed, class) in [
        (table.one_datagram, OneDatagram),
        (table.unusable, Unusable),
    ] {
        let named = expected.iter().filter(|(_, _, c)| *c == class).count();
        assert_eq!(listed.len(), named, "{class:?} lists a number not named");
    }
    assert_eq!(table.class(None), Passing);
}

/// The numbers the transports' tests use for each class are in it here.
#[test]
fn this_platforms_numbers_are_classed_by_its_table() {
    let class = |number: &i32| ErrorNumbers::HOST.class(Some(*number));
    assert!(
        numbers::ONE_DATAGRAM_ALL
            .iter()
            .all(|n| class(n) == OneDatagram)
    );
    assert!(numbers::PASSING_ALL.iter().all(|n| class(n) == Passing));
    assert!(numbers::UNUSABLE_ALL.iter().all(|n| class(n) == Unusable));
}

/// A read took a datagram off the socket when the transport refused what it
/// read, and on Windows when the system says it was cut short. A Unix says
/// `EMSGSIZE` about one sent earlier.
#[test]
fn a_datagram_refused_or_cut_short_was_read() {
    let numbered = io::Error::from_raw_os_error;
    for table in [&ErrorNumbers::WINDOWS, &ErrorNumbers::HOST] {
        assert!(table.took_datagram(&crate::udp_metadata::invalid_metadata("?")));
        assert!(!table.took_datagram(&io::Error::other("?")));
    }
    assert!(ErrorNumbers::WINDOWS.took_datagram(&numbered(10040)));
    assert!(!ErrorNumbers::WINDOWS.took_datagram(&numbered(10054)));
    #[cfg(unix)]
    assert!(!ErrorNumbers::HOST.took_datagram(&numbered(libc::EMSGSIZE)));
}

const TEST_SOCKET: ReadSocket = ReadSocket {
    name: "test",
    place: 0,
};

/// One socket's errors, and the transport's count of them.
#[derive(Default)]
struct Socket {
    errors: ReadErrors,
    count: ReadErrorCount,
}

impl Socket {
    fn failed(&mut self, error: &io::Error) -> AfterError {
        self.errors.failed(error, TEST_SOCKET, &self.count)
    }

    /// A read fails with `number`.
    fn fails(&mut self, number: i32) -> AfterError {
        self.failed(&io::Error::from_raw_os_error(number))
    }

    /// Whether a run of passing errors goes on after one more, `number`. A
    /// run that nothing ends fails the test.
    fn run_goes_on(&mut self, number: i32) -> bool {
        assert!(self.counted() < 1_000, "nothing ends this run");
        self.fails(number) == AfterError::ReadOn
    }

    fn counted(&self) -> u64 {
        self.count.count.load(Ordering::Relaxed)
    }

    /// Wait out the pause, and return how long it took.
    async fn pause(&mut self) -> Duration {
        let before = Instant::now();
        self.errors.pause().await;
        before.elapsed()
    }

    /// Fail with a passing error at once after every pause, until the socket
    /// closes, and return how long that took.
    async fn fails_until_closed(&mut self) -> Duration {
        let before = Instant::now();
        while self.run_goes_on(numbers::PASSING) {
            self.pause().await;
        }
        before.elapsed()
    }
}

/// Advance a paused clock.
async fn wait(time: Duration) {
    tokio::time::advance(time).await;
}

const MS: Duration = Duration::from_millis(1);

#[tokio::test(start_paused = true)]
async fn a_passing_error_pauses_the_socket_once() {
    let mut socket = Socket::default();
    assert!(!socket.errors.pausing());
    assert_eq!(socket.fails(numbers::PASSING), AfterError::ReadOn);
    assert!(socket.errors.pausing());
    assert_eq!(socket.pause().await, PAUSE);
    assert!(!socket.errors.pausing(), "the socket is read again");
    assert_eq!(socket.pause().await, Duration::ZERO, "nothing left to wait");
    assert_eq!(socket.counted(), 1);
}

/// A read dropped in the middle of the pause, as when another socket's
/// datagram comes first, doesn't begin the pause again.
#[tokio::test(start_paused = true)]
async fn a_pause_cut_off_goes_on_where_it_was() {
    let mut socket = Socket::default();
    socket.fails(numbers::PASSING);
    let cut_off = tokio::time::timeout(PAUSE / 2, socket.errors.pause()).await;
    assert!(cut_off.is_err());
    assert!(socket.errors.pausing());
    assert_eq!(socket.pause().await, PAUSE / 2);
}

/// A read that doesn't wait is refused during the pause and let through
/// after it, with no other read in between.
#[tokio::test(start_paused = true)]
async fn a_read_that_does_not_wait_is_refused_during_the_pause() {
    let mut socket = Socket::default();
    assert!(socket.errors.may_read(), "a socket without errors");
    socket.fails(numbers::PASSING);
    assert!(!socket.errors.may_read());
    wait(PAUSE - MS).await;
    assert!(!socket.errors.may_read());
    wait(MS).await;
    assert!(socket.errors.may_read());
    assert!(!socket.errors.pausing());
}

#[tokio::test(start_paused = true)]
async fn a_run_of_passing_errors_closes_the_socket_after_ten_seconds() {
    let mut socket = Socket::default();
    assert_eq!(socket.fails_until_closed().await, LONGEST_RUN);
    assert_eq!(socket.counted(), 101, "one every 100 ms, and the first");
    assert_eq!((PAUSE, LONGEST_RUN), (MS * 100, MS * 10_000));
}

/// The limit is on one run, over every passing number.
#[tokio::test(start_paused = true)]
async fn different_passing_errors_make_one_run() {
    let mut socket = Socket::default();
    let before = Instant::now();
    let mut numbers = numbers::PASSING_ALL.iter().cycle();
    while socket.run_goes_on(*numbers.next().unwrap()) {
        socket.pause().await;
    }
    assert_eq!(before.elapsed(), LONGEST_RUN);
}

#[tokio::test(start_paused = true)]
async fn a_datagram_ends_a_run() {
    let mut socket = Socket::default();
    for _ in 0..99 {
        assert_eq!(socket.fails(numbers::PASSING), AfterError::ReadOn);
        socket.pause().await;
    }
    socket.errors.datagram_read();
    assert!(!socket.errors.pausing());
    assert_eq!(socket.fails_until_closed().await, LONGEST_RUN);
}

/// A read that waits longer than a second without an error ends the run,
/// and one that waits a second does not. The pause isn't part of the wait.
#[tokio::test(start_paused = true)]
async fn a_read_that_waits_over_a_second_ends_a_run() {
    for (quiet, goes_on) in [(QUIET, true), (QUIET + MS, false)] {
        let mut socket = Socket::default();
        let before = Instant::now();
        for _ in 0..90 {
            assert_eq!(socket.fails(numbers::PASSING), AfterError::ReadOn);
            socket.pause().await;
        }
        wait(quiet).await;
        let first = before.elapsed();
        assert!(first < LONGEST_RUN + QUIET);
        let closed_after = first + socket.fails_until_closed().await;
        if goes_on {
            assert_eq!(closed_after, LONGEST_RUN);
        } else {
            assert_eq!(closed_after, first + LONGEST_RUN);
        }
    }
}

/// The wait is counted from the first read after the pause, not from the
/// pause's end: a loop kept from reading in between waited for nothing.
#[tokio::test(start_paused = true)]
async fn the_wait_begins_with_the_read() {
    let mut socket = Socket::default();
    let before = Instant::now();
    socket.fails(numbers::PASSING);
    wait(PAUSE + QUIET * 3).await;
    socket.pause().await;
    socket.fails_until_closed().await;
    assert_eq!(before.elapsed(), LONGEST_RUN, "one run");
}

/// An error about one datagram, which another station can cause, has no
/// pause and no limit, and leaves a run as it is: it neither ends the run nor
/// keeps a socket that recovered in it.
#[tokio::test(start_paused = true)]
async fn an_error_about_one_datagram_leaves_a_run_as_it_is() {
    let mut socket = Socket::default();
    let before = Instant::now();
    for _ in 0..10_000 {
        for number in numbers::ONE_DATAGRAM_ALL {
            assert_eq!(socket.fails(*number), AfterError::ReadOn);
            assert!(!socket.errors.pausing());
        }
    }
    assert_eq!(before.elapsed(), Duration::ZERO);
    let read = 10_000 * numbers::ONE_DATAGRAM_ALL.len() as u64;
    assert_eq!(socket.counted(), read);

    // Among passing errors, they don't end the run.
    let mut socket = Socket::default();
    while socket.run_goes_on(numbers::PASSING) {
        socket.pause().await;
        assert_eq!(socket.fails(numbers::ONE_DATAGRAM), AfterError::ReadOn);
        assert!(!socket.errors.pausing());
    }
    assert_eq!(before.elapsed(), LONGEST_RUN);

    // Nor do they join two passing errors far apart into one run.
    let mut socket = Socket::default();
    for _ in 0..2 {
        assert_eq!(socket.fails(numbers::PASSING), AfterError::ReadOn);
        socket.pause().await;
        for _ in 0..24 {
            wait(QUIET / 2).await;
            assert_eq!(socket.fails(numbers::ONE_DATAGRAM), AfterError::ReadOn);
        }
    }
}

/// A datagram that is refused, or on Windows cut short by the system, was
/// read, so it ends a run as any datagram does, there is no pause after it,
/// and it is no warning.
#[tokio::test(start_paused = true)]
async fn a_dropped_datagram_is_counted_and_ends_a_run() {
    let (log, _guard) = LogCapture::start();
    let refused = crate::udp_metadata::invalid_metadata("truncated");
    let cut_short = cfg!(windows).then(|| io::Error::from_raw_os_error(10040));
    for dropped in [Some(refused), cut_short].into_iter().flatten() {
        let mut socket = Socket::default();
        socket.fails(numbers::PASSING);
        assert_eq!(socket.failed(&dropped), AfterError::ReadOn);
        assert!(!socket.errors.pausing());
        assert_eq!(socket.counted(), 2);
        assert!(costs_one_datagram(&dropped));
        let logged = log.matching("Dropping a UDP datagram");
        assert_eq!(logged.last().unwrap().level, Level::DEBUG);
        assert!(log.matching("about one datagram").is_empty());
    }
}

/// An interrupted read isn't counted and leaves a run as it is (#3166).
#[tokio::test(start_paused = true)]
async fn an_interrupted_read_leaves_a_run_as_it_is() {
    let mut socket = Socket::default();
    let interrupted = io::Error::from(io::ErrorKind::Interrupted);
    assert_eq!(socket.failed(&interrupted), AfterError::ReadOn);
    assert!(!socket.errors.pausing());
    socket.fails(numbers::PASSING);
    assert_eq!(socket.failed(&interrupted), AfterError::ReadOn);
    assert!(socket.errors.pausing(), "the pause still stands");
    assert_eq!(socket.counted(), 1);
    assert!(costs_one_datagram(&interrupted));
}

#[tokio::test(start_paused = true)]
async fn an_error_of_an_unusable_socket_closes_it_at_once() {
    for number in numbers::UNUSABLE_ALL {
        let mut socket = Socket::default();
        assert_eq!(socket.fails(*number), AfterError::Close, "{number}");
        assert_eq!(socket.counted(), 1);
        assert!(!costs_one_datagram(&io::Error::from_raw_os_error(*number)));
    }
}

/// An error with no number that isn't the transport's own refusal is one
/// nobody listed.
#[tokio::test(start_paused = true)]
async fn an_error_with_no_number_is_passing() {
    let mut socket = Socket::default();
    assert_eq!(socket.failed(&io::Error::other("?")), AfterError::ReadOn);
    assert!(socket.errors.pausing());
}

/// Both classes that read on warn at most once per interval, with the number
/// since the last warning, and apart from each other: a flood of the first,
/// which another station can send, doesn't hide the second.
#[tokio::test(start_paused = true)]
async fn the_warnings_go_out_at_most_once_per_interval_and_class() {
    let (log, _guard) = LogCapture::start();
    let mut socket = Socket::default();
    let (about_one, passing) = (
        "UDP receive error about one datagram",
        "UDP receive error; reading on",
    );
    for _ in 0..1_000 {
        socket.fails(numbers::ONE_DATAGRAM);
    }
    socket.fails(numbers::PASSING);
    socket.fails(numbers::PASSING);
    let warned = |message| {
        let events = log.matching(message);
        let warnings = events.iter().filter(|e| e.level == Level::WARN);
        warnings
            .map(|e| e.fields["occurrences"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(warned(about_one), ["1"]);
    assert_eq!(warned(passing), ["1"]);
    assert_eq!(log.matching(about_one).len(), 1_000, "the rest at debug");

    socket.pause().await;
    wait(WARNING_INTERVAL).await;
    socket.fails(numbers::ONE_DATAGRAM);
    socket.fails(numbers::PASSING);
    assert_eq!(warned(about_one), ["1", "1000"]);
    assert_eq!(warned(passing), ["1", "2"]);
}

/// Each of a transport's sockets warns for itself: what one reports holds
/// back no other's warning.
#[tokio::test(start_paused = true)]
async fn each_socket_warns_for_itself() {
    let (log, _guard) = LogCapture::start();
    let count = ReadErrorCount::default();
    for number in [numbers::ONE_DATAGRAM, numbers::PASSING] {
        let error = io::Error::from_raw_os_error(number);
        for place in 0..MOST_SOCKETS {
            for _ in 0..2 {
                let socket = ReadSocket { name: "one", place };
                ReadErrors::default().failed(&error, socket, &count);
            }
        }
    }
    let logged = log.matching("UDP receive error");
    let warned = logged.iter().filter(|e| e.level == Level::WARN).count();
    assert_eq!((warned, logged.len()), (2 * MOST_SOCKETS, 4 * MOST_SOCKETS));
}
