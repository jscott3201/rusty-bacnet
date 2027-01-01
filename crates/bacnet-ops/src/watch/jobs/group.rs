//! The first read of several points in one request (#3254): those whose start
//! would send nothing else, as they are only polled.
//!
//! The rows are what each point's own first read asks for ([`First`]), so an
//! error of one property or object is that row's alone, and the question
//! which device answers rides with them as in a poll. Each point then has a
//! [`Started`] as from a start of its own. What a failed request leaves is
//! the scheduler's to go on with (`groups` in [`device`](super::super::device)):
//!
//! | The request | What is done here | What is left |
//! |---|---|---|
//! | has an answer too large to send | the rows are read one at a time, as in a poll | nothing |
//! | is refused as a service the device doesn't know | nothing | each point starts singly |
//! | fails as a whole otherwise | it goes once more without the question; if that fails too, nothing | each point starts singly |
//! | fails by the client's or its link's doing | nothing | each point starts singly, and says so itself |
//! | goes unanswered | the probe | the points of that request, and those not come to |
//! | doesn't prove the device to be the one its points name (#3234) | nothing | the points not read before that |

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::SystemTime;

use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use tokio::time::Instant;

use super::super::asks;
use super::super::hub::Inner;
use super::super::options::WatchOptions;
use super::super::place::Place;
use super::super::shared::Shared;
use super::super::support::{CovSupport, NameAnswer, refuses_service};
use super::whose::{self, There, Whose};
use super::{First, IDENTITY_ROW, Outcome, Started, identity_row, kept};
use crate::client::batch::isolate::{Probed, Probes, Way};
use crate::client::batch::proof::{Told, Unproven};
use crate::client::batch::{Asked, BatchRow, Batched, Missing, Room};
use crate::client::tries::Attempts;
use crate::client::{Client, RpmFailure, failed_locally, rpm_failure, unreachable};
use crate::device::DeviceAddress;
use crate::device::confirm::{named, unnamed};
use crate::format::{PropertyError, RawRow, StateTexts};

/// A point read with others.
pub(in crate::watch) struct Member {
    shared: Arc<Shared>,
    first: First,
    /// Why no subscription is asked for.
    outcome: Outcome,
    /// What is known of the point's COV.
    cov: CovSupport,
    /// What it reads.
    pub(in crate::watch) row: BatchRow<u32>,
}

impl Member {
    /// The point of `shared`, which isn't subscribed for `outcome`, `mute`
    /// its properties that never answer. `None` when its first read takes
    /// more than one request: it needs state texts.
    pub(in crate::watch) fn new(
        options: &WatchOptions,
        shared: &Arc<Shared>,
        mute: Vec<Asked>,
        (outcome, cov): (Outcome, CovSupport),
    ) -> Option<Self> {
        let point = &shared.point;
        let first = First::of(options, point, shared.increment, mute);
        let texts = StateTexts::properties(point.object.object_type());
        let read = first.properties();
        let mut texts = texts.iter().filter(|text| !read.contains(text));
        if options.reads.state_texts && !first.single && texts.next().is_some() {
            return None;
        }
        Some(Self {
            row: first.row(shared.process, point.object),
            shared: Arc::clone(shared),
            first,
            outcome,
            cov,
        })
    }

    pub(in crate::watch) fn process(&self) -> u32 {
        self.shared.process
    }

    /// The start of a point nothing was read for.
    fn nothing(self, before: Option<u32>, vouched: bool) -> (u32, Started) {
        let started = Started::nothing(before, vouched, self.cov);
        (self.shared.process, started)
    }

    /// What the point keeps of `read`, as answered for its row: as its own
    /// first read would, which has no Object_Name where the answer holds
    /// none.
    fn keep(&self, read: Result<Vec<RawRow>, Missing>) -> (Vec<RawRow>, Option<f64>) {
        let mut rows = kept(read.unwrap_or_default());
        let name = PropertyIdentifier::OBJECT_NAME;
        if self.first.name && !self.first.properties().contains(&name) {
            rows.retain(|(property, value)| {
                *property != name || *value != Err(PropertyError::NoValue)
            });
        }
        let increment = self.first.complete(&mut rows);
        (rows, increment)
    }
}

