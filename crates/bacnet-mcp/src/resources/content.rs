//! What each resource holds.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_ops::client::Wanted;
use bacnet_ops::format::{self, RawRow};
use bacnet_ops::label::kebab;
use bacnet_ops::limits::charged;
use bacnet_ops::watch::hub::{Phase, Snapshot, Source};
use bacnet_ops::watch::{Restarted, ToldBy, Watched, Why};
use bacnet_ops::{DeviceAddress, PropertyError, PropertyRef, Reading};
use bacnet_transport::port::TransportPort;
use bacnet_types::sync::MutexExt;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use super::uri::{self, PointUri, Uri};
use crate::context::{Call, Ctx, DeviceArg};
use crate::errors::ToolError;
use crate::listen::ALARMS_EVERY;
use crate::tools::read::{Format, result_row};
use crate::tools::{alarms, describe, discover};
use crate::value::{object_text, tool_value};

/// How long a device summary is served from the cache.
const DEVICE_TTL: Duration = Duration::from_secs(300);

/// The fewest devices whose summaries or alarms are kept; a policy whose
/// device page is larger keeps that many, so a full alarm sweep fits.
const CACHE_CAP: usize = 64;

/// A cache of resource bodies by the device's address (#2560), at most
/// [`CACHE_CAP`] or the device page of them. A resource names a device by
/// its instance; the body is kept under the address that instance named
/// when it was read, so another device taking the instance later is read
/// afresh.
pub(crate) type Cache = Mutex<HashMap<DeviceAddress, (Instant, Value)>>;

fn cached(cache: &Cache, device: &DeviceAddress, ttl: Duration) -> Option<Value> {
    let cache = cache.locked();
    let (at, body) = cache.get(device)?;
    (at.elapsed() < ttl).then(|| body.clone())
}

fn keep(cache: &Cache, cap: usize, device: &DeviceAddress, body: &Value) {
    let mut cache = cache.locked();
    if cache.len() >= cap.max(CACHE_CAP)
        && !cache.contains_key(device)
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, (at, _))| *at)
            .map(|(d, _)| d.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(device.clone(), (Instant::now(), body.clone()));
}

/// A point: from the watch hub when it is watched at the address its
/// instance names now (nothing is sent), else read once.
pub(super) async fn point<T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    call: &Call,
    point: PointUri,
) -> Result<Value, ToolError> {
    let device = ctx.device(call, &DeviceArg::Number(point.device)).await?;
    let watched = point.at(device.address.clone());
    if let Some(snapshot) = ctx.hub.as_ref().and_then(|hub| hub.peek(&watched)) {
        return Ok(point_body(ctx, &point, &snapshot.rows, Some(&snapshot)));
    }
    let failed = |error| ToolError::device(point.device, &error);
    let rows: Vec<RawRow> = match point.watched {
        Watched::Object => {
            let read = device
                .handle
                .read_object(
                    point.object,
                    Wanted::List(&bacnet_ops::watch::hub::POINT_PROPERTIES),
                )
                .await
                .map_err(failed)?;
            read.readings
                .into_iter()
                .map(|reading| {
                    (
                        reading.property,
                        reading.value.map(|value| value.raw.into()),
                    )
                })
                .collect()
        }
        Watched::Property { property, index } => {
            let wanted = PropertyRef {
                object: point.object,
                property,
                index,
            };
            match device.handle.read(wanted).await {
                Ok(value) => vec![(property, Ok(value.raw.into()))],
                Err(error) if error.unreachable() || error.failed_locally() => {
                    return Err(failed(error));
                }
                Err(error) => vec![(property, Err(PropertyError::from(error)))],
            }
        }
    };
    Ok(point_body(ctx, &point, &rows, None))
}

