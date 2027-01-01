//! Offline command boundary, execution diagnostics and fallible result output;
//! with `--connect`, one hub dial after an inventory without errors (#2889).

use crate::{args::Cli, output::OutputFormat};
use clap::{ArgMatches, CommandFactory, error::ErrorKind, parser::ValueSource};
use serde::Serialize;
use std::io::{self, Write};

#[cfg(feature = "sc-tls")]
mod authentication;
#[cfg(feature = "sc-tls")]
mod connect;
#[cfg(feature = "sc-tls")]
pub(crate) mod lint;
#[cfg(feature = "sc-tls")]
mod projection;
#[cfg(feature = "sc-tls")]
mod render;
#[cfg(feature = "sc-tls")]
pub(crate) use render::date;
#[cfg(all(test, feature = "sc-tls"))]
mod tests;

/// Where this node's hub check goes past the Annex AB.7.4 default by
/// default, and the setting that turns the name part off (#2855). Printed
/// by sc-check and shown on the TUI's credentials view.
#[cfg(any(feature = "sc-tls", feature = "tui"))]
pub(crate) const HUB_NAME_NOTE: &str = "Hub name: by default this node also requires the hub's certificate to name the hub URL's host (a DNS or IP SAN) and to permit server authentication, stricter than the Annex AB.7.4 default. --sc-hub-name-check off drops the name part; see https://github.com/jscott3201/rusty-bacnet/blob/dev/docs/sc-check.md#hub-name-verification";

const UNASSESSED: &[&str] = &[
    "issuer_authorization",
    "certificate_path",
    "peer_name_matching",
    "revocation",
    "remote_acceptance",
];

/// [`UNASSESSED`] after the acceptance row of `--sc-authentication` gave a
/// verdict (#2872): the TLS library then built and verified the path to a
/// CA of the CA file.
#[cfg(feature = "sc-tls")]
const UNASSESSED_AFTER_PATH: &[&str] = &[
    "issuer_authorization",
    "peer_name_matching",
    "revocation",
    "remote_acceptance",
];

/// What `--connect` needs besides `--sc-cert`, to dial as a one-shot would.
const CONNECT_NEEDS: [(&str, &str); 5] = [
    ("sc_ca", "--sc-ca"),
    ("sc_key", "--sc-key"),
    ("sc_url", "--sc-url"),
    ("sc_vmac", "--sc-vmac"),
    ("sc_device_uuid", "--sc-device-uuid"),
];

/// The SC dial settings `--connect` takes; offline they are refused.
/// `--sc-authentication` is in neither list (#2872): offline it is the
/// policy the files are checked against, and `--connect` dials under it.
const CONNECT_TAKES: [&str; 8] = [
    "sc_url",
    "sc_connect_timeout",
    "sc_key_exchange",
    "sc_peer_chain_limit",
    "sc_hub_name_check",
    "sc_hub_key_pin",
    "sc_vmac",
    "sc_device_uuid",
];

/// Validate only this command, retaining Clap's normal usage/help behavior.
pub(super) fn validate(matches: &ArgMatches) -> Result<(), clap::Error> {
    let Some(("sc-check", command)) = matches.subcommand() else {
        return Ok(());
    };
    if matches.get_one::<std::path::PathBuf>("sc_cert").is_none() {
        return Err(Cli::command().error(
            ErrorKind::MissingRequiredArgument,
            "sc-check requires --sc-cert <FILE>; --sc-ca and --sc-key are optional",
        ));
    }
    let connect = command.get_flag("connect");
    if connect {
        let missing: Vec<&str> = CONNECT_NEEDS
            .iter()
            .filter(|(id, _)| matches.value_source(id).is_none())
            .map(|(_, flag)| *flag)
            .collect();
        if !missing.is_empty() {
            return Err(Cli::command().error(
                ErrorKind::MissingRequiredArgument,
                format!(
                    "sc-check --connect dials the hub as a one-shot command would, so it \
                     also needs --sc-ca, --sc-key, --sc-url, --sc-vmac and \
                     --sc-device-uuid; missing: {}",
                    missing.join(", ")
                ),
            ));
        }
    }
    for (id, flag) in [
        ("interface", "--interface"),
        ("port", "--port"),
        ("broadcast", "--broadcast"),
        ("timeout", "--timeout"),
        ("min_interval_ms", "--min-interval-ms"),
        ("foreign_bbmd", "--foreign-bbmd"),
        ("bip_multicast", "--bip-multicast"),
        ("bip_multicast_ttl", "--bip-multicast-ttl"),
        ("bip_multicast_port", "--bip-multicast-port"),
        ("ttl", "--ttl"),
        ("renewal", "--renewal"),
        ("nat_global_address", "--nat-global-address"),
        ("ipv6", "--ipv6"),
        ("ipv6_interface", "--ipv6-interface"),
        ("device_instance", "--device-instance"),
        ("sc", "--sc"),
        ("sc_url", "--sc-url"),
        ("sc_failover_url", "--sc-failover-url"),
        ("sc_reconnect", "--sc-reconnect"),
        ("sc_connect_timeout", "--sc-connect-timeout"),
        ("sc_key_exchange", "--sc-key-exchange"),
        ("sc_peer_chain_limit", "--sc-peer-chain-limit"),
        ("sc_hub_name_check", "--sc-hub-name-check"),
        ("sc_hub_key_pin", "--sc-hub-key-pin"),
        ("sc_vmac", "--sc-vmac"),
        ("sc_device_uuid", "--sc-device-uuid"),
    ] {
        if matches.value_source(id) != Some(ValueSource::CommandLine) {
            continue;
        }
        let dial_setting = CONNECT_TAKES.contains(&id);
        if connect && dial_setting {
            continue;
        }
        let message = if connect {
            format!("{flag} is not used by sc-check --connect, which dials --sc-url once")
        } else if dial_setting {
            format!(
                "{flag} is a transport option and cannot be used with offline sc-check; \
                 add --connect to dial the hub"
            )
        } else {
            format!("{flag} is a transport option and cannot be used with offline sc-check")
        };
        return Err(Cli::command().error(ErrorKind::ArgumentConflict, message));
    }
    Ok(())
}

