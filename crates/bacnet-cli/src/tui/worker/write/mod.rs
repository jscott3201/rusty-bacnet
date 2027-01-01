//! The write session's worker side: the TUI's adapter over the shared
//! write desk (`bacnet_tool::safety::desk`, #2068). The desk reads the
//! pre-image, sends the writes, and owns the ledger and the audit log; this
//! side keeps the session's arming, answers the app's commands, and sends
//! the device management requests ([`manage`]), which only the TUI offers.
//!
//! [`run`] is polled beside the session loop under `join!`, like the
//! browser and the watch list, and serves one request at a time. It does
//! not watch for the session's cancellation while a write is out: a write
//! already sent always gets its outcome into the ledger and the audit log,
//! even if the UI never hears of it. Requests still queued when the session
//! ends are recorded as not sent.
//!
//! While it runs it holds the workspace's lock (`bacnet_tool::safety::lock`),
//! so a second session on the same profile can't arm. An agent attached
//! to the TUI (#2185) writes through this desk, which it lends: a
//! [`Lent`] job runs here between the app's commands, at this session's
//! level and under its refusals, after the person here confirmed it.

mod manage;

use std::path::{Path, PathBuf};
use std::time::Duration;

use bacnet_client::client::BACnetClient;
use bacnet_ops::limits::RequestLimits;
use bacnet_tool::class::Class;
use bacnet_tool::safety::audit::Audit;
use bacnet_tool::safety::certs::CertFiles;
use bacnet_tool::safety::desk::{Caller, Desk, Sent, Unplanned, Waiting};
use bacnet_tool::safety::ledger::Origin;
use bacnet_tool::safety::lock::lock;
use bacnet_tool::safety::{item_json, run_id};
use bacnet_transport::port::TransportPort;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::EventSink;
use crate::tui::message::WorkerEvent;
use crate::tui::profile::{Safety, Writes};
use crate::tui::safety::audit::Context;
use crate::tui::safety::ledger::{Entry, Ledger};
use crate::tui::safety::{
    Change, Level, MAX_MINUTES, Outcome, SafetyCommand, SafetyEvent, Unusable,
};

pub(crate) use bacnet_tool::safety::desk::PASSIVE;
/// Where the device the command bar named as `instance` (on `network`, for
/// `dnet:N`) answers as it (#2824), placed as a handle is: one Who-Is for
/// it to that network (this one for a bare instance) unless a row
/// registered by hand claims it, then every claim asked which device
/// answers there. The refusal names each address asked and what answered.
async fn placed<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    rate: &RequestLimits,
    instance: u32,
    network: Option<u16>,
) -> Result<bacnet_ops::DeviceAddress, String> {
    let own = client.network_number();
    let scope = match network {
        Some(network) if Some(network) != own => bacnet_ops::Scope::Network(network),
        _ => bacnet_ops::Scope::Local,
    };
    let look = bacnet_ops::device::Look {
        scope,
        wait: bacnet_ops::client::RESOLVE_WAIT,
    };
    // The TUI holds no policy of its own: every claim may be asked.
    let placement =
        bacnet_ops::device::place_instance(client, rate, instance, network, Some(look), &|_| None)
            .await
            .map_err(|withheld| withheld.why)?;
    let name = match network {
        Some(network) => format!("{network}:{instance}"),
        None => instance.to_string(),
    };
    let style = bacnet_ops::target::AddressStyle::of(client.transport());
    match placement.refusal(&name, &|at| at.styled(style)) {
        Some(refusal) => Err(refusal),
        None => placement.placed.map_err(|error| error.to_string()),
    }
}

pub(crate) use bacnet_tool::safety::desk::STALE;
#[cfg(test)]
pub(crate) use bacnet_tool::safety::desk::UNKNOWN_PRE_IMAGE;

/// What the write session needs from the session's settings.
#[derive(Debug, Clone)]
pub(crate) struct SafetyOptions {
    /// The profile workspace, home of the ledger and the audit log. None
    /// in a flags-only session, which therefore can't arm.
    pub(crate) workspace: Option<PathBuf>,
    /// The profile's name.
    pub(crate) profile: Option<String>,
    /// The profile's write policy.
    pub(crate) policy: Safety,
    /// `--passive`.
    pub(crate) passive: bool,
    /// `BIP`, `BIP6` or `SC`.
    pub(crate) transport: &'static str,
}

impl Default for SafetyOptions {
    fn default() -> Self {
        Self {
            workspace: None,
            profile: None,
            policy: Safety::default(),
            passive: false,
            transport: "BIP",
        }
    }
}

