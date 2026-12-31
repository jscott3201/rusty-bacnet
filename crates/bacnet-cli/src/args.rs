//! Command-line argument definitions.
//!
//! Split out of `main.rs` so that adding a flag or a subcommand does not push
//! that file into the 700-LOC cap enforced by `scripts/ci/check-file-size.sh`.
//! Dispatch stays in `main.rs`; this module is the clap surface only.

use std::{
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
};

use crate::foreign::ForeignBbmdArg;
use bacnet_types::primitives::BACnetTimeStamp;
use clap::builder::{OsStringValueParser, TypedValueParser};
use clap::{Parser, Subcommand, ValueEnum};

mod export;
mod mcp;
pub(crate) mod password;
mod sc_cert;

pub(crate) use export::ExportFormat;
pub(crate) use mcp::McpAction;
use password::PasswordArgs;
pub(crate) use sc_cert::ScCertStep;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum FileReadAccess {
    Stream,
    Record,
}

/// The tier `--accept-tier` names (#2979).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum AcceptTier {
    /// T1 and T2 changes.
    T2,
    /// Every tier.
    T3,
}

impl AcceptTier {
    /// The highest tier it accepts.
    pub(crate) fn tier(self) -> bacnet_tool::safety::Tier {
        match self {
            Self::T2 => bacnet_tool::safety::Tier::T2,
            Self::T3 => bacnet_tool::safety::Tier::T3,
        }
    }
}

#[derive(Debug, Parser)]
#[command(name = "bacnet", about = "BACnet command-line tool", version)]
pub(crate) struct Cli {
    /// Argument IDs explicitly supplied by the caller, captured before extraction.
    #[arg(skip)]
    pub(crate) explicit_args: Vec<String>,

    /// The subcommand's canonical name, captured before extraction, for the
    /// write guard's classification (`bacnet_tool::class`).
    #[arg(skip)]
    pub(crate) command_name: Option<String>,

    /// The profile a `write` or `writem` runs on, loaded by the write
    /// guard before anything is sent (#2979).
    #[cfg(feature = "tui")]
    #[arg(skip)]
    pub(crate) write_profile: Option<Box<crate::commands::write::WriteProfile>>,

    /// Let commands that change a device run: writes, object and file
    /// changes, alarm acknowledgment, time sync and unregister, and (with
    /// --yes or a typed confirmation) communication control and reinitialize.
    /// A write or writem also needs --profile, and above T1 a typed
    /// confirmation or --accept-tier. The TUI ignores it: its writes need an
    /// armed write session.
    #[arg(long, global = true)]
    pub(crate) allow_write: bool,

    /// Send a write or writem of this tier or lower without a typed
    /// confirmation: t2 accepts T1 and T2 changes, t3 every tier but a
    /// write for a person only (a Command object's Present_Value), which
    /// goes only at a terminal. Off a terminal a T2 or T3 change needs it;
    /// --allow-write alone covers T1.
    #[arg(long, global = true, value_name = "TIER")]
    pub(crate) accept_tier: Option<AcceptTier>,

    /// Confirm communication control and reinitialize without typing the
    /// target; they need it when stdin is not a terminal. It never stands
    /// in for --accept-tier.
    #[arg(long, global = true)]
    pub(crate) yes: bool,

    /// Network interface IP address to bind (omit to bind all of them; the
    /// TUI asks which).
    #[arg(short, long, global = true)]
    pub(crate) interface: Option<Ipv4Addr>,

    /// BACnet UDP port.
    #[arg(short, long, default_value_t = 0xBAC0, global = true)]
    pub(crate) port: u16,

    /// Share --port with other programs on this host that bind it the same
    /// way. Without it the CLI claims the port and fails at once when
    /// another program holds it. With it, each unicast to the port reaches
    /// only one of the programs on it, so replies can go astray. BACnet/IP
    /// and BACnet/IPv6 (--ipv6) only.
    #[arg(long, global = true)]
    pub(crate) share_port: bool,

    /// Broadcast address for WhoIs.
    #[arg(short, long, default_value = "255.255.255.255", global = true)]
    pub(crate) broadcast: Ipv4Addr,

