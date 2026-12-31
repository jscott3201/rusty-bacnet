//! Reading on past a request the device left unanswered (#3188), to tell
//! three faults apart that look the same from one silence:
//!
//! 1. **The device.** A probe follows the unanswered request at once: one
//!    small read of something else, up to as many in a row as the caller
//!    says, each of another target ([`Probes`]). Any answer, an Error, a
//!    Reject or an Abort included, shows that the device is there; a
//!    router's refusal is no answer of the device's. With no probe answered
//!    the read ends as it always did, the device silent.
//! 2. **One object, or one property.** The rows the read had left, those of
//!    the unanswered request first, are then read one at a time: each by a
//!    ReadPropertyMultiple of its own, and by ReadProperty of its watched
//!    property if that goes unanswered too. A row unanswered both ways is
//!    silent. One whose watched property answers is read property by
//!    property, and a property that goes unanswered then is silent.
//! 3. **The request's size.** When each row of the unanswered request
//!    answered so, its size may be why ([`Found::missed`]); what comes of
//!    that is for the client's memory ([`sizes`](crate::client::sizes)).
//!
//! **A verdict needs an answer after it.** A device may answer the probe
//! and be gone then, and each ask that follows goes unanswered as one for a
//! silent object does. So the probes go once more before the read ends, if
//! nothing was answered since the last verdict: none of them answered, the
//! device is silent, and what was found since its last answer is taken back.
//!
//! Every ask here has as many attempts as the device's requests need
//! ([`Tries`], which learn that from a read answered throughout): one for
//! nearly every device, so it waits one APDU timeout at most, from when it
//! goes out. After [`MOST_UNANSWERED`] unanswered ones the read ends, the
//! rows it didn't come to unread and named ([`Found::unasked`]), so a device
//! with many silent objects doesn't hold up the rest for long.
//!
//! On a device that takes no ReadPropertyMultiple nothing asks a property
//! in two ways, so one that goes unanswered is asked once more: one lost
//! answer never makes it silent.
//!
//! **With a proof** ([`Way::proving`], #3234) every probe asks for that, so
//! its answer tells which device is there too, and each row asked alone
//! carries it. What is read by ReadProperty counts, and what is found silent
//! is a verdict, only once the proof held after it: the last probes go for
//! that too. The values count only if the first proof asked for after them
//! holds, alone or in a ReadPropertyMultiple. That one unanswered, they are
//! dropped and their rows not read
//! ([`Found::unasked`]), and what a later probe finds is only whether the
//! device is there. The first answer without the proof ends the read
//! ([`Batched::unproven`]).

use bacnet_client::client::{BACnetClient, Station};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::Bytes;
use tokio::time::Instant;

use super::proof::{self, Proof, Proved, Told, Unproven};
use super::{
    Asked, BatchRow, Batched, Cut, Missing, Room, Sending, To, When, read_within, send, size, when,
};
use crate::client::tries::{Attempts, Tries};
use crate::client::{NEVER_STOPPED, RpmFailure, failed_locally, rpm_failure, unreachable};
use crate::device::{DeviceAddress, path_to};
use crate::format::{PropertyError, RawRow};
use crate::limits::RequestLimits;

/// The unanswered asks after which a read that went on past one ends.
const MOST_UNANSWERED: usize = 4;

/// One property to ask for by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ask<K> {
    /// The caller's name for it.
    pub(crate) key: K,
    pub(crate) object: ObjectIdentifier,
    pub(crate) property: Asked,
}

/// What came of one ask.
#[derive(Debug)]
pub(crate) enum Reply {
    /// The device answered, with the value or its error.
    Answer(Result<Bytes, PropertyError>),
    /// Nothing came in time, or the way to the device refused the request.
    Nothing(Error),
    /// The client or its link failed the request itself: no word of the
    /// device's, nor its silence ([`failed_locally`]).
    Failed(Error),
}

/// The question that needs none of the device's objects but its own.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Question<K> {
    pub(crate) ask: Ask<K>,
    pub(crate) goes: Goes,
}

/// When the question goes: it is every second probe, and this says which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Goes {
    /// First: the device answered it when last asked. So it does if the
    /// unanswered request asked it too, as any target of that may be why.
    First,
    /// The device never answered it, nor left it unanswered: first, unless
    /// the unanswered request asked it, as it may be why then.
    Unasked,
    /// Second: the device left it unanswered when last asked.
    Second,
}

