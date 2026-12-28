//! What another claim to an instance does to the place its handles were
//! given (#2824, #2833, #3268).
//!
//! A placement asks every address that claims the instance by then. The
//! device itself may claim it later: it was slow, or its I-Am was lost. So a
//! place keeps the [`Window`] of its placement, from when the resolution
//! began until the resolve wait after it, with the addresses asked. A claim
//! announced in that time at any other address **contests** the place: the
//! next handle or write asks again before it uses it. A claim announced
//! after the window contests nothing, as the handles' own rules judge the
//! place then ([`follow`](super::follow)); so does one that comes while a
//! write waits past the window's end.
//!
//! # How a claim is found
//!
//! The client writes a claim into its discovery table before it tells of it.
//! So a place is entered first and the table read after that
//! ([`Client::place_by_asking`]): a claim is in the table by then, or its
//! event finds the place.
//!
//! | The claim | contests the place |
//! |---|---|
//! | came while the claims were asked | as the placement ends: the table has it |
//! | came later in the window | by its event ([`Client::sweep`]), which nobody else can take without judging the places too |
//! | had its event lost in a burst of the table's changes | by the burst itself while the window is open, as anyone's claim may be in it. Noticed after the window, only if the table has another claim announced since the window began, or a network with steady bursts would have every write ask again |
//! | found no row in the full table | by the client's note of the drop ([`device_answer_dropped`]) |
//!
//! A station behind a router that announces another instance through another
//! router than its row names leaves no trace here: the table keeps the row
//! (#2823), and nothing tells of the claim (#3275). Nor does anything when
//! the device at a place has no row and announces itself as another one to a
//! full table.
//!
//! # What a change does
//!
//! Everything that changes a device takes its turn there by
//! [`Device::change_turn`]: it asks again where the place is contested,
//! waits for the turn, which may take long, and judges the place once more.
//! Contested meanwhile, it gives the turn back and starts over, once, having
//! used a place at the request rate, for which its account is charged. At the
//! second turn the table decides: another claim nobody asked ends it as
//! [`OpsError::Ambiguous`], with nothing sent, so steady claims can't keep
//! it going round. A burst with no such claim in the table doesn't end it.
//! A handle pinned to an address is judged by nothing here.
//!
//! The station itself may announce another instance while the change waits,
//! as another device has its address now. That has no window: at any time the
//! change starts over, and so asks the station which device it is; at the
//! second turn it ends as [`OpsError::NotConfirmed`] ([`Answer::Announced`]).
//! Only a row that differs from the one the place was judged by says so. A
//! device that turns the question of its name away may keep a row for another
//! instance, and is written to all the same. A row that went while the change
//! waited is no such word: it names no device, and with none there the place
//! stands for a change that doesn't wait too.
//!
//! # Where the judgement ends
//!
//! The turn is under the client's [`RequestLimits`](crate::limits::RequestLimits):
//! behind a router it is one at the path too (#3188). Nothing announced
//! after it is judged, and the low-level client may still
//!
//! - hold the request back: while a request made without a turn holds that
//!   path, as the renewal of a managed subscription does (#3241), for the
//!   least time between two requests, where the client has one set, and on a
//!   node with source Audit for a free slot and the node's database;
//! - send it again when no answer comes, to whichever station is at the
//!   address by then (#3279).

use std::cell::OnceCell;
use std::collections::HashMap;
use std::time::Instant;

use bacnet_client::discovery::DiscoveredDevice;
use bacnet_client::host::device_answer_dropped;
use bacnet_transport::port::TransportPort;
// The discovery table's clock, which is Tokio's: a paused test clock moves it.
use bacnet_transport::runtime_clock::now;
use bacnet_types::error::Error;

use super::confirm::Answer;
use super::first::Turn as Resolution;
use super::follow::{FollowKey, Followed, Joining, Place};
use super::{Device, DeviceAddress, Pin};
use crate::Station;
use crate::client::{Client, RESOLVE_WAIT, lock};
use crate::error::OpsError;
use crate::limits::Turn;

/// The time in which another claim contests a place, and the addresses
/// whose claims don't.
#[derive(Debug)]
pub(super) struct Window {
    /// When the resolution that made the place began.
    from: Instant,
    /// The resolve wait after it ended.
    until: Instant,
    /// The addresses it asked, the place's own among them.
    asked: Vec<DeviceAddress>,
}

/// An I-Am the client took in: from where, for which instance, and when.
pub(super) type Heard = (DeviceAddress, u32, Instant);