    /// APDU timeout in milliseconds (1 to 4294967295).
    #[arg(
        short,
        long,
        default_value_t = 6000,
        global = true,
        value_parser = clap::value_parser!(u64).range(1..=MAX_TIMEOUT_MS)
    )]
    pub(crate) timeout: u64,

    /// Least time in milliseconds from the latest request to a device
    /// finishing to the next being sent, or from its send while it is still
    /// outstanding (0: none, at most 3600000), so paging a log or polling
    /// leaves a slow device room for others.
    #[arg(
        long,
        default_value_t = 0,
        global = true,
        value_parser = clap::value_parser!(u64)
            .range(..=MAX_MIN_INTERVAL_MS)
    )]
    pub(crate) min_interval_ms: u64,

    /// Size requests to NETWORK through the router at ROUTER (its address
    /// on this network, as whois-router prints it) to at most MAX_NPDU
    /// octets of NPDU, for this run. Repeat it for more paths. Without it a
    /// path uses 228 octets, the least every router must carry; set it below
    /// that for an older router that carries less, whose requests otherwise
    /// time out, or above it for a wider path. Goes before the command.
    // Not `global`: clap keeps a repeated global flag's values from one side
    // of the subcommand only, so some would be lost without a word.
    #[arg(
        long,
        value_name = "ROUTER/NETWORK=MAX_NPDU",
        value_parser = crate::routed_paths::parse_limit_arg
    )]
    pub(crate) routed_path_limit: Vec<crate::routed_paths::LimitArg>,

    /// Run as a foreign device registered with this BBMD (IP, host name, or
    /// either with :port), so broadcasts such as discover reach its network.
    /// A host name is looked up at start: until it first resolves, again 30
    /// s after each failure, and from then on alongside the registrations,
    /// at most every 30 s. A one-shot command waits for the registration
    /// first, and fails when the name doesn't resolve; it is renewed while
    /// the CLI runs.
    /// With --ipv6: an IPv6 address (ip, or ip in brackets with :port) or a host name,
    /// and --device-instance; a host name with --ipv6 and no
    /// --ipv6-interface must resolve at start.
    #[arg(long, global = true, value_name = "ADDR", value_parser = crate::foreign::parse_foreign_bbmd_cli_arg)]
    pub(crate) foreign_bbmd: Option<ForeignBbmdArg>,

    /// Time-to-live in seconds of a foreign-device registration: with
    /// --foreign-bbmd, register and discover --bbmd.
    #[arg(long, global = true, default_value_t = 300)]
    pub(crate) ttl: u16,

    /// Seconds between --foreign-bbmd registrations, less than --ttl
    /// (default: half the TTL). Behind NAT, renew often so the mapping the
    /// BBMD's replies use stays open.
    #[arg(long, global = true, value_name = "SECS")]
    pub(crate) renewal: Option<u64>,

    /// Our address and port as the --foreign-bbmd BBMD sees them, when a
    /// NAT router translates the registration (IPv4 ip:port). The TUI's
    /// Network screen uses it to find our FDT entry; it changes nothing
    /// sent.
    #[arg(long, global = true, value_name = "IP:PORT", value_parser = crate::foreign::parse_nat_global_arg)]
    pub(crate) nat_global_address: Option<SocketAddrV4>,

    /// Join this IPv4 multicast group (class D) as a B/IP-M node (Annex
    /// J.8): broadcasts such as discover go to the group, and only the
    /// group's broadcasts are taken. Needs --interface. BACnet/IP only.
    #[arg(long, global = true, value_name = "GROUP", value_parser = crate::multicast::parse_group_arg)]
    pub(crate) bip_multicast: Option<std::net::Ipv4Addr>,

    /// Multicast TTL for --bip-multicast, 1 to 255 (default 1, the local
    /// network only); raise it for a group that spans IP routers.
    #[arg(
        long,
        global = true,
        value_name = "TTL",
        default_value_t = 1,
        value_parser = clap::value_parser!(u8).range(1..)
    )]
    pub(crate) bip_multicast_ttl: u8,

    /// UDP port of the --bip-multicast group (default: --port). Several
    /// stacks on one host at one address each need their own --port, and
    /// share this one.
    #[arg(
        long,
        global = true,
        value_name = "PORT",
        value_parser = clap::value_parser!(u16).range(1..)
    )]
    pub(crate) bip_multicast_port: Option<u16>,

    /// Use BACnet/IPv6 transport.
    #[arg(long, global = true)]
    pub(crate) ipv6: bool,

    /// IPv6 interface address to bind.
    #[arg(long, global = true)]
    pub(crate) ipv6_interface: Option<String>,

    /// Device instance whose VMAC the CLI uses on --ipv6. Without it the CLI
    /// picks a random VMAC, which needs a multicast-capable link at start
    /// (Linux loopback has none).
    #[arg(long, global = true)]
    pub(crate) device_instance: Option<u32>,

    /// Use BACnet/SC transport.
    #[arg(long, global = true)]
    pub(crate) sc: bool,

    /// SC hub WebSocket URL.
    #[arg(long, global = true)]
    pub(crate) sc_url: Option<String>,

    /// SC failover hub WebSocket URL, used when the primary hub can't be
    /// reached or its reconnects run out. Turns on --sc-reconnect.
    #[arg(long, global = true, value_name = "URL")]
    pub(crate) sc_failover_url: Option<String>,

    /// Redial a lost SC hub connection with backoff (10 s doubling to 10 min,
    /// 10 attempts). A TUI profile does this unless it sets reconnect = false.
    #[arg(long, global = true)]
    pub(crate) sc_reconnect: bool,

    /// SC connect timeout in milliseconds, for each hub dial and handshake
    /// (1 to 600000; default 10000).
    #[arg(long, global = true, value_name = "MS",
          value_parser = crate::transport::parse_sc_connect_timeout_arg)]
    pub(crate) sc_connect_timeout: Option<u64>,

    /// SC TLS key-exchange policy: prefer-hybrid offers the hybrid
    /// post-quantum groups first and still accepts classical ones;
    /// classical-only is for a hub or middlebox known to mishandle the
    /// larger hybrid offer, never an answer to one failed handshake;
    /// hybrid-required refuses a hub without a hybrid group and is outside
    /// the standard's required profile (default prefer-hybrid). Refused off
    /// BACnet/SC: it needs --sc or a profile named with tui --profile, and
    /// mcp, offline sc-check, capture and mstp-ports refuse it; sc-check
    /// --connect takes it.
    #[arg(long, global = true, value_name = "POLICY",
          value_parser = crate::transport::parse_sc_key_exchange_arg)]
    pub(crate) sc_key_exchange: Option<bacnet_transport::sc::ScKeyExchangePolicy>,

    /// SC TLS authentication policy: any-supported (the default) verifies
    /// every signature algorithm the TLS library supports; ml-dsa-required
    /// verifies ML-DSA-65 and ML-DSA-87 alone, so it needs an ML-DSA CA
    /// file, certificate and key and --sc-key-exchange hybrid-required, and
    /// it refuses a hub that has only the standard's required profile: for
    /// a site whose every SC device verifies ML-DSA. Refused off BACnet/SC
    /// as --sc-key-exchange is, except that sc-check takes it offline too,
    /// to check a set of files against the policy.
    #[arg(long, global = true, value_name = "POLICY",
          value_parser = crate::transport::parse_sc_authentication_arg)]
    pub(crate) sc_authentication: Option<bacnet_transport::sc::ScAuthenticationPolicy>,

    /// SC peer chain limit: the most certificates the hub may present in
    /// the TLS handshake, its own included, 1 to 16 (default 4). A longer
    /// chain is refused before any of it is checked. Refused off BACnet/SC,
    /// and taken by sc-check --connect, as --sc-key-exchange is.
    #[arg(long, global = true, value_name = "COUNT",
          value_parser = crate::transport::parse_sc_peer_chain_limit_arg)]
    pub(crate) sc_peer_chain_limit: Option<bacnet_transport::sc::ScPeerChainLimit>,

    /// SC hub name check: required (the default) refuses a hub whose
    /// certificate does not name the --sc-url host; off accepts it once the
    /// chain, dates and key usage have passed, and warns for each
    /// connection. With no --sc-hub-key-pin, any holder of a certificate
    /// from a trusted CA who can take the hub's address can then pose as
    /// the hub. Hub dials only. Refused off BACnet/SC, and taken by sc-check
    /// --connect, as --sc-key-exchange is.
    #[arg(long, global = true, value_name = "CHECK",
          value_parser = crate::transport::parse_sc_hub_name_check_arg)]
    pub(crate) sc_hub_name_check: Option<bacnet_transport::sc::ScHubNameCheck>,

    /// SC hub key pin, repeatable up to 8: spki-sha256: and 64 hex digits
    /// (sc-check prints a certificate file's as spki_sha256). The hub's key
    /// must match one, in addition to every other check. Hub dials only.
    /// Refused off BACnet/SC, and taken by sc-check --connect, as
    /// --sc-key-exchange is.
    #[arg(long, global = true, value_name = "PIN",
          value_parser = crate::transport::parse_sc_key_pin_arg)]
    pub(crate) sc_hub_key_pin: Vec<bacnet_transport::sc::ScKeyPin>,

    /// SC trusted site CA PEM file (required for SC; no system-root fallback; read up to 1 MiB).
    // Validate emptiness only when constructing an SC client, not for discovery
    // or a feature-disabled build. Preserve native OS path bytes.
    #[arg(long, global = true, value_name = "FILE", value_parser = OsStringValueParser::new().map(PathBuf::from))]
    pub(crate) sc_ca: Option<PathBuf>,

    /// SC TLS certificate PEM file (read up to 1 MiB).
    #[arg(long, global = true)]
    pub(crate) sc_cert: Option<PathBuf>,

    /// SC TLS private key PEM file: one unencrypted key (read up to 1 MiB).
    #[arg(long, global = true)]
    pub(crate) sc_key: Option<PathBuf>,

    /// BACnet/SC local VMAC as 12 hex digits or colon-separated bytes.
    #[arg(long, global = true, value_parser = crate::transport::parse_sc_vmac_arg)]
    pub(crate) sc_vmac: Option<[u8; 6]>,

    /// BACnet/SC device UUID as 32 hex digits or RFC 4122 hyphenated text.
    #[arg(long, global = true, value_parser = crate::transport::parse_sc_device_uuid_arg)]
    pub(crate) sc_device_uuid: Option<[u8; 16]>,

    /// Join an MS/TP trunk as a master station on this serial port (see
    /// `bacnet mstp-ports`); needs --mstp-mac and the `serial` feature.
    /// B/IP, B/IPv6 and SC flags are refused with it.
    #[arg(long, global = true, value_name = "PORT")]
    pub(crate) mstp: Option<String>,

    /// MS/TP baud rate: 9600, 19200, 38400, 57600, 76800 or 115200.
    #[arg(long, global = true, value_name = "BAUD",
          default_value_t = crate::mstp::DEFAULT_BAUD, value_parser = crate::mstp::parse_baud)]
    pub(crate) mstp_baud: u32,

    /// This station's MS/TP MAC, 0 to 127; no other device on the trunk
    /// may have it. Required with --mstp.
    #[arg(long, global = true, value_name = "MAC",
          value_parser = crate::mstp::parse_master_mac)]
    pub(crate) mstp_mac: Option<u8>,

    /// Highest master MAC on the trunk (Max_Master), 0 to 127.
    #[arg(long, global = true, value_name = "MAC",
          default_value_t = crate::mstp::MAX_MASTER_MAC, value_parser = crate::mstp::parse_max_master)]
    pub(crate) mstp_max_master: u8,

    /// Frames this station sends per token (Max_Info_Frames), 1 to 255.
    #[arg(long, global = true, value_name = "N",
          default_value_t = 1, value_parser = crate::mstp::parse_max_info_frames)]
    pub(crate) mstp_max_info_frames: u8,

    /// Run this station's MS/TP token handling under SCHED_FIFO at this
    /// priority, 1 to 99 (Linux only). Needs CAP_SYS_NICE or an
    /// RLIMIT_RTPRIO of at least N; joining fails if it can't be applied.
    #[arg(long, global = true, value_name = "N",
          value_parser = crate::mstp_thread::parse_rt_priority)]
    pub(crate) mstp_rt_priority: Option<u8>,

    /// Pin this station's MS/TP token handling to these CPUs, such as 2 or
    /// 2,3 (Linux only); joining fails if the process may not use them.
    #[arg(long, global = true, value_name = "CPUS", value_delimiter = ',',
          value_parser = crate::mstp_thread::parse_cpu)]
    pub(crate) mstp_cpus: Vec<usize>,

    /// Output format: table or json, and csv for inventory alone; without
    /// it, a table at a terminal and JSON otherwise. A format the command
    /// doesn't print is refused.
    #[arg(long, global = true, value_enum)]
    pub(crate) format: Option<crate::formats::Format>,

    /// JSON output shorthand; it outranks --format.
    #[arg(long, global = true)]
    pub(crate) json: bool,

    /// Verbosity (-v, -vv, -vvv).
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    pub(crate) verbose: u8,

    /// With no command, print the usage instead of opening the terminal UI
    /// (as does BACNET_NO_TUI set to anything but "" or "0").
    #[arg(long)]
    pub(crate) no_tui: bool,

    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

