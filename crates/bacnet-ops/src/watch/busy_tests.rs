//! A watch behind a router that an application uses without a pause (#3188):
//! what the hub asks of a device in doubt, or of a silent one, goes all the
//! same, and holds the application up for one timeout at the most.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_types::request_settings::RequestSettings;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::hub::{Lease, Phase, WatchOptions};
use super::options::Reads;
use super::test_lab::ai;
use super::test_site::{Site, station};
use crate::limits::RequestLimits;

/// The APDU timeouts, in seconds, and their retries.
const REQUESTS: [(u64, u8); 2] = [(6, 3), (3, 0)];

const SECOND: Duration = Duration::from_secs(1);

const EVERY: Duration = Duration::from_secs(10);

/// How long one of the application's requests is out.
const READ: Duration = Duration::from_millis(100);

const STEP: Duration = Duration::from_millis(250);

async fn site(devices: u8, (timeout, retries): (u64, u8)) -> Site {
    let options = WatchOptions {
        subscribe: false,
        reads: Reads::value(),
        poll_every: EVERY,
        ..WatchOptions::default()
    };
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_secs(timeout))
        .with_apdu_retries(retries);
    Site::start(devices, options, requests, RequestLimits::new(0)).await
}

fn state(lease: &Lease) -> Phase {
    lease.snapshot().state
}

fn age(lease: &Lease) -> Duration {
    lease.snapshot().updated.expect("a value").elapsed()
}

/// The application's tasks, until they are stopped, and the longest that a
/// request of theirs waited for its turn.
struct App {
    tasks: Vec<JoinHandle<()>>,
    longest: Arc<Mutex<Duration>>,
}

impl App {
    /// One task that reads each of `devices` again and again.
    fn reads(site: &Site, devices: &[u8]) -> Self {
        Self::of(site, devices, false)
    }

    /// One routine for each of `devices`: units of one request, without a
    /// pause.
    fn units(site: &Site, devices: &[u8]) -> Self {
        Self::of(site, devices, true)
    }

    fn of(site: &Site, devices: &[u8], units: bool) -> Self {
        let longest = Arc::<Mutex<Duration>>::default();
        let task = devices.iter().map(|&n| {
            let (client, longest) = (site.client.clone(), Arc::clone(&longest));
            tokio::spawn(async move {
                let (limits, device) = (client.limits(), station(n));
                loop {
                    let from = Instant::now();
                    let read = async {
                        let turn = limits.turn(&device).await.unwrap();
                        {
                            let mut longest = longest.lock().unwrap();
                            *longest = longest.max(from.elapsed());
                        }
                        tokio::time::sleep(READ).await;
                        drop(turn);
                    };
                    match units {
                        true => limits.together(&device, 60 * SECOND, read).await,
                        false => read.await,
                    }
                }
            })
        });
        let tasks = task.collect();
        Self { tasks, longest }
    }

    async fn stop(self) {
        self.tasks.iter().for_each(JoinHandle::abort);
        for task in self.tasks {
            assert!(task.await.unwrap_err().is_cancelled());
        }
    }

    /// [`stop`](Self::stop), and the longest wait.
    async fn waited(self) -> Duration {
        let longest = Arc::clone(&self.longest);
        self.stop().await;
        *longest.lock().unwrap()
    }
}

/// One answer of a device is lost while an application reads that device and
/// another there, each by several tasks and without a pause: the poll that
/// follows goes once the wait for what may not answer is over, three times as
/// long as the lost one took. So the value gets no older than that. With
/// silent devices beside it, their asks that came before go first, each with
/// such a wait of its own.
#[tokio::test(start_paused = true)]
async fn a_lost_answer_is_made_good_beside_an_application() {
    for requests in REQUESTS {
        let one = Duration::from_secs(requests.0);
        let budget = one * (u32::from(requests.1) + 1);
        for others in [0, 3] {
            for reads in [vec![1, 2], vec![1, 1, 2], vec![1, 1, 1, 2, 2]] {
                let what = format!("{requests:?}, {others} silent, {reads:?} read");
                let site = site(2 + others, requests).await;
                let gone: Vec<_> = (3..3 + others).map(|n| site.lease(n, 1)).collect();
                let lease = site.lease(1, 1);
                tokio::time::sleep(5 * SECOND).await;
                for n in 3..3 + others {
                    site.device(n, |device| device.silent = true);
                }
                let app = App::reads(&site, &reads);
                tokio::time::sleep(900 * SECOND).await;
                let most = EVERY + 4 * one + 2 * SECOND + u32::from(others) * 4 * budget;
                for _ in 0..4 {
                    site.device(1, |device| device.loses.next = 1);
                    let from = Instant::now();
                    while from.elapsed() < 400 * SECOND {
                        assert_eq!(state(&lease), Phase::Live, "{what}");
                        assert!(age(&lease) <= most, "{what}: {:?}", age(&lease));
                        tokio::time::sleep(STEP).await;
                    }
                    assert!(age(&lease) <= EVERY + READ * 10, "{what}");
                }
                app.stop().await;
                drop((lease, gone));
                site.stop().await;
            }
        }
    }
}

/// Units follow each other without a pause while a device and an object of
/// another are silent, for so long that each is due for an ask with every
/// attempt. As they answer again they are found all the same, also a device
/// that ignores the question which instance it is; and a device watched only
/// then has its value soon. No unit waits for more than one attempt of what
/// goes before it.
#[tokio::test(start_paused = true)]
async fn what_answers_again_is_found_between_units() {
    for requests in REQUESTS {
        let one = Duration::from_secs(requests.0);
        for routines in [1, 2] {
            for ignores in [false, true] {
                let what = format!("{requests:?}, {routines} routines, ignores {ignores}");
                let site = site(5, requests).await;
                let gone = site.lease(2, 1);
                let object = site.watch(3, 2);
                tokio::time::sleep(SECOND).await;
                site.device(2, |device| {
                    device.silent = true;
                    device.loses.wildcard = ignores;
                });
                site.device(3, |device| device.loses.objects.push(ai(1)));
                let app = App::units(&site, &[1, 4][..routines]);
                tokio::time::sleep(1_800 * SECOND).await;
                assert_eq!(state(&gone), Phase::Unreachable, "{what}");
                assert_eq!(state(&object[0]), Phase::Unreachable, "{what}");
                site.device(2, |device| device.silent = false);
                site.device(3, |device| device.loses.objects.clear());
                site.announce(5).await;
                let new = site.lease(5, 1);
                let within = async |lease: &Lease, seconds: u32| {
                    let from = Instant::now();
                    while state(lease) != Phase::Live {
                        let long = from.elapsed();
                        assert!(long <= seconds * SECOND, "{what}: {long:?}");
                        tokio::time::sleep(STEP).await;
                    }
                };
                // Asked once a minute, one after the other; of a device that
                // ignores the question, every second time.
                let device = if ignores { 180 } else { 90 };
                tokio::join!(
                    within(&new, 30),
                    within(&object[0], 90),
                    within(&gone, device)
                );
                let most = one * u32::try_from(routines).unwrap() + SECOND;
                let longest = app.waited().await;
                assert!(longest <= most, "{what}: {longest:?}");
                drop((gone, object, new));
                site.stop().await;
            }
        }
    }
}