/// A group's start, as the scheduler asks for it.
pub(in crate::watch) struct Asking {
    pub(in crate::watch) members: Vec<Member>,
    /// How large a request the device takes: the members fit in one.
    pub(in crate::watch) room: Room,
    /// How often each request is sent at most.
    pub(in crate::watch) attempts: Attempts,
    /// The question which instance the device is rides in the request.
    pub(in crate::watch) rides: bool,
    /// It may be asked that at all, and its last answer was no name, as for
    /// a start ([`Asking`](super::Asking)).
    pub(in crate::watch) name: (bool, bool),
    /// What tells whether the device is there, should a request go
    /// unanswered.
    pub(in crate::watch) probes: Probes<u32>,
}

/// How a group's start went.
#[derive(Default)]
pub(in crate::watch) struct Grouped {
    /// The points that are over with it, each as from a start of its own.
    pub(in crate::watch) started: Vec<(u32, Started)>,
    /// The device answered a request, if only to refuse it.
    pub(in crate::watch) answered: bool,
    /// The most properties it answered at once.
    pub(in crate::watch) size: usize,
    /// The points to start one at a time.
    pub(in crate::watch) singly: Vec<u32>,
    /// The points not come to, for a request left unanswered before, or as
    /// the device didn't prove to be theirs.
    pub(in crate::watch) unread: Vec<u32>,
    /// A device answered, and didn't prove to be the points'.
    pub(in crate::watch) unproven: Option<Unproven>,
    pub(in crate::watch) lost: Option<Lost>,
    /// What came of the question which instance the device is, and whether
    /// that was asked alone.
    pub(in crate::watch) naming: Option<(NameAnswer, bool)>,
    /// Whether the device named itself in the request, if that asked it.
    pub(in crate::watch) named: Option<bool>,
}

/// A group's request that went unanswered.
pub(in crate::watch) struct Lost {
    /// The points it asked for.
    pub(in crate::watch) asked: Vec<u32>,
    /// How many properties, for those.
    pub(in crate::watch) size: usize,
    /// It was a ReadPropertyMultiple: a ReadProperty says nothing of the size.
    pub(in crate::watch) by_rpm: bool,
    /// The question rode in it.
    pub(in crate::watch) rode: bool,
    /// When it was given up.
    pub(in crate::watch) at: Instant,
    pub(in crate::watch) error: Error,
    /// Whether the device is there.
    pub(in crate::watch) probed: Probed<u32>,
}

/// What the one request for several rows came to.
struct Came {
    /// The rows read, the question's among them.
    rows: Vec<(u32, Result<Vec<RawRow>, Missing>)>,
    /// What the request failed with that the device then answered without
    /// the question.
    blamed: Option<Error>,
    /// The device answered a request, if only to refuse it.
    answered: bool,
    /// The most properties it answered at once.
    size: usize,
    left: Left,
}

/// What becomes of the rows not read.
enum Left {
    /// They are to be read one at a time; or there are none.
    Singly,
    /// The request for these of the rows went unanswered, and those after
    /// them weren't asked for. It was a ReadPropertyMultiple if `by_rpm`.
    /// None if it was the proof alone, for those from there on.
    Unanswered {
        rows: Range<usize>,
        by_rpm: bool,
        error: Error,
    },
    /// The device didn't prove to be theirs.
    Unproven(Unproven),
}

impl Came {
    /// Nothing is read: each point is to start by itself.
    fn singly(answered: bool) -> Self {
        Self {
            rows: Vec::new(),
            blamed: None,
            answered,
            size: 0,
            left: Left::Singly,
        }
    }

