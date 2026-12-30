//! What calls cost at the most, and what they can't put off (#3232).

use bacnet_client::client::ClientOptions;

use super::super::test_lab::Place;
use super::*;

const SECOND: Duration = Duration::from_secs(1);

const INCREMENT: PropertyIdentifier = PropertyIdentifier::COV_INCREMENT;

/// Requests that are sent once and wait for 3 s.
fn once() -> RequestSettings {
    let requests = RequestSettings::new().with_apdu_timeout(3 * SECOND);
    requests.with_apdu_retries(0)
}

/// A device with `inputs` analog points, and a hub that watches all of them.
async fn holding(
    inputs: u32,
    options: WatchOptions,
    has: impl FnOnce(&Lab),
) -> (Lab, Watch, WatchControl) {
    let client = ClientOptions::default();
    let lab = Lab::start_holding((inputs, Place::Local), options, client, once()).await;
    has(&lab);
    let points = (1..=inputs).map(|input| object(ai(input)));
    let mut watch = lab.hub.stream(points).unwrap();
    let control = watch.control();
    // Long enough for starts that lose requests too.
    tokio::time::sleep(20 * MINUTE).await;
    latest(&mut watch).await;
    (lab, watch, control)
}

/// Whether the hub doesn't know the increment of AI `input`.
fn is_unmeasured(lab: &Lab, input: u32) -> bool {
    let lease = lab.hub.watch(object(ai(input))).unwrap();
    let state = lease.shared.lock();
    state.reference.is_unmeasured()
}

/// The device ignores each read that asks for an increment. However many
/// points it has, a call costs as much and each has its one update by the
/// second poll, which goes at its instant. For an hour no call costs anything.
async fn an_ignored_increment_costs_the_same(inputs: u32) {
    let ignores = |lab: &Lab| lab.silent(|silent| silent.every = Some(INCREMENT));
    let (lab, mut watch, control) = holding(inputs, only_subscribes(), ignores).await;
    let from = Instant::now();
    control.read_again().unwrap();
    // The poll ends as four asks went unanswered, one after another.
    tokio::time::sleep(2 * POLL - SECOND).await;
    let mut all = updates(&mut watch).await;
    assert_eq!(all.len(), 2, "{all:?}");
    tokio::time::sleep(2 * SECOND).await;
    all.append(&mut updates(&mut watch).await);
    assert!(all.iter().all(is_check), "{all:?}");
    all.sort_by_key(|update| update.point.object.instance_number());
    let read: Vec<_> = all.iter().map(|update| update.point.clone()).collect();
    let points: Vec<_> = (1..=inputs).map(|input| object(ai(input))).collect();
    assert_eq!(read, points, "each once");
    assert_eq!(lab.lost(from).len(), 5);
    for (wait, lost) in [(MINUTE, false), (57 * MINUTE, false), (2 * MINUTE, true)] {
        tokio::time::sleep(wait).await;
        updates(&mut watch).await;
        let from = Instant::now();
        control.read_again().unwrap();
        settle().await;
        assert_eq!(lab.lost(from).len(), usize::from(lost), "after {wait:?}");
    }
    drop((watch, control));
    lab.stop().await;
}

const INPUTS: [u32; 3] = [5, 20, 50];

by_case!(an_ignored_increment_costs_the_same in INPUTS: of_5, of_20, of_50);

/// Where the hub makes checks each start asked for the increment, and found it
/// unanswered: no call asks again.
#[tokio::test(start_paused = true)]
async fn what_the_start_found_unanswered_is_not_asked_for() {
    let options = WatchOptions {
        check_every: Some(60 * MINUTE),
        ..only_subscribes()
    };
    let ignores = |lab: &Lab| lab.silent(|silent| silent.every = Some(INCREMENT));
    let (lab, mut watch, control) = holding(5, options, ignores).await;
    let from = Instant::now();
    control.read_again().unwrap();
    assert_eq!(updates(&mut watch).await.len(), 5, "at once");
    assert_eq!((lab.sent(RPM, from), lab.lost(from).len()), (1, 0));
    drop((watch, control));
    lab.stop().await;
}

