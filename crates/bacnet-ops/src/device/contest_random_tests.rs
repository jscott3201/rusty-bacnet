//! Claims, bursts of announcements, stations that become other devices, lost
//! requests and answers, waits, new handles and writes in any order (#3268):
//! no write goes to a device while a claim that came since its placement
//! began hasn't been asked, nor once it announced itself as another. On the
//! handle tests' link, and to a network behind a router, where another
//! device's request may hold the path. Judged by an observer on the client's
//! link, which knows nothing of the client but its settings ([`Observer`]).
//! The seeds are fixed, so a failure repeats.

use std::collections::BTreeMap;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_encoding::apdu::{Apdu, decode_apdu};
use bacnet_encoding::npdu::decode_npdu;
use bacnet_server::server::BACnetServer;
use bacnet_services::read_property::ReadPropertyACK;
use bacnet_services::who_is::IAmRequest;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{ConfirmedServiceChoice, UnconfirmedServiceChoice};
use bacnet_types::primitives::ObjectIdentifier;
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep};

use super::contest_tests::{Lab, SETTINGS, write};
use super::routed_tests::Routed;
use super::test_bus::{Bus, Logged, N, mac, name_of, server, settle, stop};
use super::*;
use crate::client::RESOLVE_WAIT;

/// The seeds of the normal run. `CONTEST_SEEDS=0..5000` makes more by hand.
const SEEDS: Range<u64> = 0..60;

/// What a run does, one after the other.
const STEPS: usize = 24;

/// The station behind the router where nobody is, and that another request
/// goes to: no write does, nor a question.
const SILENT: u8 = 9;

/// What the observer makes of a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Seen {
    /// The client asks who N is.
    WhoIs,
    /// This station claims N.
    Claim(u8),
    /// This station announces itself as another device.
    Another(u8),
    /// One of a hundred other devices announces itself.
    Other,
    /// The client asks this station which device it is, or that is sent
    /// again.
    Question(u8),
    /// This station's answer, which arrived: it is N.
    IsN(u8),
    /// The client writes to this station, for the first time: one sent again
    /// is the same write.
    Write(u8),
}

/// The link's frames, as they were sent.
struct Observer {
    seen: Vec<(Instant, Seen)>,
    /// How long the client waits for an answer before it asks again.
    timeout: Duration,
}

impl Observer {
    fn new(log: &[Logged], (timeout, _): (u64, u8)) -> Self {
        let mut writes = Vec::new();
        let seen = log.iter().filter_map(|frame| {
            // Only the client's own lost frames show what it did.
            if frame.lost && frame.from[3] != 1 {
                return None;
            }
            let npdu = decode_npdu(frame.npdu.clone()).ok()?;
            if npdu.is_network_message() {
                return None;
            }
            // A station behind the router is the NPDU's.
            let from = npdu
                .source
                .map_or(frame.from[3], |from| from.mac_address[3]);
            let to = match npdu.destination {
                Some(to) => to.mac_address.get(3).copied(),
                None => frame.to.as_ref().map(|to| to[3]),
            };
            let what = match decode_apdu(npdu.payload).ok()? {
                Apdu::UnconfirmedRequest(request) => match request.service_choice {
                    UnconfirmedServiceChoice::WHO_IS => Seen::WhoIs,
                    UnconfirmedServiceChoice::I_AM => {
                        let i_am = IAmRequest::decode(&request.service_request).unwrap();
                        match i_am.object_identifier.instance_number() {
                            N => Seen::Claim(from),
                            _ if from < 100 => Seen::Another(from),
                            _ => Seen::Other,
                        }
                    }
                    _ => return None,
                },
                Apdu::ConfirmedRequest(request) => match request.service_choice {
                    ConfirmedServiceChoice::READ_PROPERTY if to? == SILENT => return None,
                    ConfirmedServiceChoice::READ_PROPERTY => Seen::Question(to?),
                    ConfirmedServiceChoice::WRITE_PROPERTY => {
                        let write = (to?, request.invoke_id);
                        let again = writes.contains(&write);
                        writes.push(write);
                        if again {
                            return None;
                        }
                        Seen::Write(to?)
                    }
                    _ => return None,
                },
                // The run's other reads ask who a station is: an object
                // identifier, tagged.
                Apdu::ComplexAck(ack) => {
                    let ack = ReadPropertyACK::decode(&ack.service_ack).ok()?;
                    let device = ObjectIdentifier::decode(&ack.property_value[1..]).ok()?;
                    match device.instance_number() == N {
                        true => Seen::IsN(from),
                        false => return None,
                    }
                }
                _ => return None,
            };
            Some((frame.at, what))
        });
        Self {
            seen: seen.collect(),
            timeout: Duration::from_secs(timeout),
        }
    }