impl Cli {
    /// What `--allow-write`, `--yes` and `--accept-tier` allow.
    pub(crate) fn policy(&self) -> crate::core::guard::Policy {
        crate::core::guard::Policy {
            allow_write: self.allow_write,
            yes: self.yes,
            accept: self.accept_tier.map(AcceptTier::tier),
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Inspect local SC credential files offline; with --connect, then dial the hub once.
    ///
    /// Requires --sc-cert; --sc-ca and --sc-key are optional. This advisory
    /// inventory does not establish TLS acceptance or change connection policy.
    /// --connect also needs --sc-ca, --sc-key, --sc-url, --sc-vmac and
    /// --sc-device-uuid.
    ScCheck {
        /// Inspect at this signed Unix second instead of sampling the clock.
        #[arg(long, value_name = "SECONDS", allow_hyphen_values = true)]
        at_unix: Option<i64>,
        /// After an inventory without errors, dial the hub at --sc-url once,
        /// report what TLS negotiated or which phase of the dial failed
        /// (exit 5), and disconnect. Takes --sc-connect-timeout,
        /// --sc-key-exchange, --sc-authentication, --sc-peer-chain-limit,
        /// --sc-hub-name-check and --sc-hub-key-pin.
        #[arg(long, conflicts_with = "at_unix")]
        connect: bool,
    },

    /// Open the full-screen terminal UI (read-only until W arms writes).
    ///
    /// Plain `bacnet` on a terminal opens it too, with these defaults.
    /// Opens the profile manager by default (B/IP, BACnet/SC and MS/TP
    /// profiles). Explicit transport flags without --profile make a
    /// nonpersistent B/IP, B/IPv6, SC or MS/TP connection.
    /// Writes need a profile, whose workspace holds the ledger and audit log.
    /// Needs an interactive terminal: stdin and stdout must be
    /// a TTY and TERM must not be "dumb".
    Tui {
        /// Named B/IP, BACnet/SC or MS/TP profile to preview before
        /// connecting.
        #[arg(long, value_name = "NAME", conflicts_with = "no_profile")]
        profile: Option<String>,
        /// Listen for B/IP announcements without sending. :find searches
        /// overheard I-Haves locally. No reads, registrations or writes.
        #[arg(long)]
        passive: bool,
        /// Listen to an MS/TP trunk on this serial port without transmitting:
        /// stations, token ring and errors on the MS/TP screen, where J finds
        /// a free MAC to join with. Takes --mstp-baud and
        /// --mstp-max-info-frames; not --mstp or a profile.
        #[arg(long, value_name = "PORT", conflicts_with = "profile")]
        mstp_monitor: Option<String>,
        /// Use global transport flags without reading or writing profiles.
        #[arg(long)]
        no_profile: bool,
        /// Frames per second for redraws (1-60).
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=60))]
        fps: u16,
        /// Also write log lines to this file (the in-app log pane is `L`).
        #[arg(long, value_name = "FILE")]
        log_file: Option<PathBuf>,
        /// Most confirmed requests a second the device browser and the watch
        /// list send together, across all devices (0 for no cap). Each
        /// device has at most one outstanding at a time either way.
        #[arg(long, value_name = "N", default_value_t = 20)]
        max_rate: u32,
        /// Lifetime of the watch list's COV subscriptions, in seconds. They
        /// are renewed before it runs out and cancelled on exit.
        #[arg(long, value_name = "SECS", default_value_t = 300,
              value_parser = clap::value_parser!(u32).range(10..=28_800))]
        cov_lifetime: u32,
        /// Time from the start of one poll to the start of the next, for
        /// the watched points a device won't report by COV, in seconds.
        #[arg(long, value_name = "SECS", default_value_t = 10,
              value_parser = clap::value_parser!(u64).range(1..=3_600))]
        poll_interval: u64,
        /// Frames the Capture screen keeps; past that the oldest go.
        #[arg(long, value_name = "N", default_value_t = 50_000,
              value_parser = clap::value_parser!(u32).range(1..=1_000_000))]
        capture_ring: u32,
        /// Also capture B/IP traffic on the -p port from this network device
        /// with libpcap, for the Capture screen (needs the pcap feature and
        /// capture rights).
        #[arg(long, value_name = "DEVICE")]
        capture_device: Option<String>,
    },

    /// Serve an MCP server to an AI agent host (needs the `mcp`
    /// feature).
    ///
    /// `bacnet mcp serve --stdio --profile NAME` is what an agent host's
    /// configuration launches; `bacnet mcp authorize --profile NAME`, run
    /// once in a terminal, records the person's consent first.
    Mcp {
        #[command(subcommand)]
        action: McpAction,
    },

    /// Discover BACnet devices (WhoIs): a broadcast on this network alone,
    /// which no router passes on, unless --dnet, --global or --target says
    /// where else.
    #[command(alias = "whois")]
    Discover {
        /// Device instance range (e.g., "1000-2000").
        range: Option<String>,
        /// Seconds to wait for responses.
        #[arg(long, default_value_t = 3)]
        wait: u64,
        /// Send directed WhoIs to a specific address instead of broadcasting.
        #[arg(long, conflicts_with_all = ["dnet", "global"])]
        target: Option<String>,
        /// Register as foreign device with a BBMD before discovering, once
        /// (for --ttl seconds). --foreign-bbmd also renews and sends the
        /// Who-Is through the BBMD.
        #[arg(long)]
        bbmd: Option<String>,
        /// Broadcast on one remote network (1 to 65534) instead, through
        /// its router.
        #[arg(long, conflicts_with = "global", value_parser = crate::core::range::parse_dnet)]
        dnet: Option<u16>,
        /// Broadcast on every network instead: a global broadcast, which
        /// every router passes on. On a large routed site every device
        /// answers it.
        #[arg(long)]
        global: bool,
    },

    /// Find objects by name (WhoHas): a broadcast on this network alone,
    /// which no router passes on, unless --dnet, --global or --target says
    /// where else.
    #[command(alias = "whohas")]
    Find {
        /// Object name to find (quote a name with spaces). `--name NAME`
        /// says the same; give one or the other.
        #[arg(
            value_name = "NAME",
            required_unless_present = "name_flag",
            conflicts_with = "name_flag"
        )]
        name: Option<String>,
        /// Object name to find, as a flag: the same as the positional NAME.
        #[arg(long = "name", id = "name_flag", value_name = "NAME")]
        name_flag: Option<String>,
        /// Seconds to wait for responses.
        #[arg(long, default_value_t = 3)]
        wait: u64,
        /// Send a directed WhoHas to one station on this network instead
        /// of broadcasting.
        #[arg(long, conflicts_with_all = ["dnet", "global"])]
        target: Option<String>,
        /// Broadcast on one remote network (1 to 65534) instead, through
        /// its router.
        #[arg(long, conflicts_with = "global", value_parser = crate::core::range::parse_dnet)]
        dnet: Option<u16>,
        /// Broadcast on every network instead: a global broadcast, which
        /// every router passes on, and every device that hears it
        /// searches its objects.
        #[arg(long)]
        global: bool,
    },

    /// Read a property.
    #[command(alias = "rp")]
    Read {
        /// Target device (IP address or instance number).
        target: String,
        /// Object specifier, type:instance or type,instance (e.g.,
        /// analog-input:1, ai:1, analog-input,1).
        object: String,
        /// Property (e.g., present-value, pv).
        property: String,
    },

    /// Export a device's objects in another model's terms (experimental).
    Export {
        #[command(subcommand)]
        format: ExportFormat,
    },

    /// List a device's objects as point records: each one's name, units,
    /// state texts and whether it takes commands.
    ///
    /// Reads the device summary, its object list, then the objects in
    /// batches by ReadPropertyMultiple, a few objects a request. --format
    /// csv prints one row an object, --format json (or --json) the whole
    /// inventory with typed values; stdout carries only that, and a
    /// summary goes to stderr. If the device stops answering partway, what
    /// was read is still printed and the exit status is 1.
    Inventory {
        /// Target device (address, instance, or routed dnet:instance).
        target: String,
        /// Object types to read, comma-separated (ai,ao,msv, ...);
        /// default: every object, of any type.
        #[arg(long, value_name = "TYPES", value_delimiter = ',')]
        types: Vec<String>,
        /// Also read each object's Present_Value, Status_Flags, Event_State
        /// and Reliability, and the priority in control of a commandable
        /// one: four more properties an object (five on an output), so a
        /// request holds 3 to 5 objects.
        #[arg(long)]
        values: bool,
        /// Also read each object's COV_Increment, Min_Pres_Value,
        /// Max_Pres_Value, Relinquish_Default and Polarity, where it has
        /// them.
        #[arg(long)]
        settings: bool,
        /// Also read each object's Device_Type and Profile_Name, where it
        /// has them: two more properties an object.
        #[arg(long)]
        details: bool,
        /// Write device text exactly in the CSV; needs --format csv.
        /// Without it, a name, description, device type, profile name,
        /// state text or string value that starts with =, +, -, @, a tab or
        /// a carriage return gets an apostrophe before it, so a spreadsheet
        /// doesn't run it as a formula.
        #[arg(long)]
        csv_exact: bool,
    },

    /// Read multiple properties.
    #[command(alias = "rpm")]
    Readm {
        /// Target device.
        target: String,
        /// Object and property specs: "ai:1 pv,object-name ao:1 pv".
        specs: Vec<String>,
    },

    /// Write a property, through the profile's ledger and audit log.
    ///
    /// Needs --allow-write and --profile. The write is read first and
    /// previewed at its tier, as in the TUI: T1 goes at once, T2 asks for y
    /// and T3 for the device instance typed at a terminal; off a terminal
    /// T2 and T3 need --accept-tier.
    #[command(alias = "wp")]
    Write {
        /// The profile whose transport, write policy and workspace (its
        /// ledger and audit log) the write uses; transport flags are
        /// refused with it.
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
        /// Target device.
        target: String,
        /// Object specifier.
        object: String,
        /// Property.
        property: String,
        /// Value to write (e.g., 72.5, true, "string", null).
        value: String,
        /// Priority (1-16).
        #[arg(long)]
        priority: Option<bacnet_ops::Priority>,
    },

    /// Write multiple properties (WritePropertyMultiple), as write does.
    ///
    /// A batch is at least T2, so off a terminal it needs --accept-tier t2,
    /// or t3 when one of its writes is T3.
    #[command(alias = "wpm")]
    Writem {
        /// The profile whose transport, write policy and workspace the
        /// writes use, as write's.
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
        /// Target device.
        target: String,
        /// Each object, then its comma-separated writes, each with an
        /// optional @priority: "av:1 pv=72.5@8,on=Zone ao:1 pv=10". A comma
        /// ends a write only before a property and `=`, so a value may hold
        /// commas (`pv=object:ai,1`); quote one that holds `, mode=`.
        #[arg(required = true, num_args = 2..)]
        specs: Vec<String>,
    },

    /// Subscribe to COV notifications.
    #[command(alias = "cov")]
    Subscribe {
        /// Target device.
        target: String,
        /// Object specifier.
        object: String,
        /// Subscription lifetime in seconds. The subscription is renewed
        /// while the command watches and cancelled when it stops (Ctrl+C,
        /// or SIGTERM on Unix). 0 asks for one that never expires and stays
        /// after the CLI exits, which needs --allow-write.
        #[arg(long, default_value_t = crate::commands::subscribe::DEFAULT_LIFETIME)]
        lifetime: u32,
        /// Use confirmed notifications.
        #[arg(long)]
        confirmed: bool,
    },

    /// Device communication control.
    #[command(alias = "dcc")]
    Control {
        /// Target device.
        target: String,
        /// Action: enable, disable, disable-initiation.
        action: String,
        /// Duration in minutes.
        #[arg(long)]
        duration: Option<u16>,
        #[command(flatten)]
        password: PasswordArgs,
    },

    /// Reinitialize device.
    Reinit {
        /// Target device.
        target: String,
        /// State: coldstart, warmstart.
        state: String,
        #[command(flatten)]
        password: PasswordArgs,
    },

    /// Stage, validate and activate a BACnet/SC port's certificates, one
    /// step a command, through the profile's audit log.
    ///
    /// Needs --allow-write and --profile, and a terminal: each step goes
    /// once the device instance is typed, and --yes and --accept-tier don't
    /// cover it.
    ScCert {
        #[command(subcommand)]
        step: ScCertStep,
    },

    /// List the objects with an active event or an unacknowledged
    /// transition (GetEventInformation), following the device's pages.
    Alarms {
        /// Target device.
        target: String,
        /// Stop after this many objects.
        #[arg(long, default_value_t = crate::commands::alarms::DEFAULT_MAX_EVENTS,
              value_parser = clap::value_parser!(u32).range(1..))]
        max: u32,
    },

    /// List the objects in alarm (GetAlarmSummary).
    AlarmSummary {
        /// Target device.
        target: String,
    },

    /// List the event-initiating objects that match the filters
    /// (GetEnrollmentSummary).
    EnrollmentSummary {
        /// Target device.
        target: String,
        #[command(flatten)]
        filters: crate::commands::alarms::EnrollmentFilters,
    },

    /// Read a file from a device.
    FileRead {
        /// Target device.
        target: String,
        /// File object instance.
        file_instance: u32,
        /// BACnet file access mode.
        #[arg(long, value_enum, default_value = "stream")]
        access: FileReadAccess,
        /// Initial octet position or record index.
        #[arg(long, default_value_t = 0)]
        start: i32,
        /// Per-request octet or record window size.
        #[arg(long, default_value_t = 1024)]
        count: u32,
        /// Stream output file or required record output directory.
        #[arg(long)]
        output: Option<String>,
    },

    /// Write a file to a device.
    FileWrite {
        /// Target device.
        target: String,
        /// File object instance.
        file_instance: u32,
        /// Start position.
        #[arg(long, default_value_t = 0)]
        start: i32,
        /// Input file path.
        input: String,
        /// The profile whose transport sends it and whose audit log records
        /// it first. A File on a device whose Network Ports can't be read
        /// goes only with one, from a person at a terminal (#3117);
        /// transport flags are refused with it.
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
    },

    /// List the serial ports to pass to --mstp (a JSON array of names,
    /// possibly empty). Opens no port.
    MstpPorts,

    /// Read BBMD broadcast distribution table.
    Bdt {
        /// Target device.
        target: String,
    },

    /// Read BBMD foreign device table.
    Fdt {
        /// Target device.
        target: String,
    },

    /// Register as foreign device with BBMD, once, for --ttl seconds.
    Register {
        /// Target device.
        target: String,
    },

    /// Unregister from BBMD.
    Unregister {
        /// Target device.
        target: String,
    },

    /// List the routers on the local network and the networks they reach
    /// (Who-Is-Router-To-Network).
    WhoisRouter {
        /// Ask only the router at this address on the local network and list
        /// its own answers. It answers with a local broadcast, so a B/IP
        /// router on another IP subnet is heard only through a BBMD (see
        /// --foreign-bbmd); without one, no routers is the expected result.
        #[arg(long, value_name = "ADDRESS")]
        router: Option<String>,
        /// Ask only for the router to this network number (1 to 65534).
        #[arg(long, value_parser = clap::value_parser!(u16).range(1..=65534))]
        dnet: Option<u16>,
        /// Seconds to wait for responses.
        #[arg(long, default_value_t = 3)]
        wait: u64,
    },

    /// Read the routing table of the router at TARGET, on the local
    /// network, without changing it (an Initialize-Routing-Table query).
    RoutingTable {
        /// The router's address on the local network, as `whois-router`
        /// prints it.
        target: String,
        /// Seconds to wait for the router's first answer (0 to 3600).
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u64).range(0..=3600))]
        wait: u64,
    },

    /// Acknowledge an alarm.
    #[command(alias = "ack")]
    AckAlarm {
        /// Target device.
        target: String,
        /// Object specifier (e.g., ai:1 or ai,1).
        object: String,
        /// Event state to acknowledge (0=normal, 1=fault, etc.).
        #[arg(long)]
        state: u32,
        /// Acknowledgment source string.
        #[arg(long, default_value = "bacnet-cli")]
        source: String,
        /// Exact timestamp from the original event notification.
        #[arg(long, value_parser = crate::timestamp::parse_bacnet_timestamp)]
        timestamp: BACnetTimeStamp,
        /// Caller-selected time of acknowledgment.
        #[arg(long, value_parser = crate::timestamp::parse_bacnet_timestamp)]
        ack_time: BACnetTimeStamp,
    },

    /// Read a range of items from a list or log buffer.
    #[command(alias = "rr")]
    ReadRange {
        /// Target device.
        target: String,
        /// Object specifier (e.g., trend-log:1 or trend-log,1).
        object: String,
        /// Property (default: log-buffer).
        #[arg(default_value = "log-buffer")]
        property: String,
        #[command(flatten)]
        range: crate::commands::read_range::RangeOptions,
    },

    /// Create an object on a remote device.
    CreateObject {
        /// Target device.
        target: String,
        /// Object specifier (type:instance or type,instance, e.g., av:100).
        object: String,
    },

    /// Delete an object on a remote device.
    DeleteObject {
        /// Target device.
        target: String,
        /// Object specifier (type:instance or type,instance).
        object: String,
        /// The profile whose transport sends it and whose audit log records
        /// it first. A File on a device whose Network Ports can't be read
        /// goes only with one, from a person at a terminal (#3130);
        /// transport flags are refused with it.
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
    },

    /// Synchronize time with a device.
    #[command(alias = "ts")]
    TimeSync {
        /// Target device.
        target: String,
        /// Use UTC time synchronization.
        #[arg(long)]
        utc: bool,
    },

    /// Capture and decode BACnet packets.
    Capture {
        /// Read from a pcap file instead of live capture.
        #[arg(long)]
        read: Option<PathBuf>,
        /// Save captured packets to a pcap file.
        #[arg(long)]
        save: Option<PathBuf>,
        /// Suppress decoded output (use with --save).
        #[arg(long)]
        quiet: bool,
        /// Full protocol decode (BVLC/NPDU/APDU/service details).
        #[arg(long)]
        decode: bool,
        /// Network interface name for live capture (e.g., en0, eth0).
        #[arg(long)]
        device: Option<String>,
        /// Additional BPF filter expression, joined with `and` to "ip and udp
        /// port PORT", PORT being -p (47808 by default).
        #[arg(long)]
        filter: Option<String>,
        /// Stop after capturing N packets.
        #[arg(long)]
        count: Option<u64>,
        /// Maximum bytes to capture per packet.
        #[arg(long, default_value_t = 65535)]
        snaplen: u32,
    },
}