/// A point's content: its values as the tools give them, and how its watch
/// goes (`source` is `cov` or `poll` for a watched point, `read` for one
/// read just now).
pub(crate) fn point_body<T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    point: &PointUri,
    rows: &[RawRow],
    watch: Option<&Snapshot>,
) -> Value {
    let units = format::units(
        &rows
            .iter()
            .filter(|(_, v)| v.is_ok())
            .cloned()
            .collect::<Vec<RawRow>>(),
    );
    let index = match point.watched {
        Watched::Object => None,
        Watched::Property { index, .. } => index,
    };
    let values: Vec<Value> = rows
        .iter()
        .map(|(property, value)| {
            let reading = Reading {
                object: point.object,
                property: *property,
                index,
                value: value
                    .as_ref()
                    .map(|raw| {
                        tool_value(
                            point.object.object_type(),
                            *property,
                            index,
                            raw.to_vec(),
                            units,
                        )
                    })
                    .map_err(Clone::clone),
            };
            result_row(
                point.device,
                reading,
                units,
                Format::Both,
                ctx.policy.caps.text,
            )
        })
        .collect();
    let mut body = json!({
        "device": point.device,
        "object": object_text(point.object.object_type(), point.object.instance_number()),
        "watched": watch.is_some(),
        "values": values,
    });
    if let Watched::Property { property, .. } = point.watched {
        body["property"] = json!(kebab(property));
    }
    match watch {
        None => body["source"] = json!("read"),
        Some(snapshot) => say_watch(&mut body, snapshot),
    }
    body
}

/// Add how a point's watch goes to its content.
fn say_watch(body: &mut Value, snapshot: &Snapshot) {
    body["source"] = json!(match snapshot.source {
        Some(Source::Cov) => "cov",
        Some(Source::Poll) => "poll",
        None => "starting",
    });
    body["state"] = json!(state_name(snapshot.state));
    body["note"] = json!(snapshot.note);
    body["why"] = why_body(snapshot.why.as_ref());
    body["restarted"] = restarted_body(snapshot.restarted.as_ref());
    body["seq"] = json!(snapshot.seq);
    body["age_ms"] = json!(
        snapshot
            .updated
            .map(|at| u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX))
    );
    body["updates"] = json!({
        "notifications": snapshot.notifications,
        "coalesced": snapshot.coalesced,
        "polls": snapshot.polls,
        "renewals": snapshot.renewals,
    });
}

/// The latest restart of a watched point's device that the hub found (#3233):
/// how many, how long ago, what made the hub look, and when the device says it
/// was.
fn restarted_body(restarted: Option<&Restarted>) -> Value {
    let Some(restarted) = restarted else {
        return Value::Null;
    };
    let age = restarted.when.elapsed().unwrap_or_default();
    json!({
        "count": restarted.count,
        "age_ms": u64::try_from(age.as_millis()).unwrap_or(u64::MAX),
        "told_by": match restarted.told_by {
            ToldBy::Poll => "poll",
            ToldBy::IAm => "i-am",
            ToldBy::RestartNotification => "restart-notification",
            _ => "other",
        },
        "device_time": format::timestamp_text(&restarted.at),
    })
}

/// Why a watched point isn't live, as data beside the note: its kind, with
/// the instances a replaced point names or the address a moved one does.
/// Numbers and names only, no device text, so an agent need not read the
/// note.
pub(crate) fn why_body(why: Option<&Why>) -> Value {
    let kind = |kind: &str| json!({ "kind": kind });
    match why {
        None => Value::Null,
        Some(Why::Replaced { watched, found }) => {
            json!({ "kind": "replaced", "watched": watched, "found": found })
        }
        Some(Why::Moved { to }) => json!({ "kind": "moved", "to": to }),
        Some(Why::Refused(_)) => kind("refused"),
        Some(Why::ForeignSender { sender }) => {
            json!({ "kind": "foreign-sender", "sender": sender })
        }
        Some(Why::NoAnswer(_)) => kind("no-answer"),
        Some(Why::Unanswered) => kind("unanswered"),
        Some(Why::Full(_)) => kind("full"),
        Some(Why::Lapsed(_)) => kind("lapsed"),
        Some(Why::Missing) => kind("missing"),
        Some(_) => kind("other"),
    }
}

pub(crate) fn state_name(state: Phase) -> &'static str {
    match state {
        Phase::Starting => "starting",
        Phase::Live => "live",
        // The hub gives a point up when its device answers at another
        // address now (the note says where), when another device answers
        // at its address (the note names both instances), or under
        // `MissingDevice::Fail`, which the server doesn't use: a failed
        // watch either way.
        Phase::Failed | Phase::Gone => "failed",
        Phase::Unreachable => "unreachable",
        Phase::Stopped => "stopped",
    }
}

