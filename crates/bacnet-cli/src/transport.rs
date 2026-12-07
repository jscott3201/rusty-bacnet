use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;

use bacnet_client::client::BACnetClient;
use bacnet_transport::bip::{BipMode, BipMulticast, BipTransport, ForeignDeviceConfig};
use bacnet_transport::bip6::{Bip6ForeignDeviceConfig, Bip6Transport};
use bacnet_types::error::Error;

/// CLI-level transport arguments for constructing a BACnet client.
#[allow(dead_code)]
#[derive(Clone)]
pub struct TransportArgs {
    pub interface: Ipv4Addr,
    pub port: u16,
    /// `--share-port` (#2366, #2385): share the B/IP or B/IPv6 port instead
    /// of claiming it.
    pub share_port: bool,
    pub broadcast: Ipv4Addr,
    pub timeout_ms: u64,
    pub min_interval_ms: u64,
    pub sc: bool,
    pub sc_url: Option<String>,
    /// The failover hub (#962): from a profile, or `--sc-failover-url`
    /// (#1831). It needs `sc_reconnect`.
    pub sc_failover_url: Option<String>,
    /// How a lost hub connection is redialled: from a profile (on by
    /// default), or `--sc-reconnect` / `--sc-failover-url`. `None` leaves a
    /// lost connection down.
    pub sc_reconnect: Option<bacnet_transport::sc::ScReconnectConfig>,
    /// The bound on each hub dial and handshake; `None` keeps the client's
    /// default.
    pub sc_connect_timeout_ms: Option<u64>,
    /// The TLS key-exchange policy of every hub dial (#2871): from a
    /// profile's `key_exchange`, or `--sc-key-exchange`; the default
    /// prefers a hybrid group.
    pub sc_key_exchange: bacnet_transport::sc::ScKeyExchangePolicy,
    /// The TLS authentication policy of every hub dial (#2872): from a
    /// profile's `authentication`, or `--sc-authentication`; the default
    /// verifies every algorithm the TLS library supports.
    pub sc_authentication: bacnet_transport::sc::ScAuthenticationPolicy,
    /// The most certificates a hub may present in each dial's handshake
    /// (#2889): from a profile's `peer_chain_limit`, or
    /// `--sc-peer-chain-limit`; the default is 4.
    pub sc_peer_chain_limit: bacnet_transport::sc::ScPeerChainLimit,
    /// Whether each hub dial checks that the hub's certificate names the
    /// URL's host (#2855): from a profile's `hub_name_check`, or
    /// `--sc-hub-name-check`; required by default.
    pub sc_hub_name_check: bacnet_transport::sc::ScHubNameCheck,
    /// The keys a hub's certificate must carry one of (#2855): from a
    /// profile's `hub_key_pins`, or `--sc-hub-key-pin`; none by default.
    pub sc_hub_key_pins: bacnet_transport::sc::ScHubKeyPins,
    pub sc_ca: Option<PathBuf>,
    pub sc_cert: Option<PathBuf>,
    pub sc_key: Option<PathBuf>,
    pub sc_vmac: Option<[u8; 6]>,
    pub sc_device_uuid: Option<[u8; 16]>,
    pub ipv6: bool,
    pub ipv6_interface: Option<Ipv6Addr>,
    pub device_instance: Option<u32>,
    /// `--foreign-bbmd`, with `--ttl` and `--renewal` (#938).
    pub foreign_device: Option<ForeignDeviceConfig>,
    /// `--foreign-bbmd` with `--ttl`, in a B/IPv6 session (#2365).
    pub bip6_foreign_device: Option<Bip6ForeignDeviceConfig>,
    /// `--nat-global-address` (#1943): our address as the BBMD records it
    /// behind a NAT router. Only the TUI's Network screen reads it.
    pub nat_global_address: Option<std::net::SocketAddrV4>,
    /// `--bip-multicast` and `--bip-multicast-ttl` (#941).
    pub multicast: Option<BipMulticast>,
    /// `--mstp` and its settings (#969).
    pub mstp: Option<crate::mstp::MstpArgs>,
}

