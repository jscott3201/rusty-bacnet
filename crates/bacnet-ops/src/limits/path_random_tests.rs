//! Random requests of every kind on one path (#3188), and a judge of its own
//! for who went when: it knows only when each began to wait, went and ended.

use super::super::unit_tests::{SECOND, ms};
use super::super::*;
use super::doubt_tests::{DOUBT, LIVE, SILENT};
use super::tests::{nothing_left, sends, there};

/// The longest that a request is out.
const LONGEST: Duration = Duration::from_secs(3);

/// How long the tasks run.
const RUN: Duration = Duration::from_secs(300);

/// A seeded generator (xorshift).
pub(in crate::limits) struct Rng(pub(in crate::limits) u64);

impl Rng {
    pub(in crate::limits) fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Unit,
    Own,
    Live,
    Doubt,
    Silent,
}

use Kind::{Doubt, Live, Own, Silent, Unit};

impl Kind {
    fn is_doubtful(self) -> bool {
        matches!(self, Doubt | Silent)
    }
}

/// One request: when it began to wait, went and ended, if it did. One that
/// ended and never went was given up.
#[derive(Debug, Clone, Copy)]
struct Asked {
    kind: Kind,
    began: Instant,
    went: Option<Instant>,
    ended: Option<Instant>,
    unanswered: bool,
}

type Books = Arc<Mutex<Vec<Asked>>>;

/// The requests of `kind` to `device`, one after another, with pauses; some
/// given up as they wait if they are `dropped`.
async fn requests(
    (limits, books): (Arc<RequestLimits>, Books),
    (kind, device): (Kind, u32),
    mut rng: Rng,
    dropped: bool,
) {
    let device = there(device);
    let busy = rng.one_in(2);
    loop {
        if !busy {
            tokio::time::sleep(ms(1 + rng.below(20_000))).await;
        }
        let answer = match rng.one_in(3) {
            true => LONGEST,
            false => ms(1 + rng.below(1_500)),
        };
        let unanswered = rng.one_in(4);
        // Of a unit that has the device for longer than its request is out.
        let after = ms(rng.below(4) * 3_000);
        let index = {
            let mut books = books.lock().unwrap();
            books.push(Asked {
                kind,
                began: Instant::now(),
                went: None,
                ended: None,
                unanswered,
            });
            books.len() - 1
        };
        let note = |put: fn(&mut Asked, Instant)| {
            put(&mut books.lock().unwrap()[index], Instant::now());
        };
        let request = async {
            let turn = match kind {
                Unit | Own => limits.turn(&device).await.unwrap(),
                Live => limits.hub_turn(&device, LIVE).await.unwrap(),
                Doubt => limits.hub_turn(&device, DOUBT).await.unwrap(),
                Silent => limits.hub_turn(&device, SILENT).await.unwrap(),
            };
            note(|asked, now| asked.went = Some(now));
            match unanswered && !matches!(kind, Unit | Own) {
                true => sends(&turn, answer, false).await,
                false => tokio::time::sleep(answer).await,
            }
            note(|asked, now| asked.ended = Some(now));
            drop(turn);
        };
        match kind {
            Unit => {
                let unit = async {
                    request.await;
                    tokio::time::sleep(after).await;
                };
                limits.together(&device, 60 * SECOND, unit).await;
            }
            _ if dropped && rng.one_in(2) => {
                let patience = ms(1 + rng.below(30_000));
                let waits = tokio::time::timeout(patience, request).await;
                if waits.is_err() {
                    note(|asked, now| asked.ended = Some(now));
                }
            }
            _ => request.await,
        }
    }
}

/// How many tasks of each kind there are.
struct Tasks {
    units: u64,
    own: u64,
    live: u64,
    doubt: u64,
    silent: u64,
}

/// What went, in that order, and what waited to the end, all of `seed`. The
/// hubs' devices are read by units and own requests too if they are `shared`,
/// and some of the hubs' requests are given up.
async fn run(seed: u64, shared: bool) -> (Vec<Asked>, Tasks) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 1);
    let tasks = Tasks {
        units: rng.below(3),
        own: rng.below(3),
        live: 1 + rng.below(4),
        doubt: rng.below(4),
        silent: rng.below(6),
    };
    let all = [
        (Unit, tasks.units),
        (Own, tasks.own),
        (Live, tasks.live),
        (Doubt, tasks.doubt),
        (Silent, tasks.silent),
    ];
    let limits = Arc::new(RequestLimits::new(0));
    let books = Books::default();
    let mut running = Vec::new();
    for (kind, count) in all {
        for _ in 0..count {
            let hubs = !matches!(kind, Unit | Own);
            let number = running.len() as u32;
            // The last ones are what may not answer.
            let device = match shared && !hubs {
                true => 20 - rng.below(5) as u32,
                false if kind.is_doubtful() => 20 - number % 5,
                false => 100 + number,
            };
            let device = if shared { device } else { 100 + number };
            let state = (Arc::clone(&limits), Arc::clone(&books));
            let of = Rng(seed * 1_000 + u64::from(number) + 1);
            let requests = requests(state, (kind, device), of, shared && kind.is_doubtful());
            running.push(tokio::spawn(requests));
        }
    }
    tokio::time::sleep(RUN).await;
    let mut asked = books.lock().unwrap().clone();
    for task in running {
        task.abort();
        let _ = task.await;
    }
    nothing_left(&limits);
    asked.sort_by_key(|asked| (asked.went.is_none(), asked.went, asked.ended));
    (asked, tasks)
}