/// What tells whether the device is there: the question and a target, one
/// after the other in turn.
#[derive(Debug)]
pub(crate) struct Probes<K> {
    /// `None` when a target is all there is to ask.
    pub(crate) question: Option<Question<K>>,
    /// What the device answered when last asked, or was never asked, the
    /// best first. The rows the unanswered request asked for come after the
    /// others, as one may be why.
    pub(crate) targets: Vec<Ask<K>>,
    /// What it left unanswered when last asked, which comes after all of
    /// those, again what the unanswered request asked for last.
    pub(crate) doubtful: Vec<Ask<K>>,
    /// How many unanswered in a row make the device silent.
    pub(crate) count: usize,
    /// The last of `count` has every attempt the client's settings allow, and
    /// not as many as the device needs.
    pub(crate) in_full: bool,
    /// The targets the device never answered for, in a first read: if the only
    /// probe goes to one of them, the question goes after it, as the target may
    /// be all that is silent.
    pub(crate) unheard: Vec<K>,
    /// How often the device's requests have to be sent, for whatever the
    /// caller asks it beside the probes.
    pub(crate) tries: Tries,
}

impl<K> Probes<K> {
    /// Those of a way that proves its device: as many times its proof, and
    /// nothing else, whatever a caller has to ask for.
    pub(crate) fn of_the_proof(count: usize, in_full: bool, tries: Tries) -> Self {
        Self {
            question: None,
            targets: Vec::new(),
            doubtful: Vec::new(),
            count,
            in_full,
            unheard: Vec::new(),
            tries,
        }
    }
}

impl<K: Copy + PartialEq> Probes<K> {
    /// Whether the question goes first after a request that asked for
    /// `asked`.
    fn question_first(&self, asked: impl Fn(&K) -> bool) -> bool {
        self.question.is_some_and(|question| match question.goes {
            Goes::First => true,
            Goes::Unasked => !asked(&question.ask.key),
            Goes::Second => false,
        })
    }

    /// Whether `key` is the question's.
    fn is_question(&self, key: &K) -> bool {
        self.question
            .is_some_and(|question| question.ask.key == *key)
    }

    /// The probes in order, from the question if `question_first`: those
    /// targets first that `rank` puts first, but the doubtful after all, in
    /// that order too.
    fn in_order<R: Ord>(&self, question_first: bool, rank: impl Fn(&K) -> R) -> Vec<Ask<K>> {
        let ranked = |targets: &[Ask<K>]| {
            let mut targets = targets.to_vec();
            targets.sort_by_key(|target| rank(&target.key));
            targets
        };
        let targets = [ranked(&self.targets), ranked(&self.doubtful)].concat();
        let mut targets = targets.into_iter().cycle();
        let question = self.question.map(|question| question.ask);
        let turns = (0..self.count).map(|turn| (turn % 2 == 0) == question_first);
        turns
            .map_while(|asks_question| match asks_question {
                true => question.or_else(|| targets.next()),
                false => targets.next().or(question),
            })
            .collect()
    }
}

/// What a run of probes found.
#[derive(Debug)]
pub(crate) struct Probed<K> {
    /// The targets left unanswered, in order.
    pub(crate) missed: Vec<K>,
    /// How many proofs were, on a way that asks for those only.
    pub(crate) lost: usize,
    pub(crate) end: ProbeEnd<K>,
}

/// How a run of probes ended.
#[derive(Debug)]
pub(crate) enum ProbeEnd<K> {
    /// The device answered the target of this key, with this.
    Answered(K, Result<Bytes, PropertyError>),
    /// A device answered for the way's proof, which held or didn't: if not,
    /// it isn't told to be the one the way leads to.
    Proved(Proved),
    /// No probe was answered: the device is silent. The last one's error,
    /// if there was a target.
    Silent(Option<Error>),
    /// The client or its link failed a probe itself.
    Failed(Error),
}

impl<K> ProbeEnd<K> {
    /// Why the way's proof didn't hold, if a device answered for it.
    pub(crate) fn unproven(&self) -> Option<Unproven> {
        match self {
            Self::Proved(proved) => proved.err(),
            _ => None,
        }
    }
}

