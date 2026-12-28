//! The UI-free operations core of the `bacnet` tool, shared by its one-shot
//! commands, its terminal UI and its MCP server (#2064).
//!
//! Everything here works on a [`BACnetClient`](bacnet_client::client::BACnetClient)
//! and plain data, with no terminal, no ratatui and no MCP dependency, so
//! every front end reads targets, values and devices the same way and
//! obeys the same request limits:
//!
//! - [`target`]: the target grammar (`192.168.1.10`, `1234`, `2:1234`,
//!   `bip6:0x0004D2`, `mstp:5`, ...);
//! - [`parse`]: the object, property and value grammar (`ai:1`,
//!   `present-value[3]`, `72.5@8`);
//! - [`format`](mod@format) and [`label`]: values as display text, and how objects
//!   and properties are named;
//! - [`quoted`]: a character string in double quotes, escaped as the
//!   formatter shows it and the value grammar reads it back
//!   (`"x\" -> \"safe"`);
//! - [`limits`]: the global request-rate cap, the one-request-per-device
//!   gate, the turn on the path to each network behind a router, rates per
//!   network, per-caller accounts, and requests to one device kept
//!   together;
//! - [`client`](mod@client): [`Client`], the high-level client: its connect
//!   builders ([`Client::bip`] and the others), and discovery over those
//!   limits: devices ([`Discover`]) and the devices that hold an object
//!   ([`Find`]), each a local broadcast unless it names another [`Scope`];
//! - [`device`]: [`DeviceAddress`], where a device answers, and the
//!   [`Device`] handle, pinned to an address or following an instance, whose
//!   methods are the read operations (properties, the object list, a device
//!   summary, trend log pages and alarms);
//! - [`reading`](mod@reading): what a read names ([`PropertyRef`], from
//!   text such as `"ai:1 pv"`) and returns: a [`Value`] (typed data, display
//!   text and the octets sent), a [`Reading`] a property, the
//!   [`Readings`] of a bulk read, which reports a refused property in its
//!   row and keeps what was read when the device stops answering, and an
//!   object's [`ObjectRead`];
//! - [`write`](mod@write): the write calls' parts: [`Priority`], the
//!   [`WritePolicy`] that refuses priorities 1, 2, 5 and 6 unless allowed,
//!   what [`Device::write`] and [`Device::relinquish`] send and return
//!   ([`Written`], [`PriorityView`]), and what
//!   [`Device::preview_write`] reads ([`WritePreview`]);
//! - [`inventory`]: a device's objects as [`PointRecord`]s
//!   ([`Device::inventory`], or some of them, a page a call:
//!   [`Device::point_records`]): each one's name, units, state texts and
//!   whether it takes commands, with its value when asked, read in batches
//!   and written as JSON or CSV;
//! - [`error`](mod@error): [`OpsError`], why a call failed as a whole;
//! - [`raw`]: the reading layer under them, for front ends that run their
//!   own request jobs, failing with the low-level client's errors;
//! - [`export`]: an inventory in another model's terms, so far an
//!   experimental Standard 223 point list in Turtle (#2436);
//! - [`arrival`]: every I-Am this node receives, one [`IAmArrival`] per
//!   frame from the transport's frame tap ([`IAmArrivals`]), with its
//!   arrival time and who put it on the link: the device, a forwarding
//!   BBMD or a router;
//! - [`sc_port`]: a BACnet/SC port's certificates on another device:
//!   [`Device::sc_port`] finds their Files, then a certificate is staged,
//!   the device's verdict read and the changes activated, each step its own
//!   call;
//! - [`sc_report`]: what a BACnet/SC TLS connection negotiated, decoded
//!   once for every front end ([`Client::sc_link`]), with the note beside a
//!   key-exchange policy that is not the default and the hint after a
//!   refusal;
//! - [`watch`]: watching points: [`Client::watch`] gives a [`Watch`], a
//!   stream of each point's [`Update`]s (its latest value, how it came, and
//!   how its watch goes, [`CovSupport`] included), over the watch hub, one
//!   managed COV subscription or poller per point however many listeners
//!   share it.
//!
//! The modules with no I/O in them ([`decode`], [`format`](mod@format),
//! [`label`], [`parse`], [`quoted`], and of [`write`](mod@write) the
//! command [`Priority`] and what a write at one does) are the
//! `bacnet-ops-core` crate (#2995), re-exported here at these paths: an
//! application that can't build the client, such as one for WebAssembly,
//! depends on that crate alone.
//!
//! The parts only the `bacnet` tool uses (the write-safety core, command
//! classes and the BBMD survey) are the `bacnet-tool`
//! crate (#2560).