fn context(options: &SafetyOptions, local: &str) -> Context {
    Context {
        profile: options.profile.clone(),
        transport: options.transport,
        local: local.into(),
    }
}

/// The ledger file in `workspace` to list, without its lock: its entries,
/// or none and why it can't be used (#2985).
fn listed(workspace: Option<&Path>) -> (Vec<Entry>, Option<Unusable>) {
    match workspace.map(Ledger::open) {
        Some(Ok(ledger)) => (ledger.entries().to_vec(), None),
        Some(Err(error)) => (Vec::new(), Some(Unusable::from(&error))),
        None => (Vec::new(), None),
    }
}

/// Open the ledger alone, to list it without a client (a passive session).
pub(crate) async fn ready_offline(sink: &EventSink, options: &SafetyOptions) {
    let (ledger, refused) = listed(options.workspace.as_deref());
    tell(
        sink,
        SafetyEvent::Ready {
            policy: options.policy.clone(),
            workspace: false,
            run: run_id().into(),
            ledger,
            refused,
        },
    )
    .await;
}

/// Keep the ledger's entries on exit with no connected session (passive,
/// or disconnected): flag them in the ledger and record it. Without the
/// workspace's lock the entries can't be flagged, and the record says so.
pub(crate) async fn keep_offline(options: &SafetyOptions, level: Level) {
    let Some(dir) = options.workspace.as_deref() else {
        return;
    };
    let audit = Audit::open(dir, context(options, "-"));
    let kept = lock(dir, "tui").and_then(|held| {
        let mut ledger = Ledger::open(dir).map_err(|error| error.to_string())?;
        ledger.keep_all();
        ledger.save()?;
        drop(held);
        Ok(ledger
            .entries()
            .iter()
            .map(Entry::label)
            .collect::<Vec<_>>())
    });
    let fields = match &kept {
        Ok(labels) => json!({ "entries": labels, "flagged": true }),
        Err(why) => {
            let labels: Vec<String> = Ledger::open(dir)
                .map(|l| l.entries().iter().map(Entry::label).collect())
                .unwrap_or_default();
            json!({ "entries": labels, "flagged": false, "why": why })
        }
    };
    match audit {
        Ok(audit) => {
            if let Err(error) = audit.record(level, "kept", fields).await {
                tracing::error!("{error}");
            }
        }
        Err(error) => tracing::error!("{error}"),
    }
}

async fn tell(sink: &EventSink, event: SafetyEvent) {
    sink.deliver(WorkerEvent::Safety(event)).await;
}

/// The session's arming: until when, and the reason given.
type Armed = Option<(Instant, String)>;

/// The TUI as the desk's caller: its level from the session's arming, its
/// records carrying the session's reason, and the session's end. A person
/// confirms each of its changes, so one for a person only may go.
struct Session<'a> {
    options: &'a SafetyOptions,
    armed: &'a Armed,
    sink: &'a EventSink,
    /// Why there is no ledger, which comes before the level in a refusal.
    missing: Option<&'a str>,
    /// Which Files each device's BACnet/SC ports name, as this session
    /// read them (#3117).
    certs: &'a CertFiles,
}

impl Session<'_> {
    fn armed(&self) -> bool {
        self.armed
            .as_ref()
            .is_some_and(|(until, _)| Instant::now() < *until)
    }
}

impl Caller for Session<'_> {
    fn level(&self) -> Level {
        if self.options.passive {
            Level::Passive
        } else if self.armed() {
            Level::Armed {
                dangerous: self.options.policy.dangerous,
            }
        } else if self.armed.is_some() {
            Level::Expired
        } else {
            Level::ReadOnly
        }
    }

    fn refusal(&self) -> Option<String> {
        if self.options.passive {
            Some(PASSIVE.into())
        } else if let Some(why) = self.missing {
            Some(why.into())
        } else if !self.level().permits(Class::Write) {
            Some("read-only: press W to arm a write session".into())
        } else {
            None
        }
    }

    fn fields(&self) -> Map<String, Value> {
        let mut fields = Map::new();
        if let Some((_, reason)) = self.armed {
            fields.insert("session_reason".into(), json!(reason));
        }
        fields
    }

    fn gone(&self) -> bool {
        self.sink.is_cancelled()
    }

    fn going(&self) -> Waiting<'_> {
        Box::pin(self.sink.cancelled())
    }

    fn ledger_changed<'a>(&'a self, entries: &'a [Entry]) -> Waiting<'a> {
        // The exit guard counts a write in flight.
        Box::pin(tell(self.sink, SafetyEvent::Ledger(entries.to_vec())))
    }

    /// A revert above the ledger's light `y` (an agent's entry, or one
    /// above T1) is a write, so it needs the armed session too (#2968).
    fn revert_refusal(&self, entry: &Entry, _at: &bacnet_ops::DeviceAddress) -> Option<String> {
        let light = crate::tui::safety::revert::light(entry);
        (!light && !self.armed()).then(|| "read-only: press W to arm a write session".into())
    }

    /// The TUI may: an operator's revert after a restart asks a routed
    /// device's network, or the whole internetwork for an entry kept
    /// without an address, before giving up on it.
    fn may_look(&self) -> bool {
        true
    }

    fn person(&self) -> bool {
        true
    }

    fn cert_files(&self) -> Option<&CertFiles> {
        Some(self.certs)
    }
}