/// The discovery table's rows by their instance, with this client's network
/// number, read once when they are first needed: one sweep may judge every
/// place there is.
type Table = OnceCell<(Option<u16>, HashMap<u32, Vec<DiscoveredDevice>>)>;

/// What the discovery table's row at an address says: the instance there,
/// and when it last announced itself (never, for a row registered by hand).
pub(super) type Row = (u32, Option<Instant>);

/// Where a change goes ([`Device::change_turn`]).
#[derive(Debug)]
pub(super) struct Target {
    /// The device's address.
    pub(super) at: DeviceAddress,
    /// The place that says so, for a following handle, and the row there
    /// before that was judged.
    pub(super) place: Option<(Followed, Option<Row>)>,
}

impl<T: TransportPort + 'static> Client<T> {
    /// The window of a placement of `instance` at `address`, with what each
    /// claim `asked` answered, by a resolution that began at `since`; `None`
    /// for a row registered by hand, the application's own word, which no
    /// claim contests.
    async fn window(
        &self,
        instance: u32,
        address: &DeviceAddress,
        asked: &[(DeviceAddress, Answer)],
        since: Instant,
    ) -> Option<Window> {
        if self.registered(address, instance).await {
            return None;
        }
        Some(Window {
            from: since,
            until: now() + self.resolve_wait().unwrap_or(RESOLVE_WAIT),
            asked: asked.iter().map(|(at, _)| at.clone()).collect(),
        })
    }

    /// Place `key`'s instance (named on `named`) where its claims, asked,
    /// say it is ([`resolve_claims`](Self::resolve_claims)): for a new
    /// handle, a write through a contested place and a watch hub alike. The
    /// place comes back contested when another address claimed the instance
    /// while they were asked.
    ///
    /// # Errors
    ///
    /// Those of [`resolve_claims`](Self::resolve_claims) and
    /// [`place_confirmed`](Self::place_confirmed).
    pub(super) async fn place_by_asking(
        &self,
        (key, named): (FollowKey, Option<u16>),
        live: Option<(DeviceAddress, Option<Answer>)>,
        (turn, since): (&mut Resolution, Instant),
    ) -> Result<Followed, OpsError> {
        let (address, asked) = self
            .resolve_claims((key, named), live, (turn, since))
            .await?;
        let window = self.window(key.1, &address, &asked, since).await;
        let place = self.place_confirmed(key, address, &asked, window)?;
        // Only now that the place is entered: the event of a claim the table
        // doesn't have yet finds it.
        self.look_at(key, &place);
        Ok(place)
    }

    /// Place `key`'s instance (named on `named`) again, for a write through
    /// handles whose place `own` is contested, as a new handle is placed,
    /// under the instance's turn: it never moves the handles. The place it
    /// found, which is `own` unless the follow table dropped that and took
    /// another since.
    ///
    /// # Errors
    ///
    /// As a new handle's placement: [`OpsError::Ambiguous`] when another
    /// address answers as the instance too, [`OpsError::NotConfirmed`] when
    /// the device at the handles' place doesn't.
    pub(super) async fn reconfirm(
        &self,
        (key, named): (FollowKey, Option<u16>),
        own: &Followed,
    ) -> Result<Followed, OpsError> {
        let since = now();
        let mut turn = self.resolving(key).await;
        self.share(key, own);
        match self.joining(key).await {
            Joining::Join(place) => Ok(place),
            Joining::Ask(live) => {
                self.place_by_asking((key, named), live, (&mut turn, since))
                    .await
            }
        }
    }

    /// Judge `key`'s `place`, which a handle or a write is about to use, by
    /// what the client heard and by the discovery table itself.
    pub(super) fn look_at(&self, key: FollowKey, place: &Followed) {
        self.sweep();
        self.judge(key, place, None, &Table::new());
    }

    /// Judge every live place by the I-Ams `heard` since the last time;
    /// `missed`: others may have been lost.
    pub(super) fn contest(&self, heard: &[Heard], missed: bool) {
        let places: Vec<(FollowKey, Followed)> = lock(&self.shared.follows)
            .iter()
            .filter_map(|(key, place)| Some((*key, place.upgrade()?)))
            .collect();
        let table = Table::new();
        for (key, place) in places {
            self.judge(key, &place, Some((heard, missed)), &table);
        }
    }

    /// Clear the confirmation of `key`'s `place` when another claim contests
    /// it ([module docs](self)), by the `news` since the last time (the
    /// I-Ams heard, and whether others were missed), or, with none, by the
    /// table alone. A window that is over ends here, once the table shows no
    /// claim announced in it: the client writes one there before it tells
    /// of it.
    ///
    /// Of the I-Ams the table dropped, one in the window goes unseen when
    /// the client sent another Who-Is for the instance after it, and another
    /// was dropped since, before anything judged the place.
    fn judge(
        &self,
        key: FollowKey,
        place: &Followed,
        news: Option<(&[Heard], bool)>,
        table: &Table,
    ) {
        let mut place = lock(place);
        let Some(window) = place.window.as_ref().filter(|_| place.confirmed) else {
            return;
        };
        let over = now() > window.until;
        let in_table = |until| !self.unasked(key, window, until, table).is_empty();
        let (heard, missed) = news.unwrap_or((&[], false));
        let contested = heard.iter().any(|(at, instance, when)| {
            (window.from..=window.until).contains(when)
                && self.is_another(key, window, (at, *instance))
        }) || self.dropped(key, window)
            || match (missed, over) {
                (true, false) => true,
                // Whose I-Am was lost isn't known, nor when it came.
                (true, true) => in_table(None),
                (false, _) => (over || news.is_none()) && in_table(Some(window.until)),
            };
        if contested {
            tracing::debug!(
                "device {}, placed at {}, may be claimed elsewhere too: its next handle or \
                 write asks again",
                key.1,
                place.at
            );
            place.confirmed = false;
        } else if over {
            place.window = None;
        }
    }

    /// Whether `instance`, claimed at `at`, is `key`'s, and the claim none
    /// of those `window` asked.
    fn is_another(
        &self,
        (network, own): FollowKey,
        window: &Window,
        (at, instance): (&DeviceAddress, u32),
    ) -> bool {
        // As named before the client learned its own network's number, maybe.
        let network = self.scope(network);
        let asked = |asked: &DeviceAddress| self.localized(asked.clone()) == *at;
        instance == own
            && network.is_none_or(|network| at.network() == network)
            && !window.asked.iter().any(asked)
    }

    /// The addresses `table` has claiming `key`'s instance by an I-Am since
    /// `window` began, up to `until` if given, that weren't asked.
    fn unasked(
        &self,
        key: FollowKey,
        window: &Window,
        until: Option<Instant>,
        table: &Table,
    ) -> Vec<DeviceAddress> {
        let (own, claims) = table.get_or_init(|| {
            let (own, rows) = self.low_level().localized_device_snapshot();
            let mut claims: HashMap<u32, Vec<DiscoveredDevice>> = HashMap::new();
            for row in rows {
                let instance = row.object_identifier.instance_number();
                claims.entry(instance).or_default().push(row);
            }
            (own, claims)
        });
        let announced = |row: &DiscoveredDevice| {
            row.last_announced
                .is_some_and(|at| at >= window.from && until.is_none_or(|until| at <= until))
        };
        let rows = claims.get(&key.1).into_iter().flatten();
        rows.filter(|row| announced(row))
            .filter_map(|row| Some(DeviceAddress::of(row)?.localized(*own)))
            .filter(|at| self.is_another(key, window, (at, key.1)))
            .collect()
    }

    /// Whether the full discovery table dropped a claim to `key`'s instance
    /// in `window`: of no known address, and no event tells of it (#2833).
    fn dropped(&self, (_, instance): FollowKey, window: &Window) -> bool {
        device_answer_dropped(self.low_level(), instance, &(window.from..=window.until))
    }

    /// `key`'s `place` is at `to` now, whose device said so itself. In the
    /// window of its placement the claims nobody asked contest it there too.
    pub(super) fn moved_place(&self, key: FollowKey, place: &mut Place, to: &DeviceAddress) {
        place.at = to.clone();
        place.window = place.window.take().filter(|window| now() <= window.until);
        if let Some(window) = &mut place.window {
            window.asked.push(to.clone());
        }
        place.confirmed = place
            .window
            .as_ref()
            .is_none_or(|window| self.unasked(key, window, None, &Table::new()).is_empty());
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// Where a change goes ([`write_target`](Self::write_target)), the
    /// station there, and the device's turn, with the place still
    /// uncontested as the turn comes ([module docs](self)): what each write
    /// and command of a handle begins with. Contested while it waited, or
    /// moved by a read through another handle, or with the device there
    /// announced as another, it gives the turn back, since asking may take
    /// it, and starts over, once.
    ///
    /// # Errors
    ///
    /// With nothing of the change sent: those of
    /// [`write_target`](Self::write_target), of the wait for the turn as a
    /// request there fails, and of [`undisputed`](Self::undisputed).
    pub(super) async fn change_turn(&self) -> Result<(Target, Station, Turn), OpsError> {
        let mut last = false;
        loop {
            let to = self.write_target().await?;
            let turned = self.turn_at(&to.at).await;
            let (path, turn) = self.change_sent(&to.at, turned).await?;
            if self.undisputed(&to, last).await? {
                return Ok((to, path, turn));
            }
            last = true;
        }
    }

    /// `turn`, in which a change went `to` its device, for the change's next
    /// request, kept meanwhile with the path there: no other of ours goes to
    /// the device between the two, nor to its network behind a router, where
    /// one a silent device doesn't answer takes long. With the change half
    /// done it doesn't start over: it ends as the second turn of
    /// [`change_turn`](Self::change_turn) does.
    ///
    /// # Errors
    ///
    /// With nothing of this request sent: [`OpsError::Together`] once the
    /// time of the requests kept [`together`](Self::together) is over, and
    /// those of [`undisputed`](Self::undisputed).
    #[cfg(feature = "sc-tls")]
    pub(super) async fn next_turn(&self, to: &Target, turn: Turn) -> Result<Turn, OpsError> {
        let kept = self.client.limits().again_keeping_path(turn).await;
        let kept = self.change_sent(&to.at, kept.map_err(Error::from)).await?;
        self.undisputed(to, true).await?;
        Ok(kept)
    }

    /// Whether a change may go `to` its device now that it has its turn:
    /// the device there announced itself as no other since the place was
    /// judged, the place is still there, and no claim contests it.
    /// Otherwise `false`, to start over; at the `last` turn, what the table
    /// shows decides. Sends nothing.
    ///
    /// # Errors
    ///
    /// At the `last` turn: [`OpsError::NotConfirmed`] when the device there
    /// announced itself as another; [`OpsError::Ambiguous`] when another
    /// address claims the instance that wasn't asked, or a read through
    /// another handle moved the place there; [`OpsError::TableFull`] when the
    /// discovery table had no room for such a claim, so that nothing names
    /// its address.
    async fn undisputed(&self, to: &Target, last: bool) -> Result<bool, OpsError> {
        let (
            Pin::Follows {
                instance, network, ..
            },
            Some((place, before)),
        ) = (&self.pin, &to.place)
        else {
            return Ok(true);
        };
        let (client, instance) = (&self.client, *instance);
        // Only another word than the one judged: a device that names itself
        // to nobody may keep a row for another instance, and was asked.
        let row = client.row_at(&to.at).await;
        if let Some((other, _)) = row.filter(|(there, _)| *there != instance && row != *before) {
            if !last {
                return Ok(false);
            }
            let said = Some(Answer::Announced(other));
            return Err(Box::pin(self.not_confirmed(to.at.clone(), said)).await);
        }
        let key = client.key(*network, instance);
        client.look_at(key, place);
        let place = lock(place);
        let (at, here) = (
            client.localized(to.at.clone()),
            client.localized(place.at.clone()),
        );
        if place.confirmed && at == here {
            return Ok(true);
        }
        if !last {
            return Ok(false);
        }
        let mut candidates = place.window.as_ref().map_or_else(Vec::new, |window| {
            client.unasked(key, window, None, &Table::new())
        });
        candidates.extend([at, here]);
        candidates.sort();
        candidates.dedup();
        if candidates.len() > 1 {
            return Err(OpsError::Ambiguous {
                instance,
                candidates,
            });
        }
        match place
            .window
            .as_ref()
            .is_some_and(|window| client.dropped(key, window))
        {
            true => Err(OpsError::TableFull { instance }),
            false => Ok(true),
        }
    }

    /// `result`, a change's request to `at`, or its wait for the turn
    /// there, as the call fails: one that found no route was not sent, and a
    /// following handle's device is not confirmed there: a write never goes
    /// elsewhere on its own (#2795).
    pub(super) async fn change_sent<R>(
        &self,
        at: &DeviceAddress,
        result: Result<R, Error>,
    ) -> Result<R, OpsError> {
        if self.follows() && matches!(result, Err(Error::UnknownDevice { .. })) {
            return Err(self.not_confirmed(at.clone(), None).await);
        }
        result.map_err(|error| self.failed_at(at, error))
    }
}