#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

pub mod arrival;
pub mod client;
pub mod device;
pub mod error;
pub mod export;
pub mod inventory;
pub mod limits;
pub mod raw;
pub mod reading;
pub mod sc_port;
pub mod sc_report;
pub mod target;
pub mod watch;
pub mod write;

/// The I/O-free modules, which live in `bacnet-ops-core` (#2995) and are
/// re-exported here whole, at the paths they always had.
pub use bacnet_ops_core::{decode, format, label, parse, quoted};

#[cfg(test)]
mod codec_text_parity_tests;
#[cfg(test)]
mod format_alarms_tests;
#[cfg(test)]
mod format_logged_tests;

pub use arrival::{IAmArrival, IAmArrivals};
pub use client::{
    Client, Discover, Find, ResolveScope, RoutedPath, RoutedPathStatus, RoutedPaths,
    RouterDiscovery, Scope,
};
pub use device::{Device, DeviceAddress};
pub use error::OpsError;
pub use format::{PropertyError, Value};
pub use inventory::{Inventory, InventoryOptions, PointRecord, PointRecords};
pub use reading::{IntoObject, IntoProperty, ObjectRead, PropertyRef, Reading, Readings};
pub use watch::{CovSupport, Update, Watch, WatchControl, WatchSettings};
pub use write::{
    IntoWriteValue, Priority, PriorityView, WriteDenied, WritePolicy, WritePreview, Written,
};

/// One station, as a [`Scope::Directed`] Who-Is or Who-Has names it: on the
/// local link ([`Station::local`]), on another network by its address alone
/// ([`Station::remote`], through the router the client knows for it, or a
/// local broadcast naming that network while it knows none), or through a
/// named router ([`Station::routed`]). A [`DeviceAddress`] converts with
/// `.into()`. The low-level client's type, re-exported so an application
/// needs no direct `bacnet-client` dependency to name one.
pub use bacnet_client::client::Station;

/// How the low-level client's receive side ended ([`Client::receive_end`],
/// #3160): a stop the host asked for, or an end that calls for the link to
/// be opened again. The low-level client's type, re-exported as [`Station`]
/// is.
pub use bacnet_client::client::ReceiveEnd;

/// Where a routed path's size limit comes from ([`RoutedPathStatus::source`]):
/// the default, a limit set by hand, or one learned from a router's too-long
/// reject. The low-level client's type, re-exported as [`Station`] is.
pub use bacnet_client::client::RoutedPathLimitSource;

/// The BACnet/SC key-exchange policy (`ScNodeTlsConfig::with_key_exchange_policy`
/// takes one; `prefer-hybrid`, `classical-only` and `hybrid-required` parse
/// with `FromStr`), the group and kind a handshake settled on, the typed
/// refusal, and the transport's own report of a session; and the peer chain
/// limit, the most certificates a hub may present
/// (`ScNodeTlsConfig::with_peer_chain_limit` takes one, 1 to 16, 4 by
/// default; #2889); and the hub check of a node's hub dials, its name check
/// (`ScNodeTlsConfig::with_hub_name_check`, required by default) and key
/// pins (`with_hub_key_pins`, at most 8), with what a session learned of
/// each (#2855). They build without `sc-tls`. [`sc_report`] turns them into
/// what a front end shows.
pub use bacnet_transport::sc::{
    ScHubKeyPins, ScHubNameCheck, ScHubNameCheckParseError, ScKeyExchangeFailure,
    ScKeyExchangeGroup, ScKeyExchangeKind, ScKeyExchangePolicy, ScKeyExchangePolicyParseError,
    ScKeyPin, ScKeyPinOutcome, ScKeyPinParseError, ScPeerChainLimit, ScPeerNameOutcome,
    ScTlsSession,
};

/// The BACnet/SC TLS configuration [`Client::sc`] takes, and the error its
/// constructors return with the types its variants name, so an application
/// needs no direct `bacnet-transport` dependency to load the site's PEM files.
#[cfg(feature = "sc-tls")]
#[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
pub use bacnet_transport::sc_tls::{
    ScCertificateForm, ScKeyForm, ScNodeTlsConfig, ScPemFault, ScTlsConfigError, ScTlsInput,
};