/// A page of the discovery table, in reach: no device text, nothing sent.
/// Devices are sorted by instance, then address (several addresses can
/// claim one instance), and `after` starts the page past that row. The
/// cursor names a row, not a position, so a device found between two reads
/// shifts nothing already listed, and a page boundary inside one instance's
/// claimants loses none. `total` counts every device in reach, `truncated`
/// says whether more follow this page, and `next` names the page that
/// holds them.
pub(super) async fn devices<T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    after: Option<&uri::DeviceCursor>,
) -> Result<Value, ToolError> {
    let client = ctx.client()?;
    let mut devices = client.devices().await;
    devices.retain(|found| {
        ctx.policy.allows_network(found.source_network.unwrap_or(0))
            && ctx
                .policy
                .allows_device(found.object_identifier.instance_number())
    });
    devices.sort_by_cached_key(uri::DeviceCursor::of);
    let total = devices.len();
    let start = after.map_or(0, |after| {
        devices.partition_point(|found| uri::DeviceCursor::of(found) <= *after)
    });
    let page = ctx.policy.caps.devices;
    let shown = &devices[start..total.min(start.saturating_add(page))];
    let rows: Vec<Value> = shown
        .iter()
        .map(|found| {
            ctx.remember(found);
            discover::device_row(ctx, found)
        })
        .collect();
    let truncated = start + shown.len() < total;
    let mut body = json!({
        "devices": rows,
        "total": total,
        "truncated": truncated,
        "hint": "bacnet_discover finds more; this lists only devices already heard",
    });
    if truncated && let Some(last) = shown.last() {
        body["next"] = json!(uri::devices_after(&uri::DeviceCursor::of(last)));
    }
    Ok(body)
}

/// A device's summary, served from a cache for five minutes.
pub(super) async fn device<T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    call: &Call,
    device: u32,
) -> Result<Value, ToolError> {
    let at = ctx.device(call, &DeviceArg::Number(device)).await?.address;
    if let Some(mut body) = cached(&ctx.described, &at, DEVICE_TTL) {
        body["cached"] = json!(true);
        return Ok(body);
    }
    let mut body = describe::run(ctx, call, describe::Args::of(device)).await?;
    keep(&ctx.described, ctx.policy.caps.devices, &at, &body);
    body["cached"] = json!(false);
    Ok(body)
}

/// A device's alarms, read at most once a minute.
pub(super) async fn device_alarms<T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    call: &Call,
    device: u32,
) -> Result<Value, ToolError> {
    alarms_of(ctx, call, device, ALARMS_EVERY).await
}

async fn alarms_of<T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    call: &Call,
    device: u32,
    ttl: Duration,
) -> Result<Value, ToolError> {
    let at = ctx.device(call, &DeviceArg::Number(device)).await?.address;
    if let Some(body) = cached(&ctx.alarms, &at, ttl) {
        return Ok(body);
    }
    let mut body = alarms::run(ctx, call, alarms::Args::of(device), &Map::new()).await?;
    if let Some(map) = body.as_object_mut() {
        // A cursor belongs to the tool; the resource holds the first page.
        for key in [
            "next_cursor",
            "alarm_summary",
            "enrollment_summary",
            "limits",
        ] {
            map.remove(key);
        }
    }
    keep(&ctx.alarms, ctx.policy.caps.devices, &at, &body);
    Ok(body)
}

/// The alarms of every device in reach, each read at most once a minute,
/// as far as the call's budget goes.
pub(super) async fn alarms<T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    call: &Call,
) -> Result<Value, ToolError> {
    let client = ctx.client()?;
    let mut devices: Vec<u32> = client
        .devices()
        .await
        .into_iter()
        .filter(|found| {
            ctx.policy.allows_network(found.source_network.unwrap_or(0))
                && ctx
                    .policy
                    .allows_device(found.object_identifier.instance_number())
        })
        .map(|found| found.object_identifier.instance_number())
        .collect();
    devices.sort_unstable();
    devices.truncate(ctx.policy.caps.devices);
    let mut read = Vec::new();
    let mut unread = Vec::new();
    let mut errors = Map::new();
    for device in devices {
        let fresh = ctx
            .known_at(device)
            .and_then(|at| cached(&ctx.alarms, &at, ALARMS_EVERY));
        if call.out_of_time() && fresh.is_none() {
            unread.push(device);
            continue;
        }
        match alarms_of(ctx, call, device, ALARMS_EVERY).await {
            Ok(body) => read.push(body),
            Err(error) => {
                errors.insert(device.to_string(), error.json());
            }
        }
    }
    Ok(json!({ "devices": read, "unread": unread, "errors": errors }))
}