/// One object alone ignores it: the others' increments are read by the same
/// call.
#[tokio::test(start_paused = true)]
async fn one_object_takes_the_increment_from_no_other() {
    let ignores = |lab: &Lab| lab.silent(|silent| silent.property = Some((ai(2), INCREMENT)));
    let (lab, mut watch, control) = holding(5, only_subscribes(), ignores).await;
    control.read_again().unwrap();
    tokio::time::sleep(POLL).await;
    assert_eq!(updates(&mut watch).await.len(), 5);
    let unmeasured: Vec<u32> = (1..=5)
        .filter(|input| is_unmeasured(&lab, *input))
        .collect();
    assert_eq!(unmeasured, [2]);
    drop((watch, control));
    lab.stop().await;
}

/// A refused increment comes in the one answer with the values: each call is
/// one request, with no timeout and no wait.
#[tokio::test(start_paused = true)]
async fn a_refused_increment_costs_no_timeout() {
    let refuses =
        |lab: &Lab| *lab.quirks.alter_rpm.lock().unwrap() = Some(|all| refuse(all, INCREMENT));
    let (lab, mut watch, control) = holding(5, only_subscribes(), refuses).await;
    for _ in 0..3 {
        let from = Instant::now();
        control.read_again().unwrap();
        let all = updates(&mut watch).await;
        assert!(all.len() == 5 && all.iter().all(is_check), "{all:?}");
        tokio::time::sleep(MINUTE).await;
        assert_eq!((lab.sent(RPM, from), lab.sent(RP, from)), (1, 0));
    }
    assert!(is_unmeasured(&lab, 1));
    drop((watch, control));
    lab.stop().await;
}

/// Where the device of [`calls_without_a_pause`] is.
const PLACES: [u8; 2] = [NEAR, 1];

/// A call each second to a device that takes longer to answer, so that one
/// always waits as a poll ends. A point that alone goes unanswered is asked in
/// the gaps all the same, and the others are polled between two such asks.
async fn calls_without_a_pause(device: u8) {
    let options = WatchOptions {
        poll_backoff: Backoff::fixed(20 * MINUTE),
        ..only_subscribes()
    };
    let site = Site::start_with(&[device], options, once(), RequestLimits::new(0)).await;
    let points: Vec<_> = (1..=5).map(|n| test_site::point(device, n)).collect();
    let mut watch = site.hub.stream(points.clone()).unwrap();
    let control = watch.control();
    tokio::time::sleep(30 * SECOND).await;
    site.device(device, |one| one.loses.objects = vec![ai(1)]);
    control.read_again().unwrap();
    tokio::time::sleep(3 * MINUTE).await;
    updates(&mut watch).await;
    site.device(device, |one| one.late = Duration::from_millis(1500));
    let from = Instant::now();
    let mut read = from;
    while from.elapsed() < 5 * MINUTE {
        control.read_again().unwrap();
        tokio::time::sleep(SECOND).await;
        if updates(&mut watch)
            .await
            .iter()
            .any(|u| u.point == points[4])
        {
            read = Instant::now();
        }
        // One ask of 3 s, the poll, and what a call and a look may be late.
        assert!(read.elapsed() <= 6 * SECOND, "at {:?}", from.elapsed());
    }
    let asks = site.sent(from).iter().filter(|sent| sent.lost).count();
    // The longest round is that behind a router. An ask is out for 3 s, the
    // path is the others' for three times that, and then a poll that is out,
    // of 1.5 s, and the next with the call it waits for, of 2.5 s, may go
    // before the next ask: 16 s.
    let rounds = usize::try_from(from.elapsed().as_secs() / 16).unwrap();
    assert!(asks >= rounds, "asked {asks} times, not {rounds}");
    site.device(device, |one| one.loses.objects.clear());
    let from = Instant::now();
    let mut back = false;
    while !back {
        control.read_again().unwrap();
        tokio::time::sleep(SECOND).await;
        let all = updates(&mut watch).await;
        back = all.iter().any(|u| u.point == points[0] && is_check(u));
        assert!(back || from.elapsed() <= 15 * SECOND, "still not read");
    }
    drop((watch, control));
    site.stop().await;
}

by_case!(calls_without_a_pause in PLACES: on_the_local_network, behind_a_router);

/// A read disagreed, and calls come each second for `calls` seconds. The read
/// that confirms the silence is due a poll interval after the first, whatever
/// calls come: the first poll at that instant or after it is that read, and
/// the polls run on from the last call. When it is found then.
async fn found_after(calls: u32) -> Duration {
    let lab = Lab::start(only_subscribes()).await;
    increment(&lab, 1.0).await;
    let (mut watch, control) = watching(&lab, &[ai(1)]).await;
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    let from = Instant::now();
    let calling = async {
        for second in 0..=calls {
            tokio::time::sleep_until(from + SECOND * second).await;
            control.read_again().unwrap();
        }
    };
    let found = async {
        until(&mut watch, |update| update.silences == 1).await;
        from.elapsed()
    };
    let ((), found) = tokio::join!(calling, found);
    drop((watch, control));
    lab.stop().await;
    found
}