/// The hub connection `--connect` reports; a build without `sc-tls` makes
/// none.
#[cfg(feature = "sc-tls")]
type Connection = connect::Connection;
#[cfg(not(feature = "sc-tls"))]
type Connection = ();

#[derive(Serialize)]
struct Document<T> {
    outcome: &'static str,
    summary: Option<Summary>,
    inspection: Option<T>,
    diagnostics: Vec<Diagnostic>,
    unassessed: &'static [&'static str],
    error: Option<ExecutionError>,
    /// With `--connect`: the dial, once the inventory had no errors.
    connection: Option<Connection>,
}

#[derive(Default, Serialize)]
struct Summary {
    errors: usize,
    warnings: usize,
    notices: usize,
}

impl Summary {
    /// Count one diagnostic of `severity`.
    #[cfg(feature = "sc-tls")]
    fn count(&mut self, severity: &str) {
        match severity {
            "error" => self.errors += 1,
            "warning" => self.warnings += 1,
            _ => self.notices += 1,
        }
    }
}

#[derive(Serialize)]
struct Diagnostic {
    code: String,
    severity: &'static str,
    role: Option<&'static str>,
    index: Option<usize>,
    message: String,
    #[cfg(feature = "sc-tls")]
    #[serde(skip)]
    area: &'static str,
}

#[derive(Serialize)]
struct ExecutionError {
    category: &'static str,
    role: Option<&'static str>,
    index: Option<usize>,
    kind: Option<&'static str>,
    os_code: Option<i32>,
    message: &'static str,
}

fn json(document: &impl Serialize, output: &mut impl Write) -> io::Result<()> {
    use bacnet_ops::format::json::{Layout, write};
    write(&mut *output, document, Layout::Compact).map_err(io::Error::other)?;
    output.write_all(b"\n")?;
    output.flush()
}

fn output_failure(error: io::Error, stderr: &mut impl Write) -> u8 {
    let _ = writeln!(
        stderr,
        "Error: could not write or flush sc-check output ({})",
        error.kind()
    );
    let _ = stderr.flush();
    3
}