/// Read a subscribed alarm resource again if its last read is half a
/// minute old; true when its events changed.
pub(crate) async fn refresh_alarms<T: TransportPort + 'static>(ctx: &Ctx<T>, text: &str) -> bool {
    let devices: Vec<u32> = match uri::parse(text) {
        Ok(Uri::DeviceAlarms(device)) => vec![device],
        Ok(Uri::Alarms) => {
            let mut devices = ctx.known_in_reach();
            devices.truncate(ctx.policy.caps.devices);
            devices
        }
        _ => return false,
    };
    let account = ctx.account();
    let call = Call::new(ctx.policy.caps.budget, Arc::clone(&account));
    let events = |device: u32| {
        let at = ctx.known_at(device)?;
        cached(&ctx.alarms, &at, Duration::MAX).map(|body| body["events"].clone())
    };
    let work = async {
        let mut changed = false;
        for device in devices {
            if call.out_of_time() {
                break;
            }
            // A device not read before (or evicted) is unknown, not changed:
            // the subscriber reads the resource itself.
            let before = events(device);
            if alarms_of(ctx, &call, device, ALARMS_EVERY / 2)
                .await
                .is_ok()
                && let Some(before) = before
            {
                changed |= Some(before) != events(device);
            }
        }
        changed
    };
    let changed = charged(account, work).await;
    ctx.log_read("alarms refresh", &call, "ok");
    changed
}

/// The session: the server's level, limits, rate and watch footprint.
pub(super) fn session<T: TransportPort + 'static>(ctx: &Ctx<T>) -> Value {
    let caps = &ctx.policy.caps;
    let policy = &ctx.policy.writes;
    let offered = policy.offered() && !ctx.policy.passive;
    let level = if ctx.policy.passive {
        "passive"
    } else {
        ctx.writes.level(policy).audit_name()
    };
    let writes = if offered {
        json!({
            "mode": "elicit",
            "arm": match policy.arm {
                crate::policy::ArmMode::Never => "never",
                crate::policy::ArmMode::Elicit => "elicit",
            },
            "client_confirms": "T1 only",
        })
    } else {
        json!("not offered")
    };
    let grants: Vec<Value> = policy
        .plan
        .iter()
        .filter(|_| offered)
        .map(|plan| {
            // What is enforced: no count to trust refuses the plan's writes.
            let (used, unavailable) = match ctx.writes.count_error() {
                Some(why) => (Value::Null, json!(why)),
                None => (json!(ctx.writes.plan_used()), Value::Null),
            };
            json!({
                "kind": "plan",
                "in_force": ctx.writes.plan(policy).is_some(),
                "used": used,
                "count_unavailable": unavailable,
                "max_writes": plan.max_writes,
                "expires_unix": plan.expires_unix,
            })
        })
        .collect();
    let mut body = json!({
        "level": level,
        "writes": writes,
        "expires": ctx.writes.armed_for().map(|s| json!({ "in_s": s })),
        "grants": grants,
        "limits": ctx.limits(None),
        "watches": {
            "held": ctx.subs.held(),
            "max": caps.watches,
            "streams": *ctx.listening.borrow(),
            "legacy": ctx.subs.legacy_count(),
        },
    });
    if let Some(client) = &ctx.client {
        let limits = client.limits();
        body["rate"] = json!({
            "requests_last_10_s": limits.recent(),
            "agents_requests_last_10_s": limits.recent_agents(),
        });
        // The routed paths' size limits and the too-long rejects the client
        // did not believe (#2667): why requests through a router may time
        // out. Read-only: a limit is set where the client was started.
        body["routed_paths"] =
            serde_json::to_value(client.routed_paths()).expect("routed paths serialize");
    }
    // On BACnet/SC: the hub connection, and what TLS negotiated on it
    // (#2871). Read-only: the policy is set in the profile.
    if let Some(security) =
        transport_security(ctx.client.as_ref().and_then(|client| client.sc_link()))
    {
        body["transport_security"] = security;
    }
    // Attached to the TUI: whether a write could be confirmed there now
    // (#2185). Read-only: only the person at the TUI arms it.
    if let Some(pane) = &ctx.pane {
        body["tui"] = json!({ "armed": pane.board.armed() });
    }
    if let Some(hub) = &ctx.hub {
        let stats = hub.stats();
        body["cov"] = json!({
            "points": stats.points,
            "running": stats.tasks,
            "subscribed": stats.cov,
            "polled": stats.polled,
            "max": stats.max_points,
            "requests": stats.requests,
            "throttled_ms": u64::try_from(stats.throttled.as_millis()).unwrap_or(u64::MAX),
            "lagged": stats.lagged,
            "cov_multiple_ignored": stats.cov_multiple_ignored,
            "lifetime_s": hub.options().lifetime.secs(),
        });
    }
    body
}