/// What a read that went on past an unanswered request found.
#[derive(Debug)]
pub(crate) struct Found<K> {
    /// Whether the device is there at all: what the probes after the
    /// unanswered request found, and then those that went before a verdict,
    /// if any did.
    pub(crate) probed: Vec<Probed<K>>,
    /// The rows the unanswered request asked for, its riders among them,
    /// and when it was given up.
    pub(crate) asked: (Vec<K>, Instant),
    /// The rows that went unanswered both ways.
    pub(crate) silent: Vec<K>,
    /// The properties that went unanswered both ways, of rows that didn't.
    pub(crate) mute: Vec<(K, Asked)>,
    /// The rows not come to, or not settled, when the read ended, and those
    /// dropped as the proof after them went unanswered.
    pub(crate) unasked: Vec<K>,
    /// How many properties the unanswered request asked for, its riders'
    /// aside, when each of its rows answered alone.
    pub(crate) missed: Option<usize>,
    /// The most properties of one of those that it then answered in one
    /// ReadPropertyMultiple.
    pub(crate) served: usize,
}

impl<K: PartialEq> Found<K> {
    /// Whether the unanswered request asked for the row of `key`.
    pub(crate) fn asked_for(&self, key: &K) -> bool {
        self.asked.0.contains(key)
    }
}

/// What a read by [`read`] came to.
#[derive(Debug)]
pub(crate) struct Isolated<K> {
    /// The rows read. [`Batched::stopped`] is set when the device is
    /// silent, or when the client's own failure ended the read; and
    /// [`Batched::by_rpm`] and [`Batched::by_rp`] say how its batches were
    /// read, not the rows asked alone.
    pub(crate) read: Batched<K>,
    /// What was found of an unanswered request, if one was.
    pub(crate) found: Option<Found<K>>,
}

/// The way to the device the asks go to.
pub(crate) struct Way<'a, T: TransportPort + 'static> {
    client: &'a BACnetClient<T>,
    limits: &'a RequestLimits,
    device: &'a DeviceAddress,
    /// As it was found first: what a poll asks for together goes by that
    /// one, until a request goes unanswered.
    path: Station,
    tries: Tries,
    /// What proves that the device is the one the rows are read of.
    proof: Option<Proof>,
}