    /// `read` came of reading the rows a row at a time, those from `from`.
    fn row_by_row(mut read: Batched<u32>, from: usize) -> Self {
        // Half a reading is none, whatever ended it.
        if read.partial {
            read.rows.pop();
        }
        let left = match (read.unanswered(), read.stopped.take()) {
            _ if read.unproven.is_some() => {
                Left::Unproven(read.unproven.take().expect("checked just now"))
            }
            (Some((rows, by_rpm)), Some(error)) => Left::Unanswered {
                rows: from + rows.start..from + rows.end,
                by_rpm,
                error,
            },
            _ => Left::Singly,
        };
        Self {
            rows: read.rows,
            blamed: None,
            answered: read.unproven.is_none(),
            size: read.answered,
            left,
        }
    }
}

/// Send `rows` to the device at `address` in one request, within its `room`.
/// The first of them is the question if it `rides`: that is left out once if
/// the device fails the request as a whole.
async fn together<T: TransportPort + 'static>(
    (client, address): (&Client<T>, &DeviceAddress),
    way: &Way<'_, T>,
    rows: &[BatchRow<u32>],
    (room, attempts, rides): (Room, Attempts, bool),
) -> Came {
    let mut from = 0;
    let mut blamed = None;
    loop {
        let batch = &rows[from..];
        let asks_name = rides && from == 0;
        let error = match way.batch(batch, attempts).await {
            Ok(Told::Rows(rows)) => {
                let size = size(batch);
                client.batch_answered(address, size);
                return Came {
                    rows,
                    blamed,
                    answered: true,
                    size,
                    left: Left::Singly,
                };
            }
            Ok(Told::Unproven(unproven)) => {
                return Came {
                    left: Left::Unproven(unproven),
                    ..Came::singly(false)
                };
            }
            // It failed the request, and left the proof unanswered.
            Ok(Told::ProofLost(error)) => {
                return Came {
                    left: Left::Unanswered {
                        rows: from..from,
                        by_rpm: false,
                        error,
                    },
                    ..Came::singly(false)
                };
            }
            Err(error) => error,
        };
        if unreachable(&error) {
            return Came {
                left: Left::Unanswered {
                    rows: from..rows.len(),
                    by_rpm: true,
                    error,
                },
                ..Came::singly(from > 0)
            };
        }
        if failed_locally(&error) {
            return Came::singly(from > 0);
        }
        match rpm_failure(&error) {
            RpmFailure::TooLarge => {
                let Ok(read) = way.each(batch, room, (true, attempts)).await else {
                    return Came::singly(true);
                };
                client.batch_answered(address, read.answered);
                if read.refused_rpm {
                    client.refuse_rpm(address);
                }
                return Came::row_by_row(read, from);
            }
            // The question may be why, unless the device says that it is the
            // service.
            _ if asks_name && !refuses_service(&error) => {
                blamed = Some(error);
                from = 1;
            }
            failure => {
                // Asked the question too, it said nothing for sure of the
                // service.
                if failure == RpmFailure::Refused && !asks_name {
                    client.refuse_rpm(address);
                }
                return Came::singly(true);
            }
        }
    }
}

/// How many properties `rows` ask for, the question aside.
fn size(rows: &[BatchRow<u32>]) -> usize {
    let points = rows.iter().filter(|row| row.key != IDENTITY_ROW);
    points.map(|row| row.wanted.len()).sum()
}