    /// Where `what` was seen, among the frames `within`.
    fn places(&self, what: Seen, within: Range<usize>) -> impl DoubleEndedIterator<Item = usize> {
        within.filter(move |place| self.seen[*place].1 == what)
    }

    /// The time of the frame at `place`.
    fn time(&self, place: usize) -> Instant {
        self.seen[place].0
    }

    /// The claims of any station `within`, by their place and station.
    fn claims(&self, within: Range<usize>) -> impl Iterator<Item = (usize, u8)> {
        within.filter_map(|place| match self.seen[place].1 {
            Seen::Claim(station) => Some((place, station)),
            _ => None,
        })
    }

    /// The resolutions, each from its Who-Is until the next one's.
    fn resolutions(&self) -> Vec<Range<usize>> {
        let end = self.seen.len();
        let from: Vec<usize> = self.places(Seen::WhoIs, 0..end).collect();
        let until = from.iter().copied().skip(1).chain([end]);
        from.iter()
            .copied()
            .zip(until)
            .map(|(from, until)| from..until)
            .collect()
    }

    /// Each write that went out against the rule. One goes to no station
    /// whose last word is that it is another device, whatever the time. Nor
    /// does one go out when another station claimed N in the window of a
    /// placement before it, and hadn't been asked since that began, or said
    /// last that it is N. The window lasts the resolve wait after the last
    /// question to the station written to, at least. A claim in the instant
    /// of the write may have come after it, and one is taken back once that
    /// station announces itself as another device.
    ///
    /// The window is judged for a station that hasn't been another device
    /// yet. Once it was, each write there asks it, and a new handle does
    /// too, which starts a placement of its own when that isn't answered:
    /// the link doesn't tell whose question or Who-Is it carries.
    fn wrong_writes(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        let resolutions = self.resolutions();
        for (write, (sent, seen)) in self.seen.iter().enumerate() {
            let Seen::Write(to) = *seen else { continue };
            if let Some(other) = self.became_another(to, write) {
                wrong.push(format!(
                    "write to {to} at {:?}: it said at {:?} that it is another device",
                    self.after(*sent),
                    self.after(self.time(other)),
                ));
            }
            if self.was_another(to, 0..write) {
                continue;
            }
            for one in resolutions.iter().filter(|one| one.start < write) {
                let until = one.start..write.min(one.end);
                let asked = self.places(Seen::Question(to), until).next_back();
                let window = self.time(asked.unwrap_or(one.start)) + RESOLVE_WAIT;
                for (claim, other) in self.claims(one.start..write) {
                    let claimed = self.time(claim);
                    let taken_back = self.was_another(other, claim..write);
                    if other == to || taken_back || claimed >= window.min(*sent) {
                        continue;
                    }
                    let question = self.places(Seen::Question(other), one.start..write);
                    let is_n = |asked| self.places(Seen::IsN(other), asked..write).next();
                    let what = match question.last() {
                        None => "was never asked",
                        Some(asked) if is_n(asked).is_some() => "said that it is N",
                        Some(_) => continue,
                    };
                    wrong.push(format!(
                        "write to {to} at {:?}: {other} claimed N at {:?} and {what}",
                        self.after(*sent),
                        self.after(claimed),
                    ));
                }
            }
        }
        wrong
    }

    /// Whether station `n` announced itself as another device `within`.
    fn was_another(&self, n: u8, within: Range<usize>) -> bool {
        self.places(Seen::Another(n), within).next().is_some()
    }

