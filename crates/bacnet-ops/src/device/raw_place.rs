//! A device named by its instance, placed by a front end that holds a
//! low-level client and no [`Client`](crate::Client) (#2824): the CLI's
//! one-shot commands, the TUI's command bar and the write desk's revert of
//! an entry kept by instance. The rule is a handle's first placement's,
//! with nothing remembered but rows registered by hand: unless such a row
//! claims the instance, one Who-Is for it goes out first (when the caller
//! may send one) and its answers are given the settle time, then every
//! claim is asked which device answers there, all at once, and the answers
//! decide ([`placed`]). A claim that comes while they are asked leaves it
//! ambiguous, asked nothing more (#3268); one that comes later is found by
//! [`Placement::uncontested`], for a caller that waits before it uses the
//! place. The desk's revert calls it; the CLI and the TUI's command bar don't
//! yet, though a person confirms their writes after the placement (#3280).

use std::time::{Duration, Instant};

use bacnet_client::client::{BACnetClient, DeviceEventKind};
use bacnet_client::discovery::DiscoveredDevice;
use bacnet_client::host::{device_answer_dropped, device_table_full_for};
use bacnet_services::who_is::DeviceInstanceRange;
use bacnet_transport::port::TransportPort;
use bacnet_transport::runtime_clock::now;
use tokio::sync::broadcast::error::RecvError;

use super::DeviceAddress;
use super::confirm::{Answer, every, identify, over_cap, placed};
use super::resolve::SETTLE;
use crate::client::Scope;
use crate::error::{OpsError, said};
use crate::limits::RequestLimits;

/// Where [`place_instance`] sends its one Who-Is, and how long it waits for
/// a first answer when no address claims the instance.
#[derive(Debug, Clone)]
pub struct Look {
    /// Where the Who-Is goes.
    pub scope: Scope,
    /// The wait for a first answer when no address claims the instance.
    /// With the discovery table full, an answer later than 30 seconds after
    /// the Who-Is takes no row there, as for
    /// [`Client::with_resolve_wait`](crate::Client::with_resolve_wait).
    pub wait: Duration,
}

/// A front end's check of each address claiming the instance, run by
/// [`place_instance`] once the claims are settled and before anything is
/// asked there: why the address may not be asked, if it may not (MCP's
/// policy). `&|_| None` lets every claim be asked.
pub type Gate<'a> = &'a (dyn Fn(&DeviceAddress) -> Option<String> + Sync);

/// A claim a front end's [`Gate`] refused: [`place_instance`] asked nothing
/// there, nor at any other claim, unless this one came only while those were
/// asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withheld {
    /// The first claim refused, in address order.
    pub at: DeviceAddress,
    /// Why, as the gate said.
    pub why: String,
}

/// What [`place_instance`] found.
#[derive(Debug)]
pub struct Placement {
    /// Each claim, with what its device answered, or was known to say (a
    /// row registered by hand); empty when none was asked.
    pub asked: Vec<(DeviceAddress, Answer)>,
    /// Where the device is, or why it isn't placed.
    pub placed: Result<DeviceAddress, OpsError>,
    /// The instance, and the network it was named on.
    named: (u32, Option<u16>),
    /// Since when a claim that isn't among those asked is a new one.
    since: Instant,
}

impl Placement {
    /// Whether the place still stands: no address that wasn't asked claims
    /// the instance by now. Nothing is sent. A place given by a row
    /// registered by hand is contested by no claim, and one that wasn't
    /// given stands.
    ///
    /// # Errors
    ///
    /// [`OpsError::Ambiguous`] with the place and each such claim;
    /// [`OpsError::TableFull`] when the discovery table had no room for one,
    /// which tells of a claim, not of its address.
    pub async fn uncontested<T: TransportPort + 'static>(
        &self,
        client: &BACnetClient<T>,
    ) -> Result<(), OpsError> {
        let Ok(at) = &self.placed else {
            return Ok(());
        };
        let asked = self.asked.iter().map(|(at, _)| at);
        alone(client, self.named, (at, asked), self.since).await
    }

    /// Why device `name` is reached nowhere, each address as `show` writes
    /// it: each address asked and what answered there, or the error's own
    /// text. `None` once placed.
    pub fn refusal(&self, name: &str, show: &dyn Fn(&DeviceAddress) -> String) -> Option<String> {
        let error = self.placed.as_ref().err()?;
        Some(match (self.asked.as_slice(), error) {
            (_, OpsError::Together(_)) => error.to_string(),
            ([(at, answer)], OpsError::NotConfirmed { .. }) => format!(
                "device {name} is claimed at {}, but asked which device answers there, {}: \
                 nothing was sent to it",
                show(at),
                said(Some(*answer))
            ),
            ([_, ..], OpsError::Ambiguous { candidates, .. })
                if candidates.iter().any(|at| !self.has_asked(at)) =>
            {
                let (asked, new): (Vec<_>, Vec<_>) =
                    candidates.iter().partition(|at| self.has_asked(at));
                let each = |claims: Vec<_>| claims.into_iter().map(show).collect::<Vec<_>>();
                format!(
                    "device {name} answered at {}, and {} claimed it since, which wasn't asked: \
                     nothing was sent on; name one by its address",
                    each(asked).join(" and "),
                    each(new).join(" and ")
                )
            }
            ([_, _, ..], _) => {
                let each: Vec<String> = self
                    .asked
                    .iter()
                    .map(|(at, answer)| format!("{} ({})", show(at), said(Some(*answer))))
                    .collect();
                format!(
                    "device {name} is claimed at {}, and not one of them alone answered as it; \
                     name one by its address",
                    each.join(" and ")
                )
            }
            (_, OpsError::Ambiguous { candidates, .. }) => {
                let each: Vec<String> = candidates.iter().map(show).collect();
                format!(
                    "device {name} is claimed at {} addresses ({}), too many to ask; name one \
                     by its address",
                    candidates.len(),
                    each.join(", ")
                )
            }
            (_, error) => error.to_string(),
        })
    }

    fn has_asked(&self, address: &DeviceAddress) -> bool {
        self.asked.iter().any(|(at, _)| at == address)
    }
}