/// `transport_security` of the session resource: the client's BACnet/SC
/// link as `bacnet_ops` reports it, under that report's own field names,
/// with the note for an agent that a failure is no reason to ask for a
/// lower policy. Absent on every other transport.
pub(crate) fn transport_security(
    link: Option<bacnet_ops::sc_report::ScLinkReport>,
) -> Option<Value> {
    let mut security = serde_json::to_value(link?).expect("an SC link report serializes");
    security["transport"] = json!("BACnet/SC");
    security["note"] = json!(
        "Only tls.leaf describes authentication, and only the leaf certificate. The policy is \
         set in the profile; a failed handshake is never by itself a reason to lower it."
    );
    Some(security)
}

/// This principal's ledger entries in effect, read from the workspace's
/// ledger (which the TUI shares): none when the server can't write. A
/// ledger file that can't be used lists none, and `refused` says why
/// (#2985). Each value is shown as its bytes read (the ledger makes the
/// text again on load), and every text from the file is cleaned and cut
/// short.
pub(super) fn ledger<T: TransportPort + 'static>(ctx: &Ctx<T>) -> Value {
    let Some(workspace) = &ctx.policy.writes.workspace else {
        return json!({
            "entries": [],
            "note": "this server can't write, so its ledger is empty",
        });
    };
    let ledger = match bacnet_tool::safety::ledger::Ledger::open(&workspace.dir) {
        Ok(ledger) => ledger,
        Err(error) => {
            return json!({ "entries": [], "refused": ToolError::ledger(&error).json() });
        }
    };
    let entries: Vec<Value> = ledger
        .entries()
        .iter()
        .filter(|e| crate::tools::revert::ours(e, &ctx.principal))
        .map(|e| {
            json!({
                "ledger_id": e.id,
                "target": e.label(),
                "written": crate::untrusted::clean(&e.written.text, ctx.policy.caps.text).0,
                "undo": e.undo().map(|u| crate::untrusted::clean(&u.text, ctx.policy.caps.text).0),
                "state": e.state,
                "at": crate::untrusted::clean(&e.at, 40).0,
            })
        })
        .collect();
    json!({ "entries": entries })
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use bacnet_types::primitives::BACnetTimeStamp;

    use super::*;

    /// A watched point's content has the latest restart of its device as data
    /// (#3233): what a host needs to tell a new one, and when the device says it
    /// was. It is null before any.
    #[test]
    fn a_watched_point_gives_the_restart_of_its_device() {
        let content = |restarted| {
            let mut body = json!({});
            let snapshot = Snapshot {
                restarted,
                ..Snapshot::default()
            };
            say_watch(&mut body, &snapshot);
            body
        };
        let never = content(None);
        assert_eq!(never.get("restarted"), Some(&Value::Null), "{never}");
        for (told_by, name) in [
            (ToldBy::Poll, "poll"),
            (ToldBy::IAm, "i-am"),
            (ToldBy::RestartNotification, "restart-notification"),
        ] {
            let body = content(Some(Restarted {
                count: 2,
                when: SystemTime::now() - Duration::from_secs(90),
                told_by,
                at: BACnetTimeStamp::SequenceNumber(3),
            }));
            let restarted = &body["restarted"];
            assert_eq!(restarted["count"], json!(2), "{body}");
            assert_eq!(restarted["told_by"], json!(name));
            assert_eq!(restarted["device_time"], json!("seq 3"));
            assert!(restarted["age_ms"].as_u64().unwrap() >= 90_000, "{body}");
        }
    }
}