impl<'a, T: TransportPort + 'static> Way<'a, T> {
    /// The way to the device at `device`, whose requests have to be sent as
    /// often as `tries` say.
    ///
    /// # Errors
    ///
    /// No way there is known; nothing is sent.
    pub(crate) async fn to(
        client: &'a BACnetClient<T>,
        limits: &'a RequestLimits,
        device: &'a DeviceAddress,
        tries: &'a Tries,
    ) -> Result<Self, Error> {
        Ok(Self {
            client,
            limits,
            device,
            path: path_to(client, device).await?,
            tries: tries.clone(),
            proof: None,
        })
    }

    /// The same way, to the device of `proof` only: no row is read without
    /// it, every probe asks for it ([`ProbeEnd::Proved`]), and what other
    /// answers teach of the attempts waits for it.
    pub(crate) fn proving(self, proof: Proof) -> Self {
        Self {
            proof: Some(proof),
            tries: self.tries.proving(),
            ..self
        }
    }

    /// Where requests go by `path`.
    fn by<'p>(&'p self, path: &'p Station) -> To<'p> {
        To {
            device: self.device,
            path,
            proof: self.proof,
        }
    }

    /// The path to the device as it was found first.
    pub(crate) fn path(&self) -> &Station {
        &self.path
    }

    /// As many attempts as the device's requests need.
    pub(crate) fn needed(&self) -> Attempts {
        Attempts::Most(self.tries.needed())
    }

    /// The limits, and what learns from a request sent with `attempts`.
    fn sending(&self, attempts: Attempts) -> Sending<'_> {
        (self.limits, Some((&self.tries, attempts)))
    }

    /// One ReadProperty, sent with `attempts`. Its value has no proof.
    pub(crate) async fn ask<K>(&self, ask: &Ask<K>, attempts: Attempts) -> Reply {
        let (property, index) = ask.property;
        // Its turn may come minutes later, and another way be known by then.
        let request = || async {
            let path = path_to(self.client, self.device).await?;
            let read = self.client;
            read.read_property(&path, ask.object, property, index).await
        };
        match send(self.sending(attempts), self.device, None, request).await {
            // The client's owned value becomes the row's without a copy.
            Ok(ack) => Reply::Answer(Ok(Bytes::from(ack.property_value))),
            Err(error) if unreachable(&error) => Reply::Nothing(error),
            Err(error) if failed_locally(&error) => Reply::Failed(error),
            Err(error) => Reply::Answer(Err(PropertyError::from(error))),
        }
    }

    /// The way's `proof`, asked for alone with `attempts`: whether it held.
    ///
    /// # Errors
    ///
    /// The device's silence, or the client's own failure.
    async fn prove(&self, proof: Proof, attempts: Attempts) -> Result<Proved, Error> {
        // As for any ask.
        let request = || async {
            let path = path_to(self.client, self.device).await?;
            proof.read(self.client, &path).await
        };
        let sending = self.sending(attempts);
        proof.came(sending, send(sending, self.device, None, request).await)
    }

    /// Whether the device is there, after a request that asked for `asked`
    /// went unanswered: as many of `probes` as it says, one after another,
    /// until one is answered. On a way that proves its device each is the
    /// proof.
    pub(crate) async fn probe<K: Copy + PartialEq>(
        &self,
        probes: &Probes<K>,
        asked: impl Fn(&K) -> bool,
    ) -> Probed<K> {
        let mut targets = probes.in_order(probes.question_first(&asked), asked);
        if let (Some(question), [only]) = (probes.question, &targets[..])
            && probes.unheard.contains(&only.key)
        {
            targets.push(question.ask);
        }
        self.probe_each(probes, targets).await
    }

    /// Ask for `targets`, those of `probes`, or as often for the way's proof
    /// if it has one, until one is answered.
    async fn probe_each<K: Copy>(&self, probes: &Probes<K>, targets: Vec<Ask<K>>) -> Probed<K> {
        let mut missed = Vec::new();
        let mut last = None;
        if let Some(proof) = self.proof {
            for lost in 0..probes.count {
                let attempts = match probes.in_full && lost + 1 == probes.count {
                    true => Attempts::InOne,
                    false => self.needed(),
                };
                let end = match self.prove(proof, attempts).await {
                    Ok(proved) => ProbeEnd::Proved(proved),
                    Err(error) if unreachable(&error) => {
                        last = Some(error);
                        continue;
                    }
                    Err(error) => ProbeEnd::Failed(error),
                };
                return Probed { missed, lost, end };
            }
            return Probed {
                missed,
                lost: probes.count,
                end: ProbeEnd::Silent(last),
            };
        }
        let lost = 0;
        for (n, target) in targets.iter().enumerate() {
            let attempts = match probes.in_full && n + 1 == targets.len().min(probes.count) {
                true => Attempts::InOne,
                false => self.needed(),
            };
            let end = match self.ask(target, attempts).await {
                Reply::Answer(value) => ProbeEnd::Answered(target.key, value),
                Reply::Failed(error) => ProbeEnd::Failed(error),
                Reply::Nothing(error) => {
                    missed.push(target.key);
                    last = Some(error);
                    continue;
                }
            };
            return Probed { missed, lost, end };
        }
        let end = ProbeEnd::Silent(last);
        Probed { missed, lost, end }
    }

    /// One ReadPropertyMultiple for `batch`, sent with `attempts`. If the
    /// device fails it as a whole the way's proof, if it has one, is asked
    /// alone: an error given back is the batch's own.
    ///
    /// # Errors
    ///
    /// The device's, the way's or the client's failure of the request.
    pub(crate) async fn batch<K: Copy>(
        &self,
        batch: &[BatchRow<K>],
        attempts: Attempts,
    ) -> Result<Told<K>, Error> {
        // An ask since the poll began may have found another way.
        let path = path_to(self.client, self.device).await?;
        let sending = self.sending(attempts);
        proof::batch(self.client, sending, self.by(&path), batch, None).await
    }

    /// Read `rows` a row at a time, as a batch is whose answer is too large
    /// ([`super::read`]), by ReadPropertyMultiple while `rpm` holds, up to the
    /// first request left unanswered ([`Batched::unanswered`]). Each request
    /// is sent with `attempts`. If
    /// rows read one property at a time wait for their proof then, it ended
    /// before the first of those.
    ///
    /// # Errors
    ///
    /// As [`super::read`].
    pub(crate) async fn each<K: Copy>(
        &self,
        rows: &[BatchRow<K>],
        room: Room,
        (rpm, attempts): (bool, Attempts),
    ) -> Result<Batched<K>, Error> {
        let mut rows = rows.to_vec();
        for row in rows.iter_mut().filter(|row| row.one_by_one > 0) {
            row.cut = Cut::Before;
        }
        let path = path_to(self.client, self.device).await?;
        let to = self.by(&path);
        let sending = self.sending(attempts);
        let read = read_within(self.client, sending, to, room, &rows, rpm, &NEVER_STOPPED).await;
        let mut read = read?;
        read.gives_up();
        Ok(read)
    }
}