/// Place device `instance` (on `network` when the target names one) from
/// `client`'s discovery table (#2824): unless a row registered by hand
/// claims it, one Who-Is for it to `look`'s scope first (none without
/// `look`), its answers given half a second, or `look`'s wait where the
/// scope goes beyond this network or a claim is routed (a device behind a
/// router answers later), or, with no claim at all, `look`'s wait for a
/// first answer; then each claim asked which device answers
/// there ([`identify`], all at once, each at its gate under `limits`), and
/// [`placed`] decides. More claims needing a question than
/// [`MAX_ASKED`](super::MAX_ASKED) place only a single one registered by
/// hand, else are ambiguous, asked nothing. Every claim passes `gate`
/// before any is asked: the first it refuses is returned, with nothing
/// asked anywhere.
///
/// A claim that comes while they are asked isn't asked itself: with a place
/// found, it makes that [`OpsError::Ambiguous`] with both addresses, or
/// [`Withheld`] if `gate` refuses it ([`Placement::uncontested`], #3268).
///
/// # Errors
///
/// [`Withheld`] for a claim `gate` refused.
pub async fn place_instance<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    limits: &RequestLimits,
    instance: u32,
    network: Option<u16>,
    look: Option<Look>,
    gate: Gate<'_>,
) -> Result<Placement, Withheld> {
    let mut since = now();
    let named = (instance, network);
    let failed = |error: OpsError| Placement {
        asked: Vec::new(),
        placed: Err(error),
        named,
        since: now(),
    };
    let unknown = |asked: Option<Scope>| OpsError::UnknownDevice {
        target: match network {
            Some(network) => format!("{network}:{instance}"),
            None => instance.to_string(),
        },
        asked,
    };
    let refused = |at: &DeviceAddress| {
        let why = gate(at)?;
        Some(Withheld {
            at: at.clone(),
            why,
        })
    };
    let own = client.network_number();
    let scoped = network.map(|n| if Some(n) == own { 0 } else { n });
    let mut claims = claims(client, instance, scoped).await;
    // Where a Who-Is went, when one did.
    let mut asked = None;
    if !claims.iter().any(|(_, registered)| *registered)
        && let Some(look) = &look
    {
        let range = match DeviceInstanceRange::single(instance) {
            Ok(range) => range,
            Err(error) => return Ok(failed(error.into())),
        };
        let mut events = client.device_events();
        since = now();
        // A Who-Is the link can't send places nothing: no claim is asked
        // without one, as a handle's placement asks none.
        if let Err(error) = crate::raw::who_is(client, &look.scope, Some(range)).await {
            return Ok(failed(match claims.is_empty() {
                // Nothing claims it: it isn't found, and nothing was sent.
                true => unknown(None),
                false => error,
            }));
        }
        asked = Some(look.scope.clone());
        // A device behind a router answers later: beyond this network, or
        // with a routed claim, the answers are given the whole wait.
        let local =
            matches!(look.scope, Scope::Local) && claims.iter().all(|(at, _)| at.is_local());
        let settle = match local {
            true => SETTLE,
            false => look.wait.max(SETTLE),
        };
        if claims.is_empty() {
            let wanted = |row: &DiscoveredDevice| {
                row.object_identifier.instance_number() == instance
                    && DeviceAddress::of(row)
                        .is_some_and(|at| scoped.is_none_or(|n| at.localized(own).network() == n))
            };
            let mut deadline = tokio::time::Instant::now() + look.wait;
            let mut heard = false;
            loop {
                match tokio::time::timeout_at(deadline, events.recv()).await {
                    Err(_) | Ok(Err(RecvError::Closed)) => break,
                    Ok(Ok(event))
                        if event.kind != DeviceEventKind::Lost && wanted(&event.device) =>
                    {
                        if !heard {
                            heard = true;
                            deadline = deadline.min(tokio::time::Instant::now() + settle);
                        }
                    }
                    Ok(Ok(_) | Err(RecvError::Lagged(_))) => {}
                }
            }
        } else {
            tokio::time::sleep(settle).await;
        }
        // A full table keeps room for the answers to a Who-Is for one
        // instance (#2833), but not without end: with none left, the
        // device's own answer may be missing from the claims.
        if device_table_full_for(client, instance, since) {
            return Ok(failed(OpsError::TableFull { instance }));
        }
        claims = self::claims(client, instance, scoped).await;
    }
    if let Some(withheld) = claims.iter().find_map(|(at, _)| refused(at)) {
        return Err(withheld);
    }
    if claims.is_empty() {
        return Ok(failed(unknown(asked)));
    }
    let before: Vec<(DeviceAddress, Option<Answer>, bool)> = claims
        .iter()
        .map(|(at, registered)| {
            let known = registered.then_some(Answer::Is(instance));
            (at.clone(), known, *registered)
        })
        .collect();
    if let Some(decided) = over_cap(instance, &before) {
        return Ok(Placement {
            asked: Vec::new(),
            placed: decided,
            named,
            since,
        });
    }
    let asks = before.iter().map(|(at, known, _)| async move {
        match known {
            Some(answer) => *answer,
            None => identify(client, limits, at, instance).await,
        }
    });
    let answers = every(asks).await;
    let asked: Vec<(DeviceAddress, Answer)> = before
        .into_iter()
        .map(|(at, _, _)| at)
        .zip(answers)
        .collect();
    let mut placement = Placement {
        placed: placed(instance, &asked),
        asked,
        named,
        since,
    };
    if let Err(contested) = placement.uncontested(client).await {
        if let OpsError::Ambiguous { candidates, .. } = &contested
            && let Some(withheld) = candidates.iter().find_map(refused)
        {
            return Err(withheld);
        }
        placement.placed = Err(contested);
    }
    Ok(placement)
}