impl TransportArgs {
    /// Collect the global transport flags, with the BACnet/IP interface and
    /// broadcast address already chosen by the caller.
    pub(crate) fn from_cli(
        cli: &crate::args::Cli,
        interface: Ipv4Addr,
        broadcast: Ipv4Addr,
    ) -> Result<Self, String> {
        let ipv6_interface = cli
            .ipv6_interface
            .as_deref()
            .map(|s| {
                s.parse::<Ipv6Addr>()
                    .map_err(|e| format!("invalid --ipv6-interface address '{s}': {e}"))
            })
            .transpose()?;
        if cli.foreign_bbmd.is_some() && cli.sc {
            return Err(
                "--foreign-bbmd requires BACnet/IP or BACnet/IPv6 (do not use --sc)".into(),
            );
        }
        // The BBMD of the session's transport (#2365).
        let (foreign_device, bip6_foreign_device) = match &cli.foreign_bbmd {
            Some(_) if cli.ipv6 && cli.renewal.is_some() => {
                return Err(
                    "--renewal applies only to B/IP: a B/IPv6 foreign device renews \
                     at half the --ttl, but never more often than every 30 s"
                        .into(),
                );
            }
            Some(bbmd) if cli.ipv6 => {
                let config = Bip6ForeignDeviceConfig {
                    bbmd: bbmd.bip6()?,
                    ttl: cli.ttl,
                };
                config
                    .check()
                    .map_err(|refusal| format!("--foreign-bbmd: {refusal}"))?;
                (None, Some(config))
            }
            Some(bbmd) => (
                crate::foreign::config(Some(bbmd.bip()?), cli.ttl, cli.renewal),
                None,
            ),
            None => (None, None),
        };
        let multicast = crate::multicast::from_cli(cli, interface)?;
        if let (Some(failover), Some(primary)) = (&cli.sc_failover_url, &cli.sc_url)
            && same_hub_url(failover, primary)
        {
            return Err("--sc-failover-url must differ from --sc-url".into());
        }
        Ok(Self {
            interface,
            port: cli.port,
            share_port: cli.share_port,
            broadcast,
            timeout_ms: cli.timeout,
            min_interval_ms: cli.min_interval_ms,
            sc: cli.sc,
            sc_url: cli.sc_url.clone(),
            sc_failover_url: cli.sc_failover_url.clone(),
            // A failover hub is only reached by reconnecting, so it brings
            // the default policy along.
            sc_reconnect: (cli.sc_reconnect || cli.sc_failover_url.is_some())
                .then(bacnet_transport::sc::ScReconnectConfig::default),
            sc_connect_timeout_ms: cli.sc_connect_timeout,
            sc_key_exchange: cli.sc_key_exchange.unwrap_or_default(),
            sc_authentication: cli.sc_authentication.unwrap_or_default(),
            sc_peer_chain_limit: cli.sc_peer_chain_limit.unwrap_or_default(),
            sc_hub_name_check: cli.sc_hub_name_check.unwrap_or_default(),
            sc_hub_key_pins: sc_hub_key_pins(&cli.sc_hub_key_pin)?,
            sc_ca: cli.sc_ca.clone(),
            sc_cert: cli.sc_cert.clone(),
            sc_key: cli.sc_key.clone(),
            sc_vmac: cli.sc_vmac,
            sc_device_uuid: cli.sc_device_uuid,
            ipv6: cli.ipv6,
            ipv6_interface,
            device_instance: cli.device_instance,
            foreign_device,
            bip6_foreign_device,
            nat_global_address: cli.nat_global_address,
            multicast,
            mstp: crate::mstp::MstpArgs::from_cli(cli)?,
        })
    }
}