/// Read `rows` of the device at `device` as [`super::read`] does, in
/// batches within its `room`, and go on past a request it leaves
/// unanswered: `probes` are the targets that tell whether it is there.
///
/// # Errors
///
/// As [`super::read`].
pub(crate) async fn read<K: Copy + PartialEq, T: TransportPort + 'static>(
    way: &Way<'_, T>,
    room: Room,
    rows: &[BatchRow<K>],
    rpm: bool,
    probes: &Probes<K>,
) -> Result<Isolated<K>, Error> {
    read_with(way, room, rows, (rpm, Attempts::Budget), probes).await
}

/// [`read`], each request before an unanswered one sent with `attempts`.
///
/// # Errors
///
/// As [`super::read`].
pub(crate) async fn read_with<K: Copy + PartialEq, T: TransportPort + 'static>(
    way: &Way<'_, T>,
    room: Room,
    rows: &[BatchRow<K>],
    (rpm, attempts): (bool, Attempts),
    probes: &Probes<K>,
) -> Result<Isolated<K>, Error> {
    let to = way.by(&way.path);
    let poll = way.tries.of_a_poll();
    let sending = (way.limits, Some((&poll, attempts)));
    let read = read_within(way.client, sending, to, room, rows, rpm, &NEVER_STOPPED).await;
    let throughout = |read: &Batched<K>| read.stopped.is_none() && read.unproven.is_none();
    let answered = read.as_ref().is_ok_and(throughout);
    way.tries.learn(&poll, answered);
    let mut read = read?;
    let Some(unanswered) = read.unanswered.take() else {
        return Ok(Isolated { read, found: None });
    };
    // What the unanswered request already says of its first row.
    let before = if unanswered.rpm {
        Before {
            whole: unanswered.rows == 1,
            ..Before::default()
        }
    } else if unanswered.rows == 0 {
        // It asked for the proof alone.
        Before::default()
    } else {
        let partial = std::mem::take(&mut read.partial);
        let part = partial.then(|| read.rows.pop()).flatten();
        Before {
            read: part.and_then(|(_, rows)| rows.ok()).unwrap_or_default(),
            asked: true,
            ..Before::default()
        }
    };
    let rpm = rpm && !read.refused_rpm;
    let left = &rows[unanswered.from..];
    let failed = (unanswered.rows, unanswered.rpm);
    Ok(go_on(way, (room, rpm), read, (left, failed), before, probes).await)
}

/// Read `row` alone after a request for it went unanswered: `whole` when
/// that was one request for all it reads, and otherwise a ReadProperty of
/// one of its properties, no matter which. `probes` tell whether the device
/// is there.
pub(crate) async fn row<K: Copy + PartialEq, T: TransportPort + 'static>(
    way: &Way<'_, T>,
    row: &BatchRow<K>,
    whole: bool,
    probes: &Probes<K>,
) -> Isolated<K> {
    let before = Before {
        whole,
        // Which one it was is known if there is no other.
        asked: !whole && row.wanted.len() == 1,
        ..Before::default()
    };
    let rows = std::slice::from_ref(row);
    let left = (rows, (1, whole));
    go_on(
        way,
        (Room::default(), whole),
        Batched::none(),
        left,
        before,
        probes,
    )
    .await
}

