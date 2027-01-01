//! `sc-check --connect` (#2889): once the inventory has no errors, dial the
//! hub once, as a one-shot command would with the same files and settings,
//! report what TLS negotiated or which phase of the dial failed, and
//! disconnect.

use std::io::{self, Write};
use std::net::Ipv4Addr;

use bacnet_ops::sc_report::ScTlsReport;
use bacnet_types::error::{Error, Refusal};
use serde::Serialize;

use crate::args::Cli;
use crate::sc_doctor::{self, Mark, PHASES, Phase, ScFailure};
use crate::transport::{TransportArgs, build_sc_client};

/// The exit status when the inventory had no errors but the dial, or its
/// configuration, failed: a refusal before any socket opens (a key-exchange
/// policy this build cannot meet, settings the transport refuses) counts
/// too. 4 is the write guard's across the CLI.
pub(super) const DIAL_FAILED: u8 = 5;

/// The hub connection's part of the report. The field names are the JSON
/// names.
#[derive(Serialize)]
pub(super) struct Connection {
    /// The hub dialled, `--sc-url`.
    hub_url: String,
    /// The peer chain limit the dial was configured with: the most
    /// certificates the hub could present. `tls.peer_chain_limit` is the
    /// one the session recorded (#2902).
    peer_chain_limit: usize,
    /// The authentication policy the dial was configured with (#2872):
    /// `any-supported` or `ml-dsa-required`. `tls.authentication_policy` is
    /// the one the session recorded.
    authentication_policy: &'static str,
    /// The hub name check the dial ran under (#2855): `required` or `off`.
    hub_name_check: &'static str,
    /// How many hub key pins the dial compared the hub's key with.
    hub_key_pins: usize,
    /// Whether the hub accepted the connection.
    pub(super) connected: bool,
    /// What TLS negotiated; null when not connected.
    tls: Option<ScTlsReport>,
    /// Why the dial failed; null when connected.
    failure: Option<Failure>,
}

/// A failed dial, as the TUI's connection doctor reads it.
#[derive(Serialize)]
struct Failure {
    /// The phase that failed (`url`, `dns`, `tcp`, `tls`, `websocket`,
    /// `connect`); null when the failure does not say.
    phase: Option<&'static str>,
    /// What failed, in a few words.
    summary: String,
    /// What to try.
    hint: String,
    /// The error's own text.
    detail: String,
    /// The BACnet error code that names the failure (Annex AB.7.5), by
    /// name; null when none does.
    error_code: Option<String>,
    /// The certificates a refused hub presented, leaf first; not verified.
    presented: Vec<Presented>,
    /// For a hub certificate for another host, the names it carries, as
    /// the text shows them under the hint (#2909); the JSON has them in
    /// `presented`.
    #[serde(skip)]
    names: Option<String>,
    /// The phase that failed, and each phase's mark, for the human
    /// timeline.
    #[serde(skip)]
    at: Option<Phase>,
    #[serde(skip)]
    marks: [Mark; 6],
}

/// One certificate a refused hub presented.
#[derive(Serialize)]
struct Presented {
    subject: String,
    issuer: String,
    not_after_unix: i64,
    #[serde(skip)]
    not_after: String,
    signature_algorithm: String,
    /// Its first DNS names and IP addresses, bounded (#2909).
    names: Vec<PresentedName>,
    /// How many more it carries.
    more_names: usize,
}

/// One name a refused hub's certificate carries.
#[derive(Serialize)]
struct PresentedName {
    /// The name as the certificate has it, a DNS name cut at 64
    /// characters. Not escaped here: the JSON writer escapes.
    name: String,
    /// Whether the name went on past the cut.
    cut: bool,
}

/// Dial the hub once with the command line's SC settings, and disconnect.
pub(super) fn dial(cli: &Cli) -> Connection {
    let outcome = TransportArgs::from_cli(cli, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST)
        .map_err(|why| Error::InvalidConfig(Refusal::text(why)))
        .and_then(|args| run(&args));
    let (tls, failure) = match outcome {
        Ok(tls) => (tls, None),
        Err(error) => (None, Some(failure(&error))),
    };
    Connection {
        hub_url: cli.sc_url.clone().unwrap_or_default(),
        peer_chain_limit: cli.sc_peer_chain_limit.unwrap_or_default().get(),
        authentication_policy: cli.sc_authentication.unwrap_or_default().as_str(),
        hub_name_check: cli.sc_hub_name_check.unwrap_or_default().as_str(),
        hub_key_pins: cli.sc_hub_key_pin.len(),
        connected: failure.is_none(),
        tls,
        failure,
    }
}