/// The locked desk, the session's arming, and which Files each device's
/// BACnet/SC ports name, as read this session.
struct Runner<'a> {
    options: &'a SafetyOptions,
    desk: Desk,
    armed: Armed,
    certs: CertFiles,
}

/// A lent job's run: each target's result, when it ends.
pub(crate) type Running<'a> = std::pin::Pin<Box<dyn Future<Output = Vec<Sent>> + Send + 'a>>;

/// A job another front end runs on this session's desk: an attached
/// agent's write or revert (#2185). It reports each target's outcome.
pub(crate) trait Lent: Send {
    /// Run it on `desk` for `host`, this session.
    fn run<'a>(self, desk: &'a mut Desk, host: &'a dyn Caller) -> Running<'a>;
}

/// No jobs without the `mcp` feature.
impl Lent for std::convert::Infallible {
    fn run<'a>(self, _: &'a mut Desk, _: &'a dyn Caller) -> Running<'a> {
        match self {}
    }
}

#[cfg(feature = "mcp")]
impl<T: TransportPort + 'static> Lent for bacnet_mcp::attach::DeskJob<T> {
    fn run<'a>(self, desk: &'a mut Desk, host: &'a dyn Caller) -> Running<'a> {
        Box::pin(bacnet_mcp::attach::DeskJob::run(self, desk, host))
    }
}

/// The request id an agent's outcome is reported under: never one of the
/// app's, which start at 1.
pub(crate) const AGENT_REQ: u64 = 0;

/// The next lent job, or never once there are none to come.
async fn lent<J>(jobs: &mut Option<mpsc::Receiver<J>>) -> Option<J> {
    match jobs {
        Some(jobs) => jobs.recv().await,
        None => std::future::pending().await,
    }
}

/// Serve write session requests until `commands` closes, and the jobs
/// lent this desk meanwhile. Each runs to its end before the next: both
/// receivers are cancel-safe, and neither holds a lock while unpolled.
pub(crate) async fn run<T: TransportPort + 'static, J: Lent>(
    client: &BACnetClient<T>,
    sink: &EventSink,
    (mut commands, mut jobs): (mpsc::Receiver<SafetyCommand>, Option<mpsc::Receiver<J>>),
    rate: &RequestLimits,
    options: &SafetyOptions,
    local: &str,
) {
    let mut runner = Runner {
        options,
        desk: Desk::open(
            options.workspace.as_deref(),
            context(options, local),
            Origin::default(),
        ),
        armed: None,
        certs: CertFiles::new(),
    };
    let caller = Session {
        options,
        armed: &None,
        sink,
        missing: None,
        certs: &runner.certs,
    };
    runner.desk.settle_abandoned(&caller).await;
    let (ledger, refused) = match runner.desk.ledger() {
        Some(ledger) => (ledger.entries().to_vec(), None),
        // Locked by another session: still list it, or say why it can't
        // be used.
        None => listed(options.workspace.as_deref()),
    };
    tell(
        sink,
        SafetyEvent::Ready {
            policy: options.policy.clone(),
            workspace: options.workspace.is_some(),
            run: run_id().into(),
            ledger,
            refused,
        },
    )
    .await;
    loop {
        tokio::select! {
            biased;
            command = commands.recv() => match command {
                Some(command) => runner.handle(client, sink, rate, command).await,
                None => break,
            },
            job = lent(&mut jobs) => match job {
                Some(job) => runner.lend(sink, job).await,
                None => jobs = None,
            },
        }
    }
    // A job still queued is dropped unrun: its agent hears nothing was sent.
}

/// The reason a `declined` record gives for a confirmation its session's
/// end cleared, by a reconnect or a disconnect (#3022).
pub(crate) const SESSION_ENDED: &str = "session-ended";