fn parse_fixed_hex_array<const N: usize>(
    value: &str,
    label: &str,
    separators: &[char],
) -> Result<[u8; N], String> {
    let compact: String = value
        .trim()
        .chars()
        .filter(|ch| !separators.contains(ch))
        .collect();
    let expected_len = N * 2;
    if compact.len() != expected_len {
        return Err(format!("{label} must contain exactly {N} hex bytes"));
    }
    if !compact.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return Err(format!("{label} contains non-hex characters"));
    }

    let mut bytes = [0u8; N];
    for (index, byte) in bytes.iter_mut().enumerate() {
        let start = index * 2;
        *byte = u8::from_str_radix(&compact[start..start + 2], 16)
            .map_err(|e| format!("failed to parse {label}: {e}"))?;
    }
    Ok(bytes)
}

/// Parse a BACnet/SC VMAC CLI argument.
pub fn parse_sc_vmac_arg(value: &str) -> Result<[u8; 6], String> {
    let vmac = parse_fixed_hex_array::<6>(value, "SC VMAC", &[':', '-'])?;
    match vmac {
        bacnet_transport::sc_frame::UNKNOWN_VMAC => {
            Err("--sc-vmac must not be the reserved unknown VMAC".into())
        }
        bacnet_transport::sc_frame::BROADCAST_VMAC => {
            Err("--sc-vmac must not be the reserved broadcast VMAC".into())
        }
        _ => Ok(vmac),
    }
}

/// Parse a BACnet/SC device UUID CLI argument.
pub fn parse_sc_device_uuid_arg(value: &str) -> Result<[u8; 16], String> {
    let uuid = parse_fixed_hex_array::<16>(value, "SC device UUID", &['-'])?;
    if uuid == [0; 16] {
        return Err("--sc-device-uuid must not be all zero".into());
    }
    Ok(uuid)
}

/// Build a BACnet/IP (BIP) client from CLI transport arguments.
pub async fn build_bip_client(args: &TransportArgs) -> Result<BACnetClient<BipTransport>, Error> {
    BACnetClient::bip_builder()
        .interface(args.interface)
        .port(args.port)
        .share_wildcard_port(args.share_port)
        .broadcast_address(args.broadcast)
        .apdu_timeout_ms(args.timeout_ms)
        .min_request_interval_ms(args.min_interval_ms)
        .mode(
            args.foreign_device
                .clone()
                .map_or(BipMode::Normal, BipMode::Foreign),
        )
        .multicast(args.multicast)
        .build()
        .await
}

/// Build a BACnet/SC client from CLI transport arguments.
///
/// Builds the TLS configuration from the PEM files (trusting only the
/// explicit site CA bundle), lints them, and builds the SC client.
#[cfg(feature = "sc-tls")]
pub async fn build_sc_client(
    args: &TransportArgs,
) -> Result<
    BACnetClient<bacnet_transport::sc::ScTransport<bacnet_transport::sc_tls::TlsWebSocket>>,
    Error,
> {
    // Both steps after the dial are plain calls, so this future holds
    // nothing but the dial (`future_size_tests`).
    sc_client_builder(args)?
        .build()
        .await
        .inspect(log_sc_session)
        .inspect_err(log_sc_policy_hint)
}

/// Log what the hub connection negotiated, at info level (`-v`).
#[cfg(feature = "sc-tls")]
fn log_sc_session(
    client: &BACnetClient<
        bacnet_transport::sc::ScTransport<bacnet_transport::sc_tls::TlsWebSocket>,
    >,
) {
    if let Some(session) = client.transport().tls_session() {
        let report = bacnet_ops::sc_report::ScTlsReport::of(&session);
        tracing::info!(
            "SC: hub connection over {}; {}; policy {}; authentication {}; chain {}; \
             signature {}; leaf {}",
            report.summary(),
            report.handshake_text(),
            report.policy_text(),
            report.authentication_text(),
            report.chain_limit_text(),
            report.signature_text(),
            report.leaf_text()
        );
    }
}