    /// Where station `n` announced itself as another device, before the frame
    /// at `place`, if it neither claimed N since then nor said that it is N.
    fn became_another(&self, n: u8, place: usize) -> Option<usize> {
        let before = 0..place;
        let another = self
            .places(Seen::Another(n), before.clone())
            .rfind(|another| self.time(*another) < self.time(place))?;
        let since = |what| self.places(what, another..place).next().is_some();
        (!since(Seen::Claim(n)) && !since(Seen::IsN(n))).then_some(another)
    }

    /// Each Who-Is without a cause since the one before it: that found one
    /// device alone, whose place nothing contests. A burst in its window
    /// does, as a claim may have gone under in it, and a claim nobody asked
    /// does, in the window or, with a burst at any time that may have hidden
    /// an earlier one of that station, after it. A device that was another
    /// one may have been asked by a write alone, which places nothing.
    fn needless_questions(&self) -> Vec<String> {
        let mut needless = Vec::new();
        let mut resolutions = self.resolutions();
        resolutions.pop();
        for one in resolutions {
            let seen = |what| self.places(what, one.clone()).next().is_some();
            let is_question = |place: &usize| matches!(self.seen[*place].1, Seen::Question(_));
            let last = one.clone().rfind(is_question).unwrap_or(one.start);
            let window = self.time(last) + self.timeout + RESOLVE_WAIT;
            let in_window = |place: usize| self.time(place) <= window;
            let burst = self.places(Seen::Other, one.clone()).next();
            let unasked = self.claims(one.clone()).any(|(claim, by)| {
                !seen(Seen::Question(by)) && (in_window(claim) || burst.is_some())
            });
            let contested = unasked || burst.is_some_and(in_window);
            // One that said at any time that it is N may be remembered.
            let named = [2, 3].map(|n| self.places(Seen::IsN(n), 0..one.end).next().is_some());
            let alone = match named {
                [true, false] => Some(2),
                [false, true] => Some(3),
                _ => None,
            };
            let placed = alone.is_some_and(|n| seen(Seen::IsN(n)) || !seen(Seen::Question(n)));
            let another = alone.is_some_and(|n| self.was_another(n, 0..one.end));
            if placed && !contested && !another {
                needless.push(format!("Who-Is at {:?}", self.after(self.time(one.end))));
            }
        }
        needless
    }

    fn after(&self, at: Instant) -> Duration {
        at - self.seen[0].0
    }

    fn writes(&self) -> usize {
        let writes = self.seen.iter();
        writes
            .filter(|(_, seen)| matches!(seen, Seen::Write(_)))
            .count()
    }
}

/// Numbers from a seed, each below what is asked for.
struct Dice(u64);

impl Dice {
    fn below(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }

    fn station(&mut self, first: u8, count: u64) -> u8 {
        first + u8::try_from(self.below(count)).unwrap()
    }

    /// Less than half a second, so several of them fit in a window.
    fn moment(&mut self) -> Duration {
        Duration::from_millis(1 + self.below(450))
    }

    /// None, a moment, less than a window, or one or more of them.
    fn wait(&mut self) -> Duration {
        let up_to = [1, 50, 700, 3_500, 3_500, 30_000][self.below(6) as usize];
        Duration::from_millis(self.below(up_to))
    }
}

/// Where a run's devices are: stations 2 and 3, which are N at first,
/// station 4, which claims it at times and is another device, and station 5,
/// where nobody is.
struct Site {
    client: Client<TestTransport>,
    /// The client's link, and that of the stations.
    near: Arc<Bus>,
    there: Arc<Bus>,
    /// The servers at stations 2, 3 and 4, each with its instance.
    servers: Vec<(BACnetServer<TestTransport>, u32)>,
    /// Behind this router, on network 3.
    routed: Option<Routed>,
}

impl Site {
    /// A client that waits so for its answers, on the devices' own link.
    async fn on_the_link(settings: (u64, u8)) -> Self {
        let lab = Lab::new(settings).await;
        let mut servers: Vec<_> = lab.servers.into_iter().map(|one| (one, N)).collect();
        servers.push((server(lab.bus.port(4), N + 1, "other").await, N + 1));
        Self {
            client: lab.client,
            near: Arc::clone(&lab.bus),
            there: lab.bus,
            servers,
            routed: None,
        }
    }