/// Go on after a request went unanswered, that for the first `failed.0`
/// rows of `left`, a ReadPropertyMultiple when `failed.1`: with the probes,
/// and, one of them answered, the rows of `left` one at a time. `before` is
/// what is known of the first of them, and `read` what was read already.
async fn go_on<K: Copy + PartialEq, T: TransportPort + 'static>(
    way: &Way<'_, T>,
    (room, rpm): (Room, bool),
    mut read: Batched<K>,
    (left, failed): (&[BatchRow<K>], (usize, bool)),
    mut before: Before,
    probes: &Probes<K>,
) -> Isolated<K> {
    let batch = &left[..failed.0];
    let given_up = Instant::now();
    let asked = |key: &K| batch.iter().any(|row| row.key == *key);
    // The request may have been the proof that open rows waited for, or had
    // it as every ReadPropertyMultiple does.
    let mut dropped = match batch.is_empty() || failed.1 {
        true => read.drop_open(),
        false => Vec::new(),
    };
    let probed = way.probe(probes, asked).await;
    if probed.lost > 0 {
        dropped.extend(read.drop_open());
        if !before.read.is_empty() {
            // Nor does the part of a row read before count: it is read anew.
            before = Before::default();
        }
    }
    // The device is there, by the answer to this target or by its proof.
    let there = match &probed.end {
        ProbeEnd::Answered(key, _) => Some(Some(*key)),
        ProbeEnd::Proved(Ok(())) => {
            read.holds();
            Some(None)
        }
        ProbeEnd::Proved(Err(unproven)) => {
            read.fails(*unproven);
            None
        }
        ProbeEnd::Silent(_) | ProbeEnd::Failed(_) => None,
    };
    let mut found = Found {
        probed: vec![probed],
        asked: (batch.iter().map(|row| row.key).collect(), given_up),
        silent: Vec::new(),
        mute: Vec::new(),
        unasked: Vec::new(),
        missed: None,
        served: 0,
    };
    if let Some(there) = there {
        let silent = read.stopped.take();
        let mut rest = Rest {
            way,
            rpm,
            room: room.row,
            unanswered: 0,
            found: &mut found,
            proven: (0, 0),
            served: 0,
        };
        let mut all = rest.rows(&mut read, left, before, failed.0).await;
        read.answered = read.answered.max(rest.served);
        let served = rest.served;
        let open = read.is_open();
        if rest.unproven() || open {
            // First what the device answered just now, and last what it
            // didn't since.
            let rank = |key: &K, silent: &[K]| match Some(*key) == there {
                true => 0,
                false => 1 + usize::from(asked(key) || silent.contains(key)),
            };
            let was_question = there.is_some_and(|key| probes.is_question(&key));
            let probes = (probes, was_question);
            let there = rest.prove(&mut read, silent, probes, rank).await;
            all &= there || !open;
        }
        found.served = served;
        if all && failed.1 {
            found.missed = Some(size(batch));
        }
    }
    read.drop_open();
    if read.unproven.is_some() {
        // That is said of every row not read.
        found.unasked.clear();
    } else if read.stopped.is_none() {
        found.unasked.append(&mut dropped);
    }
    if read.unproven == Some(Unproven::Refuted) {
        // What was found was found of the device that isn't there any more.
        found.silent.clear();
        found.mute.clear();
        (found.missed, found.served) = (None, 0);
    }
    Isolated {
        read: read.settled(),
        found: Some(found),
    }
}

/// What is known of a row before it is asked alone.
#[derive(Default)]
struct Before {
    /// A ReadPropertyMultiple of the row alone went unanswered.
    whole: bool,
    /// Its properties read so far, by ReadProperty.
    read: Vec<RawRow>,
    /// The next property went unanswered by ReadProperty.
    asked: bool,
}

/// How a row asked alone ended.
enum Alone {
    /// Read, and whether that is all it reads: a property left unanswered
    /// has no value, and one not come to isn't there.
    Read(Result<Vec<RawRow>, Missing>, bool),
    /// Unanswered both ways.
    Silent,
    /// The read ended before it was settled.
    Unsettled,
    /// The device answered, and the proof didn't hold.
    Unproven(Unproven),
    /// The client or its link failed a request itself.
    Failed(Error),
}

/// The rows left after an unanswered request, asked one at a time.
struct Rest<'a, K, T: TransportPort + 'static> {
    way: &'a Way<'a, T>,
    /// The device takes ReadPropertyMultiple.
    rpm: bool,
    /// The most properties a row asks for in one: as the device's room
    /// has it, and below what a row of this read left unanswered whole
    /// though each of its properties answered.
    room: usize,
    /// The asks left unanswered so far.
    unanswered: usize,
    found: &'a mut Found<K>,
    /// How many of the silent rows and properties found the device has
    /// answered something after.
    proven: (usize, usize),
    /// The most properties of a row that it answered in one
    /// ReadPropertyMultiple.
    served: usize,
}

