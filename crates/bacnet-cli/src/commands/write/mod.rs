//! `write` and `writem` (WriteProperty and WritePropertyMultiple), each
//! through a profile's ledger and audit log and confirmed by the tier of
//! what it sends, as the TUI and the MCP server write (#2979). The profile
//! is loaded before anything is sent ([`profile()`]); the writes are then
//! read, planned, confirmed and sent on the shared write desk (`desk`).
//! Both need the `tui` feature, which holds the profiles: without it a
//! write is refused, naming the feature. `sc-cert` (#2852) runs on the
//! same desk with its own steps (`sc_cert`), and so do a `file-write`
//! (`file_write`, #3117) and a `delete-object` (`delete_object`, #3130)
//! given a profile, each recorded through `recorded`.

#[cfg(feature = "tui")]
pub(crate) mod delete_object;
#[cfg(feature = "tui")]
pub(crate) mod desk;
#[cfg(feature = "tui")]
pub(crate) mod file_write;
#[cfg(feature = "tui")]
mod parse;
#[cfg(feature = "tui")]
pub(crate) mod profile;
#[cfg(feature = "tui")]
mod recorded;
#[cfg(feature = "tui")]
pub(crate) mod sc_cert;

use std::net::Ipv4Addr;
use std::sync::Arc;

use bacnet_client::client::BACnetClient;
use bacnet_transport::port::TransportPort;

use crate::args::{Cli, Command};
use crate::core::guard::Refusal;
use crate::output::OutputFormat;
use crate::transport::TransportArgs;

#[cfg(feature = "tui")]
pub(crate) use profile::WriteProfile;

/// Load the profile a `write`, `writem`, `sc-cert`, `file-write` or
/// `delete-object` names into `cli` before anything is sent
/// (`profile::load`); refused without the `tui` feature, which holds the
/// profiles. Any other command is left alone.
pub(crate) fn profile(cli: &mut Cli) -> Result<(), Refusal> {
    #[cfg(feature = "tui")]
    {
        let principal = crate::core::writer::principal();
        profile::load(cli, crate::tui::profile::store::Store::discover, principal)
    }
    #[cfg(not(feature = "tui"))]
    {
        use crate::core::guard::Reason;
        let command = match cli.command {
            Some(Command::Write { .. }) => "write",
            Some(Command::Writem { .. }) => "writem",
            Some(Command::ScCert { .. }) => "sc-cert",
            Some(Command::FileWrite {
                profile: Some(_), ..
            }) => "file-write",
            Some(Command::DeleteObject {
                profile: Some(_), ..
            }) => "delete-object",
            _ => return Ok(()),
        };
        let message = format!(
            "{command} needs the 'tui' feature, which holds the profiles whose ledger records a \
             write; rebuild with: cargo install bacnet-cli --features tui; nothing was sent"
        );
        Err(Refusal::because(
            Reason::FeatureRequired,
            command,
            Some(bacnet_tool::class::Class::Write),
            vec![],
            message,
        ))
    }
}

/// The transport a one-shot command runs on: a write's profile's, else
/// the command line's, binding `interface`.
pub(crate) fn transport_args(cli: &Cli, interface: Ipv4Addr) -> Result<TransportArgs, String> {
    #[cfg(feature = "tui")]
    if let Some(profile) = &cli.write_profile {
        // The thread flags schedule an MS/TP station, if the profile has one.
        if crate::mstp_thread::given(cli) && profile.args.mstp.is_none() {
            crate::mstp_thread::warn_unused(profile.workspace.transport);
        }
        return Ok(profile.args.clone());
    }
    TransportArgs::from_cli(cli, interface, cli.broadcast)
}

/// Run a `write` or `writem` whose profile [`profile()`] loaded: resolve its
/// target, plan, confirm and send it, then print each write's outcome.
pub(crate) async fn run<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    cli: &Cli,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "tui")]
    {
        let profile = cli
            .write_profile
            .as_deref()
            .ok_or("a write runs on the profile the write guard loaded")?;
        // Taken by the write guard, before the transport was built, and
        // back in the profile when the loan drops.
        let mut desk = profile.lend()?;
        let (target, request) = request(cli)?;
        let to = crate::resolve_destination(client, target).await?;
        let mut stdin = crate::core::guard::Stdin;
        let workspace = &profile.workspace;
        let done = crate::heap::boxed(|| {
            desk::send(client, workspace, &mut desk, &to, request, &mut stdin)
        })
        .await?;
        print(&done, format)
    }
    #[cfg(not(feature = "tui"))]
    {
        let _ = (client, cli, format);
        Err("write and writem need the 'tui' feature".into())
    }
}