/// Read the points of `asking` in one request to the device at `place`,
/// as the module's docs say. The place of each instance that some follow is
/// settled first, and which device answers is asked alone only as a start of
/// one point would, if the answer doesn't say.
pub(in crate::watch) async fn group<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    place: Place,
    asking: Asking,
) -> Grouped {
    let client = &inner.client;
    let address = &place.address;
    let mut done = Grouped::default();
    let mut places = HashMap::new();
    let mut members = Vec::with_capacity(asking.members.len());
    for member in asking.members {
        let point = &member.shared.point;
        let follows = point.device.follows();
        let skipped = match places.get(&point.device) {
            Some(known) => *known,
            None => {
                let settled = whose::settle(client, point, address).await;
                places.insert(point.device.clone(), settled);
                settled
            }
        };
        if skipped.is_none() {
            members.push(member);
            continue;
        }
        let (process, nothing) = member.nothing(None, false);
        let started = Started {
            instance: follows,
            skipped,
            ..nothing
        };
        done.started.push((process, started));
    }
    if members.is_empty() {
        return done;
    }
    let tries = &asking.probes.tries;
    let mut there = There::now(client, &place, tries, asking.name).await;
    let (before, vouched) = (there.before, there.said.is_some());
    for member in &members {
        member.shared.learn(before, vouched);
    }
    let way = match place.way(client, tries).await {
        Ok(way) => way,
        // No route: nothing is sent, and the points wait for one.
        Err(_) => {
            let nothing = members.into_iter().map(|m| m.nothing(before, vouched));
            done.started.extend(nothing);
            return done;
        }
    };
    for member in &members {
        member.shared.lock().target = Some(way.path().clone());
    }
    let question = asking.rides.then(identity_row).into_iter();
    let rows = question.chain(members.iter().map(|member| member.row.clone()));
    let rows: Vec<BatchRow<u32>> = rows.collect();
    let sent = (asking.room, asking.attempts, asking.rides);
    let came = together((client, address), &way, &rows, sent).await;
    let at = Instant::now();
    let read_at = Some((at, SystemTime::now()));
    done.answered = came.answered;
    done.size = came.size;
    let mut read: HashMap<_, _> = came.rows.into_iter().collect();
    // What the device answered to the question in the request.
    let word = match read.remove(&IDENTITY_ROW) {
        Some(rows) => {
            let rows = rows.unwrap_or_default();
            Some(named(&rows).ok_or_else(|| unnamed(&rows)))
        }
        None => came.blamed.map(Err),
    };
    let mut told = match &word {
        Some(Ok(found)) => Some(NameAnswer::Named(*found)),
        _ => None,
    };
    done.named = asking.rides.then_some(told.is_some());
    done.naming = told.map(|named| (named, false));
    let mut left = Vec::new();
    for member in members {
        let Some(rows) = read.remove(&member.process()) else {
            left.push(member.process());
            continue;
        };
        let (rows, increment) = member.keep(rows);
        let first = Ok(rows);
        let Whose {
            before,
            vouched,
            skipped,
            asked,
        } = there.whose(&member.shared, first.as_ref(), told).await;
        if let Some(asked) = asked {
            // Once for all of them.
            there.name = false;
            told = match asked {
                NameAnswer::Silent | NameAnswer::Unasked => None,
                answer => Some(answer),
            };
            done.naming = Some((asked, true));
        }
        let nothing = Started::nothing(before, vouched, member.cov);
        let started = match skipped {
            Some(_) => Started { skipped, ..nothing },
            None => Started {
                first: Some(first),
                read_at,
                increment,
                outcome: member.outcome,
                ..nothing
            },
        };
        done.started.push((member.shared.process, started));
    }
    // What the table names there now, once the points are read.
    let instance = there.table().await;
    for (_, started) in &mut done.started {
        if started.first.is_some() {
            started.instance = instance;
        }
    }
    if let (None, Some(Err(error))) = (&done.naming, &word) {
        let answer = match client.unnamed(address, error) {
            true => NameAnswer::Refused,
            false => NameAnswer::Unsaid,
        };
        done.naming = Some((answer, false));
    }
    match came.left {
        Left::Singly => done.singly = left,
        Left::Unproven(unproven) => (done.unproven, done.unread) = (Some(unproven), left),
        Left::Unanswered {
            rows: lost,
            by_rpm,
            error,
        } => {
            let asked: Vec<u32> = rows[lost.clone()].iter().map(|row| row.key).collect();
            let probed = asks::there(&inner, &place, &asked, &asking.probes).await;
            (done.lost, done.unread) = (
                Some(Lost {
                    size: size(&rows[lost]),
                    by_rpm,
                    rode: asked.contains(&IDENTITY_ROW),
                    asked: left.iter().copied().filter(|p| asked.contains(p)).collect(),
                    at,
                    error,
                    probed,
                }),
                left.into_iter().filter(|p| !asked.contains(p)).collect(),
            );
        }
    }
    done
}