impl<K: Copy + PartialEq, T: TransportPort + 'static> Rest<'_, K, T> {
    /// Whether the read has left as many asks unanswered as it may.
    fn spent(&self) -> bool {
        self.unanswered >= MOST_UNANSWERED
    }

    /// The device answered an ask: it was there while those before went
    /// unanswered. With a proof to give, only an answer with that says so.
    fn answered(&mut self, proven: bool) {
        if proven || self.way.proof.is_none() {
            self.proven = (self.found.silent.len(), self.found.mute.len());
        }
    }

    /// When a value came, now, for a read with a proof ([`Batched::came`]).
    fn came(&self) -> Option<When> {
        self.way.proof.is_some().then(when)
    }

    /// Whether anything was found silent since that last answer.
    fn unproven(&self) -> bool {
        self.proven != (self.found.silent.len(), self.found.mute.len())
    }

    /// Find out whether the device is there still, by `probes` from the
    /// question or not, the targets in the order of `rank`, before anything
    /// it answered nothing after counts as silent, or any open row as read.
    /// If it isn't, or can't be told, that is taken back, and the read ends as
    /// unfinished: `stopped` is why, for a silent device. Whether it is.
    async fn prove<R: Ord>(
        &mut self,
        read: &mut Batched<K>,
        stopped: Option<Error>,
        (probes, question_first): (&Probes<K>, bool),
        rank: impl Fn(&K, &[K]) -> R,
    ) -> bool {
        // The client's own failure ended the read: a probe would fail too.
        // Or another device answered, or one that says nothing of itself.
        if read.stopped.is_none() && read.unproven.is_none() {
            let silent = &self.found.silent;
            let targets = probes.in_order(question_first, |key| rank(key, silent));
            let probed = self.way.probe_each(probes, targets).await;
            let there = match &probed.end {
                ProbeEnd::Answered(..) | ProbeEnd::Proved(Ok(())) => true,
                ProbeEnd::Proved(Err(unproven)) => {
                    read.fails(*unproven);
                    false
                }
                ProbeEnd::Silent(_) => {
                    read.stopped = stopped;
                    false
                }
                ProbeEnd::Failed(_) => false,
            };
            // The first of them was to prove the open rows.
            let lost = probed.lost > 0;
            self.found.probed.push(probed);
            if there {
                if lost {
                    self.found.unasked.extend(read.drop_open());
                }
                read.holds();
                return true;
            }
        }
        let mut back = self.found.silent.split_off(self.proven.0);
        let mute = self.found.mute.split_off(self.proven.1);
        back.extend(mute.into_iter().map(|(key, _)| key));
        read.rows.retain(|(key, _)| !back.contains(key));
        back.extend(read.drop_open());
        if read.stopped.is_some() {
            self.found.unasked.clear();
        } else {
            self.found.unasked.append(&mut back);
        }
        false
    }