/// Run an `sc-cert` step whose profile [`profile()`] loaded
/// (`sc_cert::run`); without the `tui` feature the write guard has refused
/// it already.
pub(crate) async fn run_sc_cert<T: TransportPort + 'static>(
    client: &Arc<BACnetClient<T>>,
    cli: &Cli,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "tui")]
    {
        sc_cert::run(client, cli, format).await
    }
    #[cfg(not(feature = "tui"))]
    {
        let _ = (client, cli, format);
        Err("sc-cert needs the 'tui' feature".into())
    }
}

/// The target and the writes `cli`'s `write` or `writem` asks for.
#[cfg(feature = "tui")]
fn request(cli: &Cli) -> Result<(&str, desk::Request), Box<dyn std::error::Error>> {
    use bacnet_ops::parse as grammar;
    use bacnet_types::primitives::ObjectIdentifier;
    let policy = cli.policy();
    let asked = |object, property, index, value: String, priority: Option<bacnet_ops::Priority>| {
        desk::Asked {
            object,
            property,
            index,
            value,
            priority: priority.map(bacnet_ops::Priority::get),
        }
    };
    match &cli.command {
        Some(Command::Write {
            target,
            object,
            property,
            value,
            priority,
            ..
        }) => {
            let (object_type, instance) = grammar::parse_object_specifier(object)?;
            let (property, index) = grammar::parse_property(property)?;
            let (_, inline) =
                grammar::parse_value_for_with_priority(object_type, property, index, value)?;
            // `72.5@8 --priority 10` names two: refused, never one picked.
            let priority = bacnet_ops::write::one_priority(inline, *priority)?;
            let object = ObjectIdentifier::new(object_type, instance)?;
            let text = parse::without_priority(value, inline).to_string();
            let writes = vec![asked(object, property, index, text, priority)];
            let request = desk::Request {
                command: "write",
                writes,
                batch: false,
                policy,
            };
            Ok((target.as_str(), request))
        }
        Some(Command::Writem { target, specs, .. }) => {
            let mut writes = Vec::new();
            for (object_type, instance, props) in parse::parse_write_multiple(specs)? {
                let object = ObjectIdentifier::new(object_type, instance)?;
                for (property, index, _, priority, text) in props {
                    writes.push(asked(object, property, index, text, priority));
                }
            }
            let request = desk::Request {
                command: "writem",
                writes,
                batch: true,
                policy,
            };
            Ok((target.as_str(), request))
        }
        _ => Err("not a write".into()),
    }
}

/// Print each write's outcome: `OK` and the ledger entries that keep what
/// was there, or, when a write wasn't acknowledged, an error naming each
/// such write and how it ended. A write whose outcome isn't in the audit log
/// went all the same: its line on stderr, or its `audit` in JSON, says why
/// (#2969).
#[cfg(feature = "tui")]
fn print(done: &desk::Done, format: OutputFormat) -> Result<(), Box<dyn std::error::Error>> {
    use bacnet_tool::safety::Outcome;
    if done.sent.iter().any(|sent| sent.outcome != Outcome::Ack) {
        let told: Vec<String> = (done.sent.iter())
            .filter(|sent| sent.outcome != Outcome::Ack || sent.audit.is_some())
            .map(|sent| format!("{}: {}", sent.label, sent.describe()))
            .collect();
        return Err(told.join("; ").into());
    }
    match format {
        OutputFormat::Table => {
            println!("{}", crate::output::success_text("OK", format));
            for sent in &done.sent {
                let entry = sent.entry.map_or_else(
                    || " (nothing to revert)".to_string(),
                    |id| format!(" (ledger entry {id})"),
                );
                println!("  {}{entry}", sent.label);
                if let Some(why) = &sent.audit {
                    crate::output::print_error(&format!(
                        "{} was written, but not recorded in the audit log: {why}",
                        sent.label
                    ));
                }
            }
        }
        OutputFormat::Json => {
            let results: Vec<serde_json::Value> = (done.sent.iter())
                .map(|sent| {
                    let mut result = serde_json::json!({
                        "target": sent.label,
                        "outcome": sent.outcome.json(),
                        "applied": sent.outcome.applied(),
                        "ledger_id": sent.entry,
                    });
                    if let Some(why) = &sent.audit {
                        result["audit"] = serde_json::json!(why);
                    }
                    result
                })
                .collect();
            let body = serde_json::json!({
                "status": "ok",
                "message": "OK",
                "device": done.device,
                "tier": format!("{:?}", done.tier),
                "results": results,
            });
            println!("{}", bacnet_ops::format::json::pretty(&body)?);
        }
    }
    Ok(())
}

#[cfg(all(test, not(feature = "tui")))]
#[path = "feature_tests.rs"]
mod feature_tests;