/// The longest request pacing interval, in the milliseconds the flag and a
/// profile take: `RequestSettings::MAX_MIN_REQUEST_INTERVAL`.
pub(crate) const MAX_MIN_INTERVAL_MS: u64 =
    bacnet_client::client::RequestSettings::MAX_MIN_REQUEST_INTERVAL.as_millis() as u64;

/// The longest APDU timeout: a Device states it in 32 bits of milliseconds,
/// and the client refuses more (and zero).
pub(crate) const MAX_TIMEOUT_MS: u64 = u32::MAX as u64;

/// A profile's `timeout_ms`, held to the range `--timeout` takes.
#[cfg(feature = "tui")]
pub(crate) fn check_timeout_ms(timeout_ms: u64) -> Result<(), String> {
    if (1..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
        Ok(())
    } else {
        Err(format!(
            "timeout_ms must be 1 to {MAX_TIMEOUT_MS}, got {timeout_ms}"
        ))
    }
}

/// The hardening settings of a BACnet/SC TLS configuration, as flags: the
/// argument id, the flag, what it sets and the profile key that sets it
/// otherwise (#2871, #2889, #2855, #2872). The hub name check can weaken a
/// configuration, which needs the refusal as much: an ignored opt-out would
/// let an operator believe the stack follows its default when it does not.
const SC_HARDENING_FLAGS: [(&str, &str, &str, &str); 5] = [
    (
        "sc_authentication",
        "--sc-authentication",
        "authentication policy",
        "authentication",
    ),
    (
        "sc_key_exchange",
        "--sc-key-exchange",
        "policy",
        "key_exchange",
    ),
    (
        "sc_peer_chain_limit",
        "--sc-peer-chain-limit",
        "limit",
        "peer_chain_limit",
    ),
    (
        "sc_hub_name_check",
        "--sc-hub-name-check",
        "hub name check",
        "hub_name_check",
    ),
    (
        "sc_hub_key_pin",
        "--sc-hub-key-pin",
        "hub key pins",
        "hub_key_pins",
    ),
];