/// Under a refusal by this end's key-exchange or authentication policy,
/// log the hint: the typed cause is in the error itself.
#[cfg(feature = "sc-tls")]
fn log_sc_policy_hint(error: &Error) {
    if let Some(hint) = sc_policy_hint(error) {
        tracing::error!("{hint}");
    }
}

/// The BACnet/SC client builder for CLI transport arguments, before it
/// dials: the TLS files loaded and linted, the hubs and identity set.
#[cfg(feature = "sc-tls")]
pub fn sc_client_builder(
    args: &TransportArgs,
) -> Result<bacnet_client::client::ScClientBuilder, Error> {
    use bacnet_transport::sc_tls::ScNodeTlsConfig;

    let cert_path = args
        .sc_cert
        .as_ref()
        .ok_or_else(|| Error::invalid_config("--sc-cert is required for BACnet/SC"))?;
    let key_path = args
        .sc_key
        .as_ref()
        .ok_or_else(|| Error::invalid_config("--sc-key is required for BACnet/SC"))?;
    let hub_url = args
        .sc_url
        .as_deref()
        .ok_or_else(|| Error::invalid_config("--sc-url is required for BACnet/SC"))?;
    let sc_vmac = args
        .sc_vmac
        .ok_or_else(|| Error::invalid_config("--sc-vmac is required for BACnet/SC"))?;
    let sc_device_uuid = args
        .sc_device_uuid
        .ok_or_else(|| Error::invalid_config("--sc-device-uuid is required for BACnet/SC"))?;
    let ca_path = args
        .sc_ca
        .as_ref()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| {
            Error::invalid_config("--sc-ca <FILE> is required for BACnet/SC; supply a nonempty site CA PEM path (no system-root fallback)")
        })?;

    // The transport reads the CA file first and checks it whole before it
    // reads the identity files. A file that can't be read or decoded, and
    // anything wrong with the CA bundle, is refused here; a chain
    // certificate or key that decodes but TLS can't use waits for the lint,
    // which explains it better.
    let tls = ScNodeTlsConfig::from_pem_files(ca_path, cert_path, key_path)
        .and_then(|tls| tls.with_key_exchange_policy(args.sc_key_exchange))
        // After the key exchange, which this policy is checked against.
        .and_then(|tls| tls.with_authentication_policy(args.sc_authentication))
        .and_then(|tls| tls.with_peer_chain_limit(args.sc_peer_chain_limit))
        .and_then(|tls| tls.with_hub_name_check(args.sc_hub_name_check))
        .and_then(|tls| tls.with_hub_key_pins(args.sc_hub_key_pins.clone()));
    if let Err(error) = &tls
        && !waits_for_lint(error)
    {
        return Err(Error::InvalidConfig(bacnet_types::error::Refusal::text(
            sc_tls_message(error),
        )));
    }

    // The pre-dial lint (#968), for one-shots and the TUI alike:
    // a hard failure stops here, before any socket. Warnings are logged (to
    // stderr in one-shots) and never block; the TUI confirms them earlier, so
    // a warning that first appears between that check and this one is only
    // logged (accepted by design). Inputs past the inspection limits are a
    // warning, not a refusal: the loader above already accepted them.
    let lint = crate::sc_check::lint::Lint::run(cert_path, Some(ca_path), Some(key_path), None)
        .map_err(|why| Error::InvalidConfig(bacnet_types::error::Refusal::text(why)))?;
    if let Some(refusal) = lint.refusal() {
        return Err(Error::InvalidConfig(bacnet_types::error::Refusal::text(
            refusal,
        )));
    }
    for warning in lint.of(crate::sc_check::lint::Weight::Warning) {
        tracing::warn!("{}", warning.text);
    }
    // The hub check (#2855), before any socket; each connection made with
    // the check off logs its own warning too.
    for warning in crate::sc_check::lint::hub_check(args.sc_hub_name_check, &args.sc_hub_key_pins) {
        tracing::warn!("{}", warning.text);
    }

    let tls_config = tls.map_err(|error| {
        Error::InvalidConfig(bacnet_types::error::Refusal::text(format!(
            "TLS config error: {}",
            sc_tls_message(&error)
        )))
    })?;

    let mut builder = BACnetClient::sc_builder()
        .hub_url(hub_url)
        .tls_config(tls_config)
        .vmac(sc_vmac)
        .device_uuid(sc_device_uuid)
        .apdu_timeout_ms(args.timeout_ms)
        .min_request_interval_ms(args.min_interval_ms);
    builder = builder.connect_timeout_ms(
        args.sc_connect_timeout_ms
            .unwrap_or(DEFAULT_SC_CONNECT_TIMEOUT_MS),
    );
    if let Some(policy) = args.sc_reconnect.clone() {
        builder = builder.reconnect(policy);
    }
    if let Some(failover) = &args.sc_failover_url {
        // The builder refuses a failover hub without a reconnect policy.
        builder = builder.failover_hub_url(failover);
    }
    Ok(builder)
}