    /// The devices behind a router, stations 3 and 4 known to the client.
    async fn behind_a_router() -> Self {
        let mut lab = Routed::new(|near| near.port(1)).await;
        stop(vec![lab.servers.remove(1)]).await;
        let mut servers = Vec::new();
        for (n, instance) in [(2, N), (3, N), (4, N + 1)] {
            let port = lab.three.port(n);
            servers.push((server(port, instance, "far").await, instance));
        }
        lab.three.silence(2);
        lab.near.i_am_from(254, Some((3, &mac(SILENT))), 900);
        settle().await;
        Self {
            client: lab.client.clone(),
            near: Arc::clone(&lab.near),
            there: Arc::clone(&lab.three),
            servers,
            routed: Some(lab),
        }
    }

    fn at(&self, n: u8) -> DeviceAddress {
        let network = if self.routed.is_some() { 3 } else { 0 };
        DeviceAddress::new(network, &mac(n)).unwrap()
    }

    /// A new handle for N, there.
    fn place(&self) -> impl Future<Output = Result<Device<TestTransport>, OpsError>> + use<> {
        let client = self.client.clone();
        let target = match self.routed {
            Some(_) => format!("3:{N}"),
            None => N.to_string(),
        };
        async move { client.device(&target).await }
    }

    /// Station `n` announces itself as `instance`, or somebody does for it.
    fn i_am(&self, n: u8, instance: u32) {
        match self.routed {
            Some(_) => self.near.i_am_from(254, Some((3, &mac(n))), instance),
            None => self.near.i_am(n, instance),
        }
    }

    /// Station 2 or 3 is another device from now on, or N again, and
    /// announces itself.
    async fn becomes(&mut self, n: u8) {
        let one = &mut self.servers[usize::from(n) - 2];
        let instance = if one.1 == N { N + 10 } else { N };
        one.0.stop().await.unwrap();
        *one = (server(self.there.port(n), instance, "new").await, instance);
        self.i_am(n, instance);
    }

    async fn stop(self) {
        stop(self.servers.into_iter().map(|(one, _)| one).collect()).await;
        if let Some(lab) = self.routed {
            lab.stop().await;
        }
    }
}

/// How each write ended: whether it went out.
type Ended = BTreeMap<bool, usize>;

/// A run and what goes on in it.
struct Run {
    site: Site,
    dice: Dice,
    handles: Arc<Mutex<Vec<Device<TestTransport>>>>,
    writes: JoinSet<Result<(), OpsError>>,
    others: JoinSet<()>,
}

impl Run {
    /// Something is announced: a claim to N, with or without a device that
    /// answers so, another device's name, or a burst.
    async fn announced(&mut self) {
        match self.dice.below(8) {
            0..=2 => self.site.i_am(self.dice.station(2, 4), N),
            3 | 4 => self.site.i_am(self.dice.station(2, 2), N + 10),
            5 => self.site.becomes(self.dice.station(2, 2)).await,
            6 => (100..200).for_each(|n| self.site.near.i_am(n, 2_000 + u32::from(n))),
            _ => {}
        }
    }

    /// A write by one of the handles goes on by itself.
    fn write(&mut self) -> DeviceAddress {
        let device = {
            let handles = self.handles.lock().unwrap();
            handles[self.dice.below(handles.len() as u64) as usize].clone()
        };
        let at = device.address();
        self.writes.spawn(async move { write(&device).await });
        at
    }

    /// Another request holds what a write to `at` waits for: the turn there,
    /// for as long as this is held, or behind a router the path, until the
    /// request to a silent station there times out.
    async fn busy(&mut self, at: DeviceAddress) -> Option<crate::limits::Turn> {
        let client = self.site.client.clone();
        if self.site.routed.is_none() || self.dice.below(2) == 0 {
            return Some(client.limits().turn(&at).await.unwrap());
        }
        let silent = client.device(self.site.at(SILENT)).await.unwrap();
        self.others.spawn(async move {
            name_of(&silent).await.unwrap_err();
        });
        settle().await;
        None
    }

    /// Something is announced while a write waits.
    async fn announced_in_a_wait(&mut self) {
        let at = self.handles.lock().unwrap()[0].address();
        let busy = self.busy(at).await;
        self.write();
        sleep(self.dice.moment()).await;
        self.announced().await;
        sleep(self.dice.moment()).await;
        drop(busy);
    }