/// Accept each of [`SC_HARDENING_FLAGS`] exactly where it reaches a
/// BACnet/SC TLS configuration, and refuse it everywhere else (#2871,
/// #2889): a hardening setting must not be accepted and then do nothing.
///
/// It reaches one with `--sc`, and through a profile named with
/// `tui --profile NAME` (resolving a profile that is not an SC one refuses
/// it). A terminal session without a name, plain `bacnet` included, runs on
/// the flags alone once a transport flag is given, and the flag is one.
/// `sc-check --connect` dials with both and takes them without `--sc`.
/// Four commands make no BACnet/SC connection from the command line at all,
/// `--sc` or not: `sc-check` without `--connect` is offline, `capture` and
/// `mstp-ports` open no BACnet link, and `mcp` takes its transport from a
/// profile only (`serve --profile` refuses transport flags, `serve
/// --passive`, `connect` and `authorize` build no link).
///
/// `--sc-authentication` is the one flag offline `sc-check` takes (#2872):
/// there it is the policy the files are checked against, so it does
/// something without a connection.
fn check_sc_hardening(matches: &clap::ArgMatches, named_profile: bool) -> Result<(), clap::Error> {
    use clap::error::ErrorKind::ArgumentConflict;
    for (id, flag, what, key) in SC_HARDENING_FLAGS {
        if matches.value_source(id) != Some(clap::parser::ValueSource::CommandLine) {
            continue;
        }
        if let Some(("sc-check", command)) = matches.subcommand()
            && command.get_flag("connect")
        {
            // `sc-check --connect` dials with it (#2889).
            continue;
        }
        if id == "sc_authentication" && matches.subcommand_name() == Some("sc-check") {
            // Offline, the files are checked against it.
            continue;
        }
        if let Some((name @ ("mcp" | "sc-check" | "capture" | "mstp-ports"), _)) =
            matches.subcommand()
        {
            let profile = if name == "mcp" {
                format!("; an MCP server takes the {what} from its profile's `{key}`")
            } else {
                String::new()
            };
            return Err(clap::Error::raw(
                ArgumentConflict,
                format!(
                    "{flag} does nothing with `bacnet {name}`, which makes no BACnet/SC \
                     connection from the command line{profile}\n"
                ),
            ));
        }
        if !(matches.get_flag("sc") || named_profile) {
            return Err(clap::Error::raw(
                ArgumentConflict,
                format!(
                    "{flag} applies only to BACnet/SC: give --sc, or name a BACnet/SC profile \
                     with `tui --profile NAME`\n"
                ),
            ));
        }
    }
    Ok(())
}