/// Whether an SC TLS loading error is reported only after the pre-dial
/// lint: a chain certificate or a key that decodes but can't be used.
#[cfg(feature = "sc-tls")]
fn waits_for_lint(error: &bacnet_transport::sc_tls::ScTlsConfigError) -> bool {
    use bacnet_transport::sc_tls::{ScTlsConfigError as E, ScTlsInput};
    match error {
        E::UnusableCertificate { input, .. } => *input == ScTlsInput::CertificateChain,
        E::UnusableKey { .. } | E::KeyMismatch | E::Tls { .. } => true,
        _ => false,
    }
}

/// An SC TLS loading error, led by the flag that names the input at fault.
#[cfg(feature = "sc-tls")]
fn sc_tls_message(error: &bacnet_transport::sc_tls::ScTlsConfigError) -> String {
    use bacnet_transport::sc_tls::ScTlsInput;
    match error.input() {
        Some(ScTlsInput::CaBundle) => format!("--sc-ca: {error}"),
        Some(ScTlsInput::CertificateChain) => format!("--sc-cert: {error}"),
        Some(ScTlsInput::PrivateKey) => format!("--sc-key: {error}"),
        _ => error.to_string(),
    }
}

/// The connect timeout the CLI gives the SC client builder when none is
/// set: 10 s, the builder's own default (`ScClientBuilder::connect_timeout_ms`),
/// and a profile's.
#[cfg_attr(not(any(feature = "tui", feature = "sc-tls")), allow(dead_code))]
pub(crate) const DEFAULT_SC_CONNECT_TIMEOUT_MS: u64 = 10_000;

/// Whether two hub URLs name the same hub: compared with the scheme and
/// host lowercased and a trailing slash ignored.
pub(crate) fn same_hub_url(a: &str, b: &str) -> bool {
    fn normalized(url: &str) -> String {
        let url = url.trim();
        let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        let tail = tail.strip_suffix('/').unwrap_or(tail);
        format!(
            "{}://{}{tail}",
            scheme.to_ascii_lowercase(),
            authority.to_ascii_lowercase()
        )
    }
    normalized(a) == normalized(b)
}

/// The longest connect timeout a profile or `--sc-connect-timeout` takes.
pub(crate) const MAX_SC_CONNECT_TIMEOUT_MS: u64 = 600_000;

/// Why an SC connect timeout is out of range, if it is: zero would fail
/// every dial at once.
pub(crate) fn check_sc_connect_timeout(ms: u64) -> Result<(), String> {
    if (1..=MAX_SC_CONNECT_TIMEOUT_MS).contains(&ms) {
        Ok(())
    } else {
        Err(format!(
            "must be 1 to {MAX_SC_CONNECT_TIMEOUT_MS} ms, got {ms}"
        ))
    }
}