/// Whether no other address than those `asked` claims the instance `named`,
/// on its network, by an I-Am that the discovery table took in by now, the
/// device being placed `at` one of them. The claims asked are all that the
/// table had before, so another is a new one. Nothing contests a place that
/// a row registered by hand gives.
///
/// # Errors
///
/// [`OpsError::Ambiguous`] with `at` and each such claim, by address;
/// [`OpsError::TableFull`] when the table dropped one after `since`.
pub(super) async fn alone<'a, T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    (instance, network): (u32, Option<u16>),
    (at, asked): (&DeviceAddress, impl Iterator<Item = &'a DeviceAddress>),
    since: Instant,
) -> Result<(), OpsError> {
    // The client may have learned its own network's number meanwhile.
    let own = client.network_number();
    let local = |at: &DeviceAddress| at.clone().localized(own);
    let scoped = network.map(|n| if Some(n) == own { 0 } else { n });
    let claims = claims(client, instance, scoped).await;
    let at = local(at);
    if claims.contains(&(at.clone(), true)) {
        return Ok(());
    }
    let asked: Vec<DeviceAddress> = asked.map(local).collect();
    let mut candidates: Vec<DeviceAddress> = claims
        .into_iter()
        .filter(|(claim, by_hand)| !by_hand && !asked.contains(claim))
        .map(|(claim, _)| claim)
        .collect();
    if !candidates.is_empty() {
        candidates.push(at);
        candidates.sort();
        return Err(OpsError::Ambiguous {
            instance,
            candidates,
        });
    }
    match device_answer_dropped(client, instance, &(since..=now())) {
        true => Err(OpsError::TableFull { instance }),
        false => Ok(()),
    }
}

/// The addresses whose rows claim `instance`, on `network` (as the table
/// numbers it) when one is named, each with whether its row was
/// registered by hand, never announced; ordered, one per address.
async fn claims<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    instance: u32,
    network: Option<u16>,
) -> Vec<(DeviceAddress, bool)> {
    let own = client.network_number();
    let mut claims: Vec<(DeviceAddress, bool)> = client
        .discovered_devices()
        .await
        .iter()
        .filter(|row| row.object_identifier.instance_number() == instance)
        .filter_map(|row| {
            let at = DeviceAddress::of(row)?.localized(own);
            Some((at, row.last_announced.is_none()))
        })
        .filter(|(at, _)| network.is_none_or(|n| at.network() == n))
        .collect();
    claims.sort();
    claims.dedup_by(|a, b| a.0 == b.0);
    claims
}