/// Refuse `--sc-authentication` with a key-exchange policy it cannot run
/// under (#2872), by the transport's own rule and before anything is read
/// or dialled. Two cases are left to a later check of the same rule: a
/// profile named with `tui --profile` may set the key exchange itself, so
/// the resolved profile is checked; and offline `sc-check` makes no
/// connection, so no key exchange is in play.
fn check_sc_authentication_pairing(
    matches: &clap::ArgMatches,
    named_profile: bool,
) -> Result<(), clap::Error> {
    use bacnet_transport::sc::{ScAuthenticationPolicy, ScKeyExchangePolicy};
    let given = |id| matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine);
    let offline_check = matches
        .subcommand_matches("sc-check")
        .is_some_and(|command| !command.get_flag("connect"));
    if !given("sc_authentication") || named_profile || offline_check {
        return Ok(());
    }
    let Some(policy) = matches.get_one::<ScAuthenticationPolicy>("sc_authentication") else {
        return Ok(());
    };
    let key_exchange = matches
        .get_one::<ScKeyExchangePolicy>("sc_key_exchange")
        .copied()
        .unwrap_or_default();
    match bacnet_ops::sc_report::authentication_needs(*policy, key_exchange) {
        Some(needed) => Err(clap::Error::raw(
            clap::error::ErrorKind::ArgumentConflict,
            format!(
                "--sc-authentication {policy} needs --sc-key-exchange {needed}, and the \
                 key-exchange policy here is {key_exchange}\n"
            ),
        )),
        None => Ok(()),
    }
}