/// `--sc-key-exchange` and a profile's `key_exchange`: one of the names
/// the transport's own parser takes.
pub(crate) fn parse_sc_key_exchange_arg(
    s: &str,
) -> Result<bacnet_transport::sc::ScKeyExchangePolicy, String> {
    s.parse().map_err(|_| {
        let names: Vec<&str> = bacnet_transport::sc::ScKeyExchangePolicy::ALL
            .iter()
            .map(|policy| policy.as_str())
            .collect();
        format!(
            "'{s}' is not a key-exchange policy: use {}",
            names.join(", ")
        )
    })
}

/// `--sc-authentication` and a profile's `authentication`: one of the
/// names the transport's own parser takes.
pub(crate) fn parse_sc_authentication_arg(
    s: &str,
) -> Result<bacnet_transport::sc::ScAuthenticationPolicy, String> {
    s.parse().map_err(|_| {
        let names: Vec<&str> = bacnet_transport::sc::ScAuthenticationPolicy::ALL
            .iter()
            .map(|policy| policy.as_str())
            .collect();
        format!(
            "'{s}' is not an authentication policy: use {}",
            names.join(", ")
        )
    })
}

/// `--sc-peer-chain-limit` and a profile's `peer_chain_limit`: a count of
/// certificates, in the range the transport's own constructor takes.
pub(crate) fn parse_sc_peer_chain_limit_arg(
    s: &str,
) -> Result<bacnet_transport::sc::ScPeerChainLimit, String> {
    let count = s
        .parse::<usize>()
        .map_err(|_| format!("'{s}' is not a number of certificates"))?;
    bacnet_transport::sc::ScPeerChainLimit::new(count).map_err(|refusal| refusal.to_string())
}

/// `--sc-hub-name-check` and a profile's `hub_name_check`: `required` or
/// `off`, by the transport's own names.
pub(crate) fn parse_sc_hub_name_check_arg(
    s: &str,
) -> Result<bacnet_transport::sc::ScHubNameCheck, String> {
    s.parse()
        .map_err(|_| format!("'{s}' is not a hub name check: use required or off"))
}

/// `--sc-hub-key-pin` and each of a profile's `hub_key_pins`:
/// `spki-sha256:` and 64 hex digits, by the transport's own parser.
pub(crate) fn parse_sc_key_pin_arg(s: &str) -> Result<bacnet_transport::sc::ScKeyPin, String> {
    s.parse()
        .map_err(|error| format!("'{s}' is not a key pin: {error}"))
}

/// The `--sc-hub-key-pin` values as the transport's set: at most 8, none
/// twice, by its own rules.
pub(crate) fn sc_hub_key_pins(
    pins: &[bacnet_transport::sc::ScKeyPin],
) -> Result<bacnet_transport::sc::ScHubKeyPins, String> {
    bacnet_transport::sc::ScHubKeyPins::new(pins.iter().copied())
        .map_err(|refusal| format!("--sc-hub-key-pin: {refusal}"))
}

/// What to print under a failed BACnet/SC connect whose cause is this
/// end's key-exchange or authentication policy: the shared hint, which says
/// what to check and never offers a lower policy.
#[cfg(feature = "sc-tls")]
pub(crate) fn sc_policy_hint(error: &Error) -> Option<String> {
    use bacnet_transport::sc::{ScDisconnectCause, ScTlsFailure};
    match ScDisconnectCause::from_error(error) {
        ScDisconnectCause::Tls(ScTlsFailure::KeyExchange(failure)) => {
            Some(bacnet_ops::sc_report::key_exchange_hint(failure))
        }
        ScDisconnectCause::Tls(ScTlsFailure::Authentication(failure)) => {
            Some(bacnet_ops::sc_report::authentication_hint(failure))
        }
        _ => None,
    }
}

/// `--sc-connect-timeout`: milliseconds, 1 to [`MAX_SC_CONNECT_TIMEOUT_MS`].
pub(crate) fn parse_sc_connect_timeout_arg(s: &str) -> Result<u64, String> {
    let ms = s
        .parse::<u64>()
        .map_err(|_| format!("'{s}' is not a number of milliseconds"))?;
    check_sc_connect_timeout(ms)?;
    Ok(ms)
}