    async fn step(&mut self) {
        let there = Arc::clone(&self.site.there);
        match self.dice.below(14) {
            0..=2 => self.announced().await,
            3 | 4 => self.announced_in_a_wait().await,
            5 => there.silence(self.dice.station(2, 3)),
            6 => there.unsilence(self.dice.station(2, 3)),
            7 => match self.dice.station(1, 4) {
                // To the client itself: an answer.
                1 => self.site.near.lose(1, 1),
                n => there.lose(n, 1),
            },
            8 => {
                let (handles, place) = (Arc::clone(&self.handles), self.site.place());
                self.others.spawn(async move {
                    if let Ok(device) = place.await {
                        handles.lock().unwrap().push(device);
                    }
                });
            }
            // Another request has a station's turn for a while.
            9 => {
                let (n, wait) = (self.dice.station(2, 2), self.dice.wait());
                let (client, at) = (self.site.client.clone(), self.site.at(n));
                self.others.spawn(async move {
                    let _busy = client.limits().turn(&at).await.unwrap();
                    sleep(wait).await;
                });
            }
            _ => drop(self.write()),
        }
        sleep(self.dice.wait()).await;
    }

    /// Wait for everything that goes on, and count how the writes ended.
    async fn ended(&mut self) -> Ended {
        let mut ended = Ended::new();
        while let Some(write) = self.writes.join_next().await {
            let unsent = matches!(
                write.unwrap(),
                Err(OpsError::Ambiguous { .. }
                    | OpsError::NotConfirmed { .. }
                    | OpsError::UnknownDevice { .. })
            );
            *ended.entry(!unsent).or_default() += 1;
        }
        while let Some(other) = self.others.join_next().await {
            other.unwrap();
        }
        ended
    }
}

/// One run: what went out, against what it says went out. Every second one
/// is behind a router. It begins with a wait in the window of the first
/// placement, the only time in which another claim contests that.
async fn run(seed: u64) -> Ended {
    let mut dice = Dice((seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let (site, settings) = match seed % 2 {
        0 => {
            let settings = SETTINGS[dice.below(2) as usize];
            (Site::on_the_link(settings).await, settings)
        }
        _ => (Site::behind_a_router().await, (1, 0)),
    };
    site.near.keep_log();
    let first = site.place().await.unwrap();
    assert_eq!(first.address(), site.at(3));
    let mut run = Run {
        site,
        dice,
        handles: Arc::new(Mutex::new(vec![first])),
        writes: JoinSet::new(),
        others: JoinSet::new(),
    };
    run.announced_in_a_wait().await;
    for _ in 0..STEPS {
        run.step().await;
    }
    let ended = run.ended().await;
    let observer = Observer::new(&run.site.near.log(), settings);
    if std::env::var_os("CONTEST_LOG").is_some() {
        for (at, seen) in &observer.seen {
            println!("{:?} {seen:?}", observer.after(*at));
        }
    }
    assert_eq!(observer.wrong_writes(), [""; 0], "seed {seed}");
    assert_eq!(observer.needless_questions(), [""; 0], "seed {seed}");
    let went = ended.get(&true).copied().unwrap_or(0);
    assert_eq!(observer.writes(), went, "seed {seed}: what the writes say");
    run.site.stop().await;
    ended
}

/// Over all runs, writes go out and writes are held back, or this would show
/// nothing.
#[test]
fn no_write_passes_a_claim_nobody_asked() {
    let seeds = std::env::var("CONTEST_SEEDS").map_or(SEEDS, |range| {
        let range = range.split_once("..").expect("a range, as 0..200");
        let seed = |text: &str| text.parse().expect("a seed");
        seed(range.0)..seed(range.1)
    });
    let mut all = Ended::new();
    let mut failed = Vec::new();
    for seed in seeds {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        match catch_unwind(AssertUnwindSafe(|| runtime.block_on(run(seed)))) {
            Ok(ended) => {
                for (sent, count) in ended {
                    *all.entry(sent).or_default() += count;
                }
            }
            Err(_) => failed.push(seed),
        }
    }
    assert!(failed.is_empty(), "the seeds {failed:?}");
    println!("writes by whether they went out: {all:?}");
    assert!(all.len() == 2, "{all:?}");
}