fn run(args: &TransportArgs) -> Result<Option<ScTlsReport>, Error> {
    // One dial and one disconnect: the client's tasks run while `block_on`
    // polls, and nothing on the way blocks a worker.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            Error::InvalidConfig(Refusal::text(format!(
                "could not start the async runtime: {error}"
            )))
        })?;
    // On the heap, as `cli_main`'s state is: the main thread's stack is
    // 1 MiB on Windows (#950).
    runtime.block_on(Box::pin(async {
        let client = build_sc_client(args).await?;
        let tls = client
            .transport()
            .tls_session()
            .map(|session| ScTlsReport::of(&session));
        // The report is already taken; a disconnect that goes wrong says
        // nothing more about whether the hub accepts this node.
        let _ = client.stop().await;
        Ok(tls)
    }))
}

fn failure(error: &Error) -> Failure {
    let failure = ScFailure::from_error(error);
    let diagnosis = sc_doctor::diagnose(&failure.fault);
    let names = failure.mismatched_names().map(ToString::to_string);
    Failure {
        phase: diagnosis.failed.map(phase_key),
        summary: diagnosis.summary,
        hint: diagnosis.hint,
        detail: failure.detail,
        error_code: failure.code.map(|code| code.to_string()),
        presented: failure
            .presented
            .into_iter()
            .map(|cert| {
                let names = cert.names.unwrap_or_default();
                Presented {
                    subject: cert.subject,
                    issuer: cert.issuer,
                    not_after_unix: cert.not_after_unix,
                    not_after: cert.not_after,
                    signature_algorithm: cert.signature_algorithm,
                    names: names
                        .names
                        .iter()
                        .map(|name| PresentedName {
                            name: name.raw(),
                            cut: name.is_cut(),
                        })
                        .collect(),
                    more_names: names.more,
                }
            })
            .collect(),
        names,
        at: diagnosis.failed,
        marks: diagnosis.marks,
    }
}

/// A phase's JSON name.
fn phase_key(phase: Phase) -> &'static str {
    match phase {
        Phase::Url => "url",
        Phase::Dns => "dns",
        Phase::Tcp => "tcp",
        Phase::Tls => "tls",
        Phase::WebSocket => "websocket",
        Phase::Connect => "connect",
    }
}

/// The connection as text, after the inventory. The peer chain limit is
/// the session's own line once connected (#2902); a failed dial has no
/// session, so the header names the limit it dialled with.
pub(super) fn human(connection: &Connection, output: &mut impl Write) -> io::Result<()> {
    match connection.tls {
        Some(_) => writeln!(output, "\nHub connection: {}", connection.hub_url)?,
        None => writeln!(
            output,
            "\nHub connection: {} (peer chain limit {})",
            connection.hub_url, connection.peer_chain_limit
        )?,
    }
    // A failed dial has no session to say which policy it ran under.
    if connection.tls.is_none() && connection.authentication_policy != "any-supported" {
        writeln!(
            output,
            "  Authentication policy {}",
            connection.authentication_policy
        )?;
    }
    if connection.hub_name_check != "required" || connection.hub_key_pins > 0 {
        writeln!(
            output,
            "  Hub name check {}, {} key pin{}",
            connection.hub_name_check,
            connection.hub_key_pins,
            if connection.hub_key_pins == 1 {
                ""
            } else {
                "s"
            }
        )?;
    }
    if let Some(failure) = &connection.failure {
        return failed(failure, output);
    }
    writeln!(output, "  Connected, then disconnected.")?;
    for (label, text) in connection.tls.iter().flat_map(ScTlsReport::lines) {
        writeln!(output, "  {label}: {text}")?;
    }
    Ok(())
}

fn failed(failure: &Failure, output: &mut impl Write) -> io::Result<()> {
    match failure.at {
        Some(phase) => writeln!(output, "  Failed at {}: {}", phase.label(), failure.summary)?,
        None => writeln!(output, "  Failed: {}", failure.summary)?,
    }
    if failure.at.is_some() {
        let timeline: Vec<String> = PHASES
            .iter()
            .zip(failure.marks)
            .map(|(phase, mark)| {
                let mark = match mark {
                    Mark::Passed => "passed",
                    Mark::Failed => "failed",
                    Mark::NotReached => "not reached",
                    Mark::Unknown => "unknown",
                };
                format!("{} {mark}", phase.label())
            })
            .collect();
        writeln!(output, "  {}", timeline.join(", "))?;
    }
    writeln!(output, "  Hint: {}", failure.hint)?;
    if let Some(names) = &failure.names {
        writeln!(output, "  Names: {names} (as presented, not verified)")?;
    }
    // A hub's reason for a NAK is its own text. The transport escapes it;
    // this is printed escaped and bounded on its one line as well, so
    // nothing in it can pass for a line of the report.
    let detail = crate::screen_text::one_line(&failure.detail);
    match &failure.error_code {
        Some(code) => writeln!(output, "  Detail: {detail} (BACnet/SC error code {code})")?,
        None => writeln!(output, "  Detail: {detail}")?,
    }
    for (index, cert) in failure.presented.iter().enumerate() {
        writeln!(
            output,
            "  Presented {}: {}, issued by {}, not after {}, signed with {} (as presented, not verified)",
            index + 1,
            cert.subject,
            cert.issuer,
            cert.not_after,
            cert.signature_algorithm
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "connect_tests.rs"]
mod tests;