/// What a `declined` record says of `change`: a write's targets and tier;
/// for a revert-all, every entry of it, those of the devices confirmed
/// before this one and after it too (#2988), with the device declined; a
/// device management request as its own record gives it, without its
/// password (the app dropped it).
fn declined(change: &Change) -> Value {
    match change {
        Change::Write(preview) => {
            let items: Vec<Value> = preview.items.iter().map(item_json).collect();
            json!({ "items": items, "tier": preview.gate.name() })
        }
        Change::Revert(revert) => {
            let after = revert.rest.iter().flat_map(|group| &group.entries);
            let all = revert.confirmed.iter().chain(&revert.group.entries);
            let ids: Vec<u64> = all.chain(after).map(|e| e.id).collect();
            let device = revert.group.device;
            json!({ "revert": ids, "device": device, "tier": revert.gate().name() })
        }
        Change::Device(request) => request.audit_json(),
    }
}

impl<'a> Runner<'a> {
    /// Run `job` on this desk for an attached agent, then show the ledger
    /// and how it went.
    async fn lend<J: Lent>(&mut self, sink: &EventSink, job: J) {
        let host = Session {
            options: self.options,
            armed: &self.armed,
            sink,
            missing: None,
            certs: &self.certs,
        };
        let outcomes = job.run(&mut self.desk, &host).await;
        tell(sink, SafetyEvent::Ledger(self.desk.entries())).await;
        if !outcomes.is_empty() {
            let req = AGENT_REQ;
            tell(sink, SafetyEvent::Done { req, outcomes }).await;
        }
    }

    fn caller<'s>(&'s self, sink: &'s EventSink) -> Session<'s> {
        Session {
            options: self.options,
            armed: &self.armed,
            sink,
            missing: self.desk.missing(),
            certs: &self.certs,
        }
    }

    async fn refuse(
        &self,
        sink: &EventSink,
        req: Option<u64>,
        event: &str,
        reason: String,
        mut fields: Value,
    ) {
        tracing::warn!("{event} refused: {reason}");
        if let Value::Object(map) = &mut fields {
            map.insert(
                "outcome".into(),
                json!({ "result": "refused", "why": reason }),
            );
        }
        self.desk.record(&self.caller(sink), event, fields).await;
        tell(sink, SafetyEvent::Refused { req, reason }).await;
    }