#[tokio::test(start_paused = true)]
async fn calls_put_the_confirming_read_off_by_one_poll_at_most() {
    // They go on across the instant it is due at, and end a second before it.
    for (calls, due) in [(30, POLL), (9, 9 * SECOND + POLL)] {
        let after = found_after(calls).await;
        assert!(after >= due && after <= due + SECOND, "{calls}: {after:?}");
        assert!(after <= 2 * POLL);
    }
}

/// One call to a silent device is one probe, however long that is silent.
#[tokio::test(start_paused = true)]
async fn one_call_to_a_silent_device_is_one_probe() {
    let options = WatchOptions {
        poll_backoff: Backoff::fixed(20 * MINUTE),
        ..only_subscribes()
    };
    let lab = Lab::start(options).await;
    let (mut watch, control) = watching(&lab, &[ai(1), nc(1)]).await;
    lab.off_the_link(true);
    until(&mut watch, |u| !is_reached(u)).await;
    tokio::time::sleep(2 * MINUTE).await;
    let from = Instant::now();
    control.read_again().unwrap();
    tokio::time::sleep(5 * MINUTE).await;
    assert_eq!((lab.sent(RP, from), lab.sent(RPM, from)), (1, 0));
    lab.off_the_link(false);
    drop((watch, control));
    lab.stop().await;
}

/// The client's own link refuses the ask of a point silent alone. The point has
/// no update of that, so the call waits for the next gap.
#[tokio::test(start_paused = true)]
async fn an_ask_that_never_left_goes_again() {
    let options = WatchOptions {
        poll_backoff: Backoff::fixed(20 * MINUTE),
        ..only_subscribes()
    };
    let lab = Lab::start(options).await;
    let (mut watch, control) = watching(&lab, &[ai(1), nc(1)]).await;
    lab.silent(|silent| silent.objects = vec![ai(1)]);
    control.read_again().unwrap();
    until(&mut watch, |u| u.check_failures == 1).await;
    lab.silent(|silent| silent.objects.clear());
    tokio::time::sleep(MINUTE).await;
    latest(&mut watch).await;
    lab.quirks.unsent_reads.store(true, Ordering::Relaxed);
    let from = Instant::now();
    control.read_again_of([&object(ai(1))]).unwrap();
    tokio::time::sleep(3 * POLL).await;
    assert!(!updates(&mut watch).await.iter().any(is_ai1_checked));
    lab.quirks.unsent_reads.store(false, Ordering::Relaxed);
    let back = until(&mut watch, is_ai1_checked).await;
    assert_eq!(back.state, State::Subscribed);
    assert!(from.elapsed() <= 6 * POLL, "{:?}", from.elapsed());
    drop((watch, control));
    lab.stop().await;
}

/// When the hub probes a device that is away, and when it sends the cancels of
/// the points dropped meanwhile, in seconds after that. Each request goes
/// `tries` times and waits for `timeout` seconds, the waits between the probes
/// are of `longest` at the most, and a call comes at each second of `calls`.
async fn away(
    (timeout, tries): (u32, u8),
    longest: Duration,
    calls: impl IntoIterator<Item = u32>,
) -> [Vec<u64>; 2] {
    let options = WatchOptions {
        poll_backoff: Backoff {
            first: POLL,
            longest,
        },
        ..only_subscribes()
    };
    let requests = RequestSettings::new()
        .with_apdu_timeout(timeout * SECOND)
        .with_apdu_retries(tries - 1);
    let lab = Lab::start_holding(
        (8, Place::Local),
        options,
        ClientOptions::default(),
        requests,
    );
    let lab = lab.await;
    let mut leases: Vec<_> = (1..=8)
        .map(|n| lab.hub.watch(object(ai(n))).unwrap())
        .collect();
    let watch = lab.hub.stream([object(ai(1))]).unwrap();
    let control = watch.control();
    tokio::time::sleep(5 * SECOND).await;
    lab.off_the_link(true);
    control.read_again().unwrap();
    // With waits of up to an hour, the next is on for some minutes.
    tokio::time::sleep(200 * SECOND).await;
    leases.truncate(4);
    tokio::time::sleep(SECOND).await;
    let from = Instant::now();
    for second in calls {
        tokio::time::sleep_until(from + second * SECOND).await;
        control.read_again().unwrap();
    }
    tokio::time::sleep_until(from + 120 * MINUTE).await;
    let sent = [RP, SUBSCRIBE_COV].map(|service| {
        let sent = lab.sent_at(service).into_iter();
        let after = sent
            .filter(|at| *at >= from)
            .map(|at| (at - from).as_secs());
        let mut last = None;
        // The first time each went, not those it was sent again.
        let first = |at: &u64| {
            last.replace(*at)
                .is_none_or(|last| *at > last + u64::from(timeout))
        };
        after.filter(first).collect()
    });
    lab.off_the_link(false);
    drop((watch, control, leases));
    lab.stop().await;
    sent
}