/// Build a BACnet/IPv6 (BIP6) client from CLI transport arguments.
pub async fn build_bip6_client(args: &TransportArgs) -> Result<BACnetClient<Bip6Transport>, Error> {
    let ipv6_addr = args.ipv6_interface.unwrap_or(Ipv6Addr::UNSPECIFIED);

    let mut builder = BACnetClient::bip6_builder()
        .interface(ipv6_addr)
        .port(args.port)
        .share_wildcard_port(args.share_port)
        .apdu_timeout_ms(args.timeout_ms)
        .min_request_interval_ms(args.min_interval_ms);

    if let Some(instance) = args.device_instance {
        builder = builder.device_instance(instance);
    }
    if let Some(foreign) = &args.bip6_foreign_device {
        builder = builder.foreign_device(foreign.clone());
    }

    builder.build().await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--share-port` reaches the B/IP client builder (#2366): on a port
    /// another socket holds, the claiming client's error names the opt-in,
    /// and a sharing one's says the port can't be shared. Windows decides a
    /// sharing bind beside a socket that set no options by the two sockets'
    /// accounts (Microsoft's SO_REUSEADDR table), so only the claiming case
    /// runs there.
    #[tokio::test]
    async fn the_share_port_flag_reaches_the_bip_client() {
        let holder = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = holder.local_addr().unwrap().port().to_string();
        for (share, says) in [(false, "share_wildcard_port"), (true, "can't be shared")] {
            if share && cfg!(windows) {
                continue;
            }
            let mut argv = vec!["bacnet".to_string(), "-p".into(), port.clone()];
            argv.extend(share.then(|| "--share-port".to_string()));
            argv.push("discover".into());
            let cli = crate::parse_on_large_stack(move || {
                <crate::args::Cli as clap::Parser>::try_parse_from(argv)
            })
            .unwrap();
            assert_eq!(cli.share_port, share);
            let args =
                TransportArgs::from_cli(&cli, Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST).unwrap();
            let Err(Error::Transport(refused)) = build_bip_client(&args).await else {
                panic!("the client started on a held port (share: {share})");
            };
            assert!(refused.to_string().contains(says), "{refused}");
        }
    }

    /// `--timeout` takes what the client takes (#2928): zero, and more
    /// than a Device can state, are refused by the parser, which names the
    /// flag.
    #[test]
    fn a_timeout_the_client_would_refuse_is_refused_by_the_flag() {
        let parse = |timeout: &'static str| {
            crate::parse_on_large_stack(move || {
                <crate::args::Cli as clap::Parser>::try_parse_from([
                    "bacnet",
                    "--timeout",
                    timeout,
                    "discover",
                ])
            })
        };
        for refused in ["0", "4294967296"] {
            let error = parse(refused).expect_err(refused).to_string();
            assert!(error.contains("--timeout"), "{error}");
            assert!(error.contains("1..=4294967295"), "{error}");
        }
        assert_eq!(parse("1").unwrap().timeout, 1);
        assert_eq!(parse("4294967295").unwrap().timeout, u64::from(u32::MAX));
    }

    /// `--share-port` reaches the B/IPv6 client builder too (#2385), with
    /// `--ipv6`: the same two errors on a held port, and the same Windows
    /// exception.
    #[tokio::test]
    async fn the_share_port_flag_reaches_the_bip6_client() {
        let holder = std::net::UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0)).unwrap();
        let port = holder.local_addr().unwrap().port().to_string();
        for (share, says) in [(false, "share_wildcard_port"), (true, "can't be shared")] {
            if share && cfg!(windows) {
                continue;
            }
            let mut argv = vec!["bacnet".to_string(), "-p".into(), port.clone()];
            argv.extend(["--ipv6", "--ipv6-interface", "::1"].map(String::from));
            argv.extend(["--device-instance", "2385"].map(String::from));
            argv.extend(share.then(|| "--share-port".to_string()));
            argv.push("discover".into());
            let cli = crate::parse_on_large_stack(move || {
                <crate::args::Cli as clap::Parser>::try_parse_from(argv)
            })
            .unwrap();
            assert_eq!((cli.ipv6, cli.share_port), (true, share));
            let args =
                TransportArgs::from_cli(&cli, Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST).unwrap();
            let Err(Error::Transport(refused)) = build_bip6_client(&args).await else {
                panic!("the client started on a held port (share: {share})");
            };
            assert!(refused.to_string().contains(says), "{refused}");
        }
    }

    #[cfg(feature = "sc-tls")]
    fn sc_args() -> TransportArgs {
        TransportArgs {
            interface: Ipv4Addr::UNSPECIFIED,
            port: 0xBAC0,
            share_port: false,
            broadcast: Ipv4Addr::BROADCAST,
            timeout_ms: 6000,
            min_interval_ms: 0,
            sc: true,
            sc_url: Some("wss://hub.example.com/bacnet".into()),
            sc_failover_url: None,
            sc_reconnect: None,
            sc_connect_timeout_ms: None,
            sc_key_exchange: Default::default(),
            sc_authentication: Default::default(),
            sc_peer_chain_limit: Default::default(),
            sc_hub_name_check: Default::default(),
            sc_hub_key_pins: Default::default(),
            sc_ca: Some(PathBuf::from("site-ca.pem")),
            sc_cert: Some(PathBuf::from("cert.pem")),
            sc_key: Some(PathBuf::from("key.pem")),
            sc_vmac: Some([0x22, 0x01, 0x02, 0x03, 0x04, 0x05]),
            sc_device_uuid: Some([0xAB; 16]),
            ipv6: false,
            ipv6_interface: None,
            device_instance: None,
            foreign_device: None,
            bip6_foreign_device: None,
            nat_global_address: None,
            multicast: None,
            mstp: None,
        }
    }

    #[test]
    fn parse_sc_vmac_arg_accepts_compact_and_separated_hex() {
        assert_eq!(
            parse_sc_vmac_arg("220102030405").unwrap(),
            [0x22, 0x01, 0x02, 0x03, 0x04, 0x05]
        );
        assert_eq!(
            parse_sc_vmac_arg("22:01:02:03:04:05").unwrap(),
            [0x22, 0x01, 0x02, 0x03, 0x04, 0x05]
        );
    }

    #[test]
    fn parse_sc_vmac_arg_rejects_reserved_values() {
        assert!(parse_sc_vmac_arg("00:00:00:00:00:00").is_err());
        assert!(parse_sc_vmac_arg("ff:ff:ff:ff:ff:ff").is_err());
    }

    #[test]
    fn parse_sc_device_uuid_arg_accepts_hyphenated_uuid() {
        assert_eq!(
            parse_sc_device_uuid_arg("00112233-4455-6677-8899-aabbccddeeff").unwrap(),
            [
                0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD,
                0xEE, 0xFF,
            ]
        );
    }

    #[test]
    fn parse_sc_device_uuid_arg_rejects_zero_uuid() {
        assert!(parse_sc_device_uuid_arg("00000000-0000-0000-0000-000000000000").is_err());
    }

    #[cfg(feature = "sc-tls")]
    #[tokio::test]
    async fn build_sc_client_requires_vmac_before_loading_tls_files() {
        let mut args = sc_args();
        args.sc_vmac = None;

        let result = build_sc_client(&args).await;
        assert!(matches!(
            result,
            Err(Error::InvalidConfig(refusal))
                if refusal.to_string().contains("--sc-vmac is required")
        ));
    }

    #[cfg(feature = "sc-tls")]
    #[tokio::test]
    async fn build_sc_client_requires_device_uuid_before_loading_tls_files() {
        let mut args = sc_args();
        args.sc_device_uuid = None;

        let result = build_sc_client(&args).await;
        assert!(matches!(
            result,
            Err(Error::InvalidConfig(refusal))
                if refusal.to_string().contains("--sc-device-uuid is required")
        ));
    }
}