/// Capture global argument provenance and validate cross-command requirements.
pub(crate) fn capture_sources(matches: &clap::ArgMatches) -> Result<Vec<String>, clap::Error> {
    let explicit: Vec<String> = matches
        .ids()
        .filter(|id| {
            matches.value_source(id.as_str()) == Some(clap::parser::ValueSource::CommandLine)
        })
        .map(ToString::to_string)
        .collect();
    let named_profile = matches
        .subcommand_matches("tui")
        .is_some_and(|tui| tui.get_one::<String>("profile").is_some());
    if matches.get_one::<u64>("renewal").is_some()
        && matches
            .get_one::<crate::foreign::ForeignBbmdArg>("foreign_bbmd")
            .is_none()
        && !named_profile
    {
        return Err(clap::Error::raw(
            clap::error::ErrorKind::MissingRequiredArgument,
            "--renewal requires --foreign-bbmd (or a named TUI profile containing a BBMD)",
        ));
    }
    crate::mstp::check_matches(matches)?;
    crate::routed_paths::check_matches(matches)?;
    check_sc_hardening(matches, named_profile)?;
    check_sc_authentication_pairing(matches, named_profile)?;
    // The pins as one set, by the transport's rules (#2855): each flag's
    // value parsed alone, so a ninth or a repeated pin is refused here.
    if let Some(pins) = matches.get_many::<bacnet_transport::sc::ScKeyPin>("sc_hub_key_pin") {
        let pins: Vec<_> = pins.copied().collect();
        crate::transport::sc_hub_key_pins(&pins).map_err(|why| {
            clap::Error::raw(clap::error::ErrorKind::ValueValidation, format!("{why}\n"))
        })?;
    }
    if matches
        .get_one::<std::net::SocketAddrV4>("nat_global_address")
        .is_some()
        && matches
            .get_one::<crate::foreign::ForeignBbmdArg>("foreign_bbmd")
            .is_none()
        && !named_profile
    {
        return Err(clap::Error::raw(
            clap::error::ErrorKind::MissingRequiredArgument,
            "--nat-global-address requires --foreign-bbmd (or a named TUI profile containing a BBMD)",
        ));
    }
    Ok(explicit)
}

#[cfg(test)]
mod reference;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod hub_check_tests;

#[cfg(test)]
mod authentication_tests;