/// Each call is a probe, though cancels are queued, and neither the hub's own
/// probes nor its cancels go at other times for it.
#[tokio::test(start_paused = true)]
async fn calls_leave_the_wait_of_a_silent_device_with_cancels_queued() {
    let longest = 60 * MINUTE;
    let [own, cancels] = away((3, 1), longest, []).await;
    assert!(own.len() >= 2 && cancels.len() >= 2, "{own:?} {cancels:?}");
    let calls = (0..8).map(|call| 11 * call);
    let [mut probes, beside] = away((3, 1), longest, calls.clone()).await;
    assert_eq!(beside, cancels);
    probes.retain(|at| !calls.clone().any(|call| u64::from(call) == *at));
    assert_eq!(probes, own);
}

/// The hub's own wait ends while the probe for a call is out, before a probe of
/// its own and before a cancel. That probe is of 3 s, and no cancel goes sooner
/// or later by more than it.
#[tokio::test(start_paused = true)]
async fn one_call_as_the_wait_ends_puts_off_no_cancel() {
    let longest = 60 * MINUTE;
    let [own, cancels] = away((3, 1), longest, []).await;
    // A second before each of the hub's own turns.
    let mut turns = [own, cancels.clone()].concat();
    turns.sort_unstable();
    assert!(turns.len() >= 4, "{turns:?}");
    for turn in &turns[..4] {
        let call = u32::try_from(turn - 1).unwrap();
        let [_, went] = away((3, 1), longest, [call]).await;
        assert_eq!(went.len(), cancels.len(), "{call}: {went:?}");
        let mut pairs = went.iter().zip(&cancels);
        assert!(
            pairs.all(|(went, own)| went.abs_diff(*own) <= 3),
            "{call}: {went:?}, not {cancels:?}"
        );
    }
}

/// The timeout of a request in seconds, and how often it goes: sent once, and
/// by the client's defaults.
const REQUESTS: [(u32, u8); 2] = [(3, 1), (6, 4)];

/// A call each second, with no pause: as many cancels go as without. Two turns
/// of the hub's own take it from one cancel to the next, a probe's and a
/// cancel's. At the first the probe for a call may be out, which is longer than
/// the hub's own by one probe at the most, as some go once and others with
/// every attempt. At the second it may put the cancel off by one more.
async fn calls_that_never_pause_leave_the_cancels(requests: (u32, u8)) {
    // While calls come: a renewal goes much later.
    let calls = 0..1200;
    let [_, mut own] = away(requests, MINUTE, []).await;
    let [_, mut went] = away(requests, MINUTE, calls.clone()).await;
    for all in [&mut own, &mut went] {
        all.retain(|at| *at < u64::from(calls.end));
    }
    assert_eq!(own.len(), 4, "one for each point: {own:?}");
    assert_eq!(went.len(), own.len(), "{went:?}, not {own:?}");
    let two_probes = 2 * u64::from(requests.0) * u64::from(requests.1);
    let apart = |all: &[u64]| -> Vec<u64> {
        let since = std::iter::once(&0).chain(all);
        all.iter().zip(since).map(|(at, last)| at - last).collect()
    };
    let mut pairs = std::iter::zip(apart(&went), apart(&own));
    assert!(
        pairs.all(|(went, own)| went <= own + two_probes),
        "{went:?}, not {own:?}"
    );
}

by_case!(calls_that_never_pause_leave_the_cancels in REQUESTS: sent_once, by_default);