    /// Ask `rows`, the first of which are the unanswered request's
    /// `failed`; `before` is what that says of the first. Whether each of
    /// those answered alone, all it reads.
    async fn rows(
        &mut self,
        read: &mut Batched<K>,
        rows: &[BatchRow<K>],
        before: Before,
        failed: usize,
    ) -> bool {
        let started_rpm = self.rpm;
        let mut before = Some(before);
        let mut all = true;
        for (at, row) in rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.one_by_one > 0)
        {
            let mut whole = false;
            if self.spent() {
                self.found.unasked.push(row.key);
            } else {
                match self.row(read, row, before.take().unwrap_or_default()).await {
                    Alone::Read(values, complete) => {
                        whole = complete;
                        read.rows.push((row.key, values));
                    }
                    Alone::Silent => self.found.silent.push(row.key),
                    Alone::Unsettled => self.found.unasked.push(row.key),
                    Alone::Unproven(unproven) => {
                        read.fails(unproven);
                        all = false;
                        break;
                    }
                    Alone::Failed(error) => {
                        read.stopped = Some(error);
                        all = false;
                        break;
                    }
                }
            }
            all &= whole || at >= failed;
        }
        read.refused_rpm |= started_rpm && !self.rpm;
        all
    }

    /// Ask `row` alone, the next of those `read`: `before` is what is known
    /// of it.
    async fn row(&mut self, read: &mut Batched<K>, row: &BatchRow<K>, before: Before) -> Alone {
        let mut whole = before.whole;
        let fits = row.is_whole(self.room);
        if self.rpm && fits && !whole {
            match self
                .way
                .batch(std::slice::from_ref(row), self.way.needed())
                .await
            {
                Ok(Told::Rows(mut rows)) => {
                    self.answered(true);
                    read.holds();
                    read.came = self.came();
                    self.served = self.served.max(row.wanted.len());
                    let values = rows.pop().map_or(Err(Missing), |(_, values)| values);
                    return Alone::Read(values, true);
                }
                Ok(Told::Unproven(unproven)) => return Alone::Unproven(unproven),
                // It failed the row's request, but may be gone since; and no
                // proof came after the open rows.
                Ok(Told::ProofLost(_)) => {
                    self.unanswered += 1;
                    self.found.unasked.extend(read.drop_open());
                    return Alone::Unsettled;
                }
                // Nor did it answer the proof with that.
                Err(error) if unreachable(&error) => {
                    self.unanswered += 1;
                    self.found.unasked.extend(read.drop_open());
                    whole = true;
                }
                Err(error) if failed_locally(&error) => return Alone::Failed(error),
                // Answered, and as for any batch failed so, ReadProperty
                // is next.
                Err(error) => {
                    self.answered(true);
                    read.holds();
                    self.rpm &= rpm_failure(&error) != RpmFailure::Refused;
                }
            }
        }
        read.opens(read.rows.len(), self.way.proof.is_some());
        // All it reads when its request may be too large, and otherwise as
        // much as one read by ReadProperty reads.
        let count = if whole || (self.rpm && !fits) {
            row.wanted.len()
        } else {
            row.one_by_one
        };
        let asked = before.asked.then_some(before.read.len());
        let mut values: Vec<_> = before.read.into_iter().map(Some).collect();
        values.resize_with(count, || None);
        // The watched property first, which says whether the object answers;
        // the values keep the order the row asks for them in.
        let watched = watched(&row.wanted[..count]);
        let order = std::iter::once(watched).chain((0..count).filter(|at| *at != watched));
        let mut complete = true;
        for at in order {
            if values[at].is_some() {
                continue;
            }
            // How often it went unanswered, in whichever way.
            let mut times = usize::from(whole) + usize::from(asked == Some(at));
            let property = row.wanted[at];
            let to = self.way.by(&self.way.path);
            if let Some(value) = to.proof_value(row.object, property) {
                values[at] = Some((property.0, Ok(value)));
                read.came = self.came();
                continue;
            }
            let ask = Ask {
                key: row.key,
                object: row.object,
                property,
            };
            let value = loop {
                if self.spent() {
                    // The watched property alone makes a reading.
                    return match values[watched].is_some() {
                        true => Alone::Read(Ok(values.into_iter().flatten().collect()), false),
                        false => Alone::Unsettled,
                    };
                }
                match self.way.ask(&ask, self.way.needed()).await {
                    Reply::Answer(value) => {
                        self.answered(false);
                        read.came = self.came();
                        break value;
                    }
                    Reply::Failed(error) => return Alone::Failed(error),
                    Reply::Nothing(_) => {
                        self.unanswered += 1;
                        times += 1;
                    }
                }
                if times >= 2 {
                    if at == watched {
                        return Alone::Silent;
                    }
                    self.found.mute.push((row.key, property));
                    complete = false;
                    break Err(PropertyError::NoValue);
                }
            };
            values[at] = Some((property.0, value));
        }
        if whole && complete {
            // Each property answered: the row's own request was too large,
            // and so is any as large.
            self.room = self.room.min(row.wanted.len() - 1);
        }
        Alone::Read(Ok(values.into_iter().flatten().collect()), complete)
    }
}

/// The place of the property a row is read for among those it asks for: an
/// object's Present_Value, if that is one, and otherwise the first.
fn watched(wanted: &[Asked]) -> usize {
    let value = (PropertyIdentifier::PRESENT_VALUE, None);
    wanted.iter().position(|asked| *asked == value).unwrap_or(0)
}