fn execution_error(
    error: ExecutionError,
    format: OutputFormat,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> u8 {
    if format == OutputFormat::Json {
        let document = Document::<()> {
            outcome: "not_completed",
            summary: None,
            inspection: None,
            diagnostics: Vec::new(),
            unassessed: UNASSESSED,
            error: Some(error),
            connection: None,
        };
        if let Err(error) = json(&document, stdout) {
            return output_failure(error, stderr);
        }
    } else {
        let _ = write!(
            stderr,
            "SC inspection could not complete: {}",
            error.category
        );
        if let Some(role) = error.role {
            let _ = write!(stderr, " {role}");
        }
        if let Some(index) = error.index {
            let _ = write!(stderr, "[{index}]");
        }
        if let Some(kind) = error.kind {
            let _ = write!(stderr, " ({kind})");
        }
        if let Some(code) = error.os_code {
            let _ = write!(stderr, " (OS code {code})");
        }
        let _ = writeln!(stderr, ": {}", error.message);
        let _ = stderr.flush();
    }
    3
}

/// Execute once with explicit writers, so output/flush failures control status.
/// With `connect`, an inventory without errors is followed by one hub dial:
/// in text after the inventory is written, in JSON in the same document.
pub(super) fn execute(
    cli: &Cli,
    at_unix: Option<i64>,
    connect: bool,
    format: OutputFormat,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> u8 {
    #[cfg(feature = "sc-tls")]
    {
        use bacnet_transport::sc_tls::inspection::inspect_sc_pem_files;
        let report = match inspect_sc_pem_files(
            cli.sc_cert.as_deref().expect("validated identity path"),
            cli.sc_ca.as_deref(),
            cli.sc_key.as_deref(),
            at_unix,
        ) {
            Ok(report) => report,
            Err(error) => {
                return execution_error(projection::input_error(error), format, stdout, stderr);
            }
        };
        let mut document = projection::completed(&report);
        // The files against `--sc-authentication` (#2872), in the one
        // order every diagnostic has.
        let policy = authentication::check(cli, &report);
        if authentication::path_assessed(&policy) {
            document.unassessed = UNASSESSED_AFTER_PATH;
        }
        for found in policy {
            if let Some(summary) = &mut document.summary {
                summary.count(found.severity);
            }
            document.diagnostics.push(found);
        }
        projection::sort(&mut document.diagnostics);
        let errors = document.summary.as_ref().is_some_and(|s| s.errors != 0);
        let dial = connect && !errors;
        let result = match format {
            OutputFormat::Json => {
                document.connection = dial.then(|| connect::dial(cli));
                json(&document, stdout)
            }
            OutputFormat::Table => render::human(&document, stdout)
                .and_then(|()| stdout.flush())
                .and_then(|()| {
                    document.connection = dial.then(|| connect::dial(cli));
                    match &document.connection {
                        Some(connection) => connect::human(connection, stdout),
                        None if connect => writeln!(
                            stdout,
                            "\nHub connection: not dialled, since the inventory has errors"
                        ),
                        None => Ok(()),
                    }
                })
                .and_then(|()| stdout.flush()),
        };
        let status = if errors {
            1
        } else if document.connection.as_ref().is_some_and(|c| !c.connected) {
            connect::DIAL_FAILED
        } else {
            0
        };
        match result {
            Ok(()) => status,
            Err(error) => output_failure(error, stderr),
        }
    }
    #[cfg(not(feature = "sc-tls"))]
    {
        let _ = (cli, at_unix, connect);
        execution_error(
            ExecutionError {
                category: "feature_unavailable",
                role: None,
                index: None,
                kind: None,
                os_code: None,
                message: "Install or rebuild bacnet-cli with --features sc-tls to inspect SC files.",
            },
            format,
            stdout,
            stderr,
        )
    }
}

/// The key pin of the first certificate in the PEM file `file`, opened from
/// `path`: the `spki_sha256` that `sc-check --sc-cert path` prints for
/// `identity[0]`, from the same bound and inspection, so the TUI's profile
/// editor adds the pin sc-check shows (#2903). In a chain file the first
/// certificate is the hub's own. With it, that certificate's subject,
/// escaped and bounded as the inspection gives it, so the editor can say
/// whose pin it added. A file sc-check can't inspect is refused with its
/// message; one it can't read, with the system's.
///
/// The caller opens the file, so it is opened once, as the caller checked
/// it (`tui::profile::checks::open_regular`).
#[cfg(all(feature = "sc-tls", feature = "tui"))]
pub(crate) fn certificate_pin(
    file: std::fs::File,
    path: &std::path::Path,
) -> Result<(bacnet_transport::sc::ScKeyPin, String), String> {
    use bacnet_transport::sc_tls::inspection::{MAX_INPUT_BYTES, inspect_sc_pem};
    use std::io::Read as _;
    // One byte past the bound, so the inspection refuses a larger file as
    // sc-check does.
    let mut pem = Vec::new();
    file.take(MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut pem)
        .map_err(|source| format!("Cannot read {}: {source}", path.display()))?;
    let report = inspect_sc_pem(&pem, None, None, None)
        .map_err(|error| projection::input_error(error).message.to_owned())?;
    let first = report.certificates.first();
    let pin = first
        .and_then(|certificate| certificate.spki_sha256)
        .ok_or("The file's first certificate could not be read, so it has no pin")?;
    let subject = first
        .and_then(|certificate| certificate.metadata.as_ref())
        .map_or("a subject that could not be read", |meta| meta.subject());
    Ok((pin, subject.to_owned()))
}