    async fn handle<T: TransportPort + 'static>(
        &mut self,
        client: &BACnetClient<T>,
        sink: &EventSink,
        rate: &RequestLimits,
        command: SafetyCommand,
    ) {
        match command {
            SafetyCommand::Arm { reason, minutes } => {
                let refusal = if self.options.passive {
                    Some(PASSIVE.to_string())
                } else if self.options.policy.writes == Writes::Never {
                    Some("this profile sets writes = \"never\"".into())
                } else if let Some(why) = self.desk.missing() {
                    Some(why.to_string())
                } else if !(1..=MAX_MINUTES).contains(&minutes) {
                    Some(format!("a session lasts 1 to {MAX_MINUTES} minutes"))
                } else {
                    None
                };
                if let Some(why) = refusal {
                    let fields = json!({ "reason": reason, "minutes": minutes });
                    return self.refuse(sink, None, "arm", why, fields).await;
                }
                let until = Instant::now() + Duration::from_secs(u64::from(minutes) * 60);
                self.armed = Some((until, reason.clone()));
                let fields = json!({ "reason": reason, "minutes": minutes });
                self.desk.record(&self.caller(sink), "arm", fields).await;
                tell(sink, SafetyEvent::Armed { minutes }).await;
            }
            SafetyCommand::Disarm { expired } => {
                if self.armed.is_some() {
                    let why = if expired { "expired" } else { "user" };
                    let fields = json!({ "why": why });
                    self.desk.record(&self.caller(sink), "disarm", fields).await;
                    self.armed = None;
                }
                tell(sink, SafetyEvent::Disarmed).await;
            }
            SafetyCommand::Declined { change, ended } => {
                let mut fields = declined(&change);
                // One its session's end cleared says so (#3022); the
                // person's own decline gives no reason, as before.
                if ended {
                    fields["why"] = json!(SESSION_ENDED);
                }
                self.desk
                    .record(&self.caller(sink), "declined", fields)
                    .await;
            }
            SafetyCommand::Manage { req, request } => {
                self.manage(client, sink, rate, req, *request).await;
            }
            SafetyCommand::Prepare {
                req,
                mut specs,
                batch,
                named,
            } => {
                let caller = self.caller(sink);
                if let Some(why) = caller.refusal() {
                    return self
                        .refuse(sink, Some(req), "prepare", why, json!({}))
                        .await;
                }
                // A device named by its instance goes where its device
                // answers as it, asked after one Who-Is for it (#2824).
                if let Some((instance, network)) = named {
                    match placed(client, rate, instance, network).await {
                        Ok(address) => {
                            for spec in &mut specs {
                                spec.address = address.clone();
                            }
                        }
                        Err(why) => {
                            let fields = json!({ "device": instance });
                            return self.refuse(sink, Some(req), "prepare", why, fields).await;
                        }
                    }
                }
                let dangerous = self.options.policy.dangerous;
                let prepared = self
                    .desk
                    .prepare(client, rate, &caller, &specs, batch, dangerous)
                    .await;
                if let Err(Unplanned::Unrecordable { preview, why }) = &prepared {
                    self.desk.not_sent(&caller, preview, why).await;
                }
                let event = match prepared {
                    Ok(preview) => SafetyEvent::Preview {
                        req,
                        preview: Box::new(preview),
                    },
                    Err(unplanned) => SafetyEvent::Refused {
                        req: Some(req),
                        reason: unplanned.into(),
                    },
                };
                tell(sink, event).await;
            }
            SafetyCommand::Execute { req, preview } => {
                let dangerous = self.options.policy.dangerous;
                let refusal = self
                    .desk
                    .write_refusal(&self.caller(sink), &preview, dangerous);
                if let Some(why) = refusal {
                    let items: Vec<Value> = preview.items.iter().map(item_json).collect();
                    let fields = json!({ "items": items, "tier": preview.gate.name() });
                    return self.refuse(sink, Some(req), "write", why, fields).await;
                }
                let caller = Session {
                    options: self.options,
                    armed: &self.armed,
                    sink,
                    missing: None,
                    certs: &self.certs,
                };
                let outcomes = self
                    .desk
                    .execute(client, rate, &caller, &preview, dangerous)
                    .await;
                // The ledger first, so the UI never shows a result without it.
                tell(sink, SafetyEvent::Ledger(self.desk.entries())).await;
                tell(sink, SafetyEvent::Done { req, outcomes }).await;
            }
            SafetyCommand::Revert { req, entries } => {
                let refusal = if self.options.passive {
                    Some(PASSIVE.to_string())
                } else {
                    self.desk.missing().map(str::to_string)
                };
                if let Some(why) = refusal {
                    return self.refuse(sink, Some(req), "revert", why, json!({})).await;
                }
                let caller = Session {
                    options: self.options,
                    armed: &self.armed,
                    sink,
                    missing: None,
                    certs: &self.certs,
                };
                // Only what was confirmed, as it was shown (#2968). One the
                // ledger has changed since is left, audited and reported as
                // stale, as an agent's is (#2988).
                let held = self.desk.entries();
                let stale: Vec<&Entry> = entries.iter().filter(|e| !held.contains(e)).collect();
                if !stale.is_empty() {
                    let ids: Vec<u64> = stale.iter().map(|e| e.id).collect();
                    let detail = "the entries confirmed have changed";
                    let fields = json!({ "why": "stale", "detail": detail, "revert": ids });
                    self.desk.record(&caller, "declined", fields).await;
                }
                let mut left: Vec<Sent> = stale
                    .iter()
                    .map(|e| Sent {
                        label: e.label(),
                        outcome: Outcome::NotSent(STALE.into()),
                        entry: Some(e.id),
                        audit: None,
                    })
                    .collect();
                let confirmed = |e: &Entry| entries.contains(e);
                let done = self.desk.revert(client, rate, &caller, confirmed).await;
                let told = |s: &Sent| s.outcome.applied() != Some(true) || s.audit.is_some();
                left.extend(done.into_iter().map(Sent::from).filter(told));
                let ledger = self.desk.entries();
                let failed = ledger.len();
                tell(sink, SafetyEvent::Ledger(ledger)).await;
                tell(sink, SafetyEvent::Reverted { req, failed, left }).await;
            }
            SafetyCommand::Keep => {
                let labels: Vec<String> = self.desk.entries().iter().map(Entry::label).collect();
                let flagged = self.desk.keep_all();
                let mut fields = json!({ "entries": labels, "flagged": flagged });
                if !flagged {
                    fields["why"] = json!(self.desk.missing().unwrap_or_default());
                }
                self.desk.record(&self.caller(sink), "kept", fields).await;
                tell(sink, SafetyEvent::Ledger(self.desk.entries())).await;
            }
        }
    }
}