/// Those of `asked` that waited at `now` already, and after it.
fn waiting(asked: &[Asked], now: Instant) -> impl Iterator<Item = &Asked> {
    let later = move |until: Option<Instant>| until.is_none_or(|until| until > now);
    let waits = move |asked: &&Asked| asked.began < now && later(asked.went.or(asked.ended));
    asked.iter().filter(waits)
}

/// Each request that went was the one the order says, by what is known of
/// those that waited then: the kinds of a watch's requests in turn, doubt and
/// silence in turn, each kind in the order they came, and those for what may
/// not answer not before the wait after the last was over.
fn judge(asked: &[Asked], what: &str) {
    let mut free = None;
    let mut over: Option<Instant> = None;
    let (mut doubtful_went, mut silent_went) = (false, true);
    for one in asked.iter().take_while(|asked| asked.went.is_some()) {
        let now = one.went.unwrap();
        assert!(free <= Some(now), "{what}: two at once, {one:?}");
        free = Some(one.ended.unwrap_or(now));
        if matches!(one.kind, Unit | Own) {
            continue;
        }
        let what = format!("{what}: {one:?}");
        let is_over = over.is_none_or(|over| over <= now);
        let was_over = over.is_none_or(|over| over < now);
        let waits = |which: fn(Kind) -> bool| waiting(asked, now).any(|other| which(other.kind));
        let same = waiting(asked, now).filter(|other| other.kind == one.kind);
        assert!(
            !same.into_iter().any(|other| other.began < one.began),
            "{what}: not its place"
        );
        match one.kind {
            Silent => assert!(is_over, "{what}: its wait isn't over"),
            Doubt if !is_over => assert!(!waits(|kind| !kind.is_doubtful()), "{what}: others wait"),
            _ => {}
        }
        if one.kind.is_doubtful() && is_over {
            assert!(
                !doubtful_went || !waits(|kind| kind == Live),
                "{what}: one that answers waits"
            );
            let other = match one.kind {
                Doubt => !silent_went && waits(|kind| kind == Silent),
                _ => silent_went && waits(|kind| kind == Doubt),
            };
            assert!(!other, "{what}: the other kind waits");
        }
        if one.kind == Live {
            let next = !doubtful_went && was_over;
            assert!(
                !next || !waits(Kind::is_doubtful),
                "{what}: a doubtful one waits"
            );
        }
        doubtful_went = one.kind.is_doubtful();
        if one.kind.is_doubtful() {
            silent_went = one.kind == Silent;
        }
        let ended = one.ended.unwrap_or(now);
        if is_over && (one.kind.is_doubtful() || one.unanswered) {
            over = Some(now + (ended - now) * 4);
        }
    }
}

/// How long each waited for its turn, or to the end.
fn waited(asked: &[Asked], end: Instant, which: fn(Kind) -> bool) -> Duration {
    let of = asked.iter().filter(|asked| which(asked.kind));
    let waited = of.map(|asked| asked.went.unwrap_or(end) - asked.began);
    waited.max().unwrap_or_default()
}

/// Every device has its own requests of one kind, all polled until they are
/// answered: each goes in its place, and none waits for more than those the
/// order puts before it.
#[tokio::test(start_paused = true)]
async fn each_goes_as_the_order_says() {
    for seed in 0..300 {
        let (asked, tasks) = run(seed, false).await;
        let what = format!("seed {seed}");
        judge(&asked, &what);
        let end = Instant::now();
        // One of each kind before each, a unit once more behind one that was
        // left unanswered.
        let round = 5 * LONGEST;
        let live = waited(&asked, end, |kind| kind == Live);
        assert!(live <= round * (tasks.live as u32 + 1), "{what}: {live:?}");
        // And the wait.
        let doubtful = waited(&asked, end, Kind::is_doubtful);
        let most = 2 * tasks.doubt.max(tasks.silent) as u32 + 1;
        assert!(
            doubtful <= (round + 3 * LONGEST) * most,
            "{what}: {doubtful:?}"
        );
        let own = waited(&asked, end, |kind| matches!(kind, Unit | Own));
        assert!(own <= round * 3, "{what}: {own:?}");
    }
}

/// The hubs' devices are read by the application too, by units that keep
/// them for a while, and some requests are given up. Two for what may not
/// answer never follow each other while one to a device that answers waits,
/// and those for what is silent take a quarter of the time and one ask for
/// each that was kept waiting.
#[tokio::test(start_paused = true)]
async fn those_kept_waiting_at_a_gate_crowd_nobody_out() {
    for seed in 0..300 {
        let (asked, tasks) = run(seed, true).await;
        let what = format!("seed {seed}");
        let mut doubtful_went = false;
        for one in asked.iter().take_while(|asked| asked.went.is_some()) {
            let now = one.went.unwrap();
            if matches!(one.kind, Unit | Own) {
                continue;
            }
            let live = waiting(&asked, now).any(|other| other.kind == Live);
            let twice = doubtful_went && one.kind.is_doubtful();
            assert!(!twice || !live, "{what}: {one:?}");
            doubtful_went = one.kind.is_doubtful();
        }
        let out = |asked: &Asked| Some(asked.ended? - asked.went?);
        let silent = asked.iter().filter(|asked| asked.kind == Silent);
        let silent: Duration = silent.filter_map(out).sum();
        if tasks.doubt == 0 {
            let most = RUN / 4 + LONGEST * (tasks.silent as u32 + 1);
            assert!(silent <= most, "{what}: {silent:?}");
        }
    }
}
