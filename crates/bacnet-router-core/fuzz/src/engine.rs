//! `router_engine`: one [`Router`] of up to four ports, configured from the
//! input ([`Config`]), then driven by up to [`MAX_STEPS`] steps
//! ([`Timed`]): frames of any octets on any port, from any link source,
//! sweeps, egress backlogs, new port limits, the router's own requests,
//! startup announcements, and sends refused at once or later. The host
//! refuses the protected classes the input names. Time moves forward in
//! tenths of a second, or steps back, which the router must take as no time
//! passing.
//!
//! After each call the actions are polled until `Idle`, and each send is
//! checked against what the crate documents:
//!
//! - it goes to a port the router has, carries an NPDU that decodes, at the
//!   priority it reports, within that port's limit for a unicast or a
//!   broadcast (every send is measured when it is polled), to a MAC of 1 to
//!   18 octets when it is a unicast; a send with a DNET has a hop count left
//!   (one that would reach zero goes no further);
//! - polling ends: no call yields [`MAX_SENDS`] sends or more;
//! - the router's own request to a DADR longer than 18 octets is refused.
//!
//! Then the state:
//!
//! - the table holds at most `R` routes, ascending by network, none of them
//!   0 or 0xFFFF, each through a port the router has; every port keeps its
//!   own network as a direct route through itself (no learning, reject or
//!   management write changes a direct route); learning and management
//!   never fill it past the route cap, or past the ports' own routes when
//!   the cap is lower; the searches stay within `D`;
//! - nothing is ever dropped undrained, as every call is polled dry;
//! - only a sweep moves the next deadline, and after one the deadline lies
//!   after the latest time the router has seen.
//!
//! libFuzzer stands in for the rest: no panic or overflow (the target builds
//! with debug assertions), and no hang.

use bacnet_router_core::npdu::{
    Address, MAX_MAC_LEN, MAX_NPDU, Mac, NetworkPriority, Npdu, NpduLimits,
};
use bacnet_router_core::router::{
    Action, Backlog, Claim, Congestion, ControlClass, Dest, Duplicates, Frame, Groups, Host,
    Options, PortConfig, RejectOrigin, Request, SendRefusal, SourceSelection,
};
use bacnet_router_core::table::Convergence;
use bacnet_router_core::{Duration, Instant, PortId, RouterIn, Storage};

use crate::script::{Config, Reader, STEP_BACK, Step, Timed, clamp_limit};

/// Ports, routes, hold-down records, searches and remembered broadcasts.
const P: usize = 4;
const R: usize = 8;
const H: usize = 4;
const D: usize = 4;
const B: usize = 4;

/// The router a script drives.
type Engine<'s> = RouterIn<'s, P, R, H, D, MAX_NPDU, B>;

/// The most steps one input runs.
pub const MAX_STEPS: usize = 512;
/// A call that yields this many sends is taken to never stop.
pub const MAX_SENDS: usize = 4096;

/// Runs a script.
pub fn check(input: &[u8]) {
    let mut reader = Reader::new(input);
    let config = Config::read(&mut reader);
    let ports = port_configs(&config);
    let options = options(&config);
    let mut storage = Box::new(Storage::<P, R, H, D, MAX_NPDU, Groups, B>::new());
    let start = Instant::from_secs(10);
    let mut router = Engine::new(&mut storage, &ports, options, start)
        .expect("a configuration the router takes");
    let mut host = Refusals(config.refusals);
    let mut run = Run {
        now: start,
        latest: start,
        last_origin: None,
        cap: options.route_cap.map_or(R, usize::from).max(ports.len()),
    };
    run.state(&router, true);
    for _ in 0..MAX_STEPS {
        if reader.is_empty() {
            break;
        }
        let timed = Timed::read(&mut reader);
        run.step(&mut router, &mut host, timed);
    }
}

/// The ports, made valid: a reserved or repeated network number becomes
/// 1000 plus the port's index, or the next free one.
fn port_configs(config: &Config) -> Vec<PortConfig> {
    let mut networks: Vec<u16> = Vec::new();
    config
        .ports
        .iter()
        .enumerate()
        .map(|(index, spec)| {
            let mut network = spec.network;
            if network == 0 || network == 0xFFFF || networks.contains(&network) {
                network = 1000 + index as u16;
                while networks.contains(&network) {
                    network += 1;
                }
            }
            networks.push(network);
            let limits = NpduLimits {
                unicast: clamp_limit(spec.unicast),
                broadcast: clamp_limit(spec.broadcast),
            };
            let mac = Mac::from_slice(&spec.mac).expect("at most six octets");
            let mut port = PortConfig::new(network, mac, limits, Groups::None);
            port.isolated = spec.isolated;
            port
        })
        .collect()
}

/// The options the configuration's bits pick.
fn options(config: &Config) -> Options {
    let bits = config.options;
    let mut options = Options::STANDARD;
    if bits & 0x01 != 0 {
        options.convergence = Convergence::Hardened;
    }
    if bits & 0x02 != 0 {
        options.route_cap = Some(u16::from(config.cap) % (R as u16 + 1));
    }
    options.next_hop_rejects = bits & 0x04 != 0;
    if bits & 0x08 != 0 {
        options.duplicates = Some(Duplicates::DEFAULT);
    }
    options.remote_table_updates = bits & 0x10 != 0;
    if bits & 0x20 != 0 {
        options.congestion = Some(Congestion::DEFAULT);
    }
    options
}

/// A host that refuses the protected classes its bits name.
struct Refusals(u8);

impl Host for Refusals {
    fn authorize(&mut self, claim: &Claim<'_>) -> bool {
        let bit = match claim.class {
            ControlClass::IAm => 0,
            ControlClass::InitAck => 1,
            ControlClass::InitMgmt => 2,
            ControlClass::Busy => 3,
            ControlClass::Available => 4,
            ControlClass::Reject => 5,
            ControlClass::ICouldBe => 6,
            _ => 7,
        };
        self.0 & (1 << bit) == 0
    }
}

/// What the driver keeps between steps.
struct Run {
    /// The time of the step.
    now: Instant,
    /// The latest time passed to the router, which it keeps as its clock.
    latest: Instant,
    /// The reject origin of the last send polled.
    last_origin: Option<RejectOrigin>,
    /// The most routes the table may hold: the route cap, or the ports'
    /// own routes when there are more of them.
    cap: usize,
}

impl Run {
    fn step(&mut self, router: &mut Engine<'_>, host: &mut Refusals, timed: Timed<'_>) {
        self.now = if timed.time == STEP_BACK {
            self.now.saturating_sub(Duration::from_secs(2))
        } else {
            self.now
                .saturating_add(Duration::from_millis(100 * u64::from(timed.time)))
        };
        let now = self.now;
        let deadline = router.next_deadline();
        let port_count = router.ports().len();
        let mut swept = false;
        match timed.step {
            Step::Receive {
                port,
                source,
                link_group,
                npdu,
            } => {
                self.latest = self.latest.max(now);
                let frame = Frame {
                    port: PortId(port % (port_count as u8 + 1)),
                    source,
                    link_group,
                    npdu,
                };
                let _ = router.receive(frame, now, host);
            }
            Step::Deadline => {
                self.latest = self.latest.max(now);
                router.on_deadline(now, host);
                swept = true;
            }
            Step::Backlog {
                port,
                queued,
                capacity,
            } => {
                self.latest = self.latest.max(now);
                let backlog = Backlog::new(u32::from(queued), u32::from(capacity));
                router.egress_backlog(PortId(port % (port_count as u8 + 1)), backlog, now);
            }
            Step::Limits {
                port,
                unicast,
                broadcast,
            } => {
                let _ = router.set_port_max_npdu(PortId(port), NpduLimits { unicast, broadcast });
            }
            Step::Originate {
                dnet,
                dadr,
                apdu,
                flags,
            } => {
                self.latest = self.latest.max(now);
                let mut request = Request::new(
                    Address {
                        network: dnet,
                        mac: dadr,
                    },
                    apdu,
                );
                request.expecting_reply = flags & 0x01 != 0;
                request.priority = NetworkPriority::from_control(flags >> 1);
                if flags & 0x08 != 0 {
                    request.source = SourceSelection::Port(PortId((flags >> 4) & 0x03));
                }
                let result = router.originate(&request, now);
                assert!(
                    dadr.len() <= MAX_MAC_LEN || result.is_err(),
                    "an originate to a {}-octet DADR: {result:?}",
                    dadr.len()
                );
            }
            Step::Start => router.start(),
            Step::RefusedLater => router.refused_later(why(timed.why), self.last_origin),
        }
        self.drain(router, timed.refusals, why(timed.why));
        if !swept {
            assert_eq!(
                router.next_deadline(),
                deadline,
                "only a sweep moves the deadline"
            );
        }
        self.state(router, swept);
    }

    /// Poll until `Idle`, checking each send and refusing those the step's
    /// bits name.
    fn drain(&mut self, router: &mut Engine<'_>, refusals: u8, why: SendRefusal) {
        let limits: Vec<NpduLimits> = router.ports().iter().map(|port| port.max_npdu).collect();
        for index in 0..=MAX_SENDS {
            assert!(index < MAX_SENDS, "polling never reaches Idle");
            let origin = match router.poll_action() {
                Action::Idle => return,
                Action::Send(send) => {
                    let port = usize::from(send.port.0);
                    let limit = limits
                        .get(port)
                        .unwrap_or_else(|| panic!("a send to port {port} of {}", limits.len()));
                    let npdu = Npdu::decode(send.npdu).unwrap_or_else(|error| {
                        panic!("a send that isn't an NPDU ({error}): {send:?}")
                    });
                    assert_eq!(npdu.priority, send.priority, "{send:?}");
                    let broadcast = match send.to {
                        Dest::Broadcast => true,
                        Dest::Unicast(mac) => {
                            assert!(
                                (1..=MAX_MAC_LEN).contains(&mac.len()),
                                "a unicast to {mac:02x?}"
                            );
                            false
                        }
                    };
                    assert!(
                        send.npdu.len() <= limit.get(broadcast),
                        "{} octets over the port's {limit:?}: {send:?}",
                        send.npdu.len()
                    );
                    if npdu.destination.is_some() {
                        assert!(npdu.hop_count > 0, "a spent hop count sent on: {send:?}");
                    }
                    send.reject_origin
                }
            };
            self.last_origin = origin;
            if index < 8 && refusals & (1 << index) != 0 {
                router.refused(why);
            }
        }
    }

    /// The table, the searches and the counters, after a step.
    fn state(&self, router: &Engine<'_>, swept: bool) {
        let ports = router.ports();
        let table = router.table();
        assert!(table.len() <= R, "{} routes", table.len());
        assert!(
            table.len() <= self.cap,
            "{} routes past the cap of {}",
            table.len(),
            self.cap
        );
        let networks: Vec<u16> = table.networks().collect();
        assert_eq!(networks.len(), table.len());
        assert!(
            networks.windows(2).all(|pair| pair[0] < pair[1]),
            "networks out of order: {networks:?}"
        );
        for (network, route) in table.routes() {
            assert!(network != 0 && network != 0xFFFF, "a route to {network}");
            assert!(
                usize::from(route.port().0) < ports.len(),
                "network {network} through port {:?}",
                route.port()
            );
        }
        for (index, port) in ports.iter().enumerate() {
            let route = table
                .lookup(port.network)
                .unwrap_or_else(|| panic!("port {index}'s network {} has no route", port.network));
            assert!(
                route.is_direct() && route.port() == PortId(index as u8),
                "port {index}'s network {} moved: {route:?}",
                port.network
            );
        }
        assert!(router.discovery().len() <= D);
        assert_eq!(
            router.counters().undrained,
            0,
            "a call dropped undrained sends"
        );
        if swept {
            let next = router.next_deadline().expect("a sweep is always due");
            assert!(
                next > self.latest,
                "the next sweep, {next:?}, isn't after {:?}",
                self.latest
            );
        }
    }
}

/// The refusal a step's octet names.
fn why(octet: u8) -> SendRefusal {
    match octet % 4 {
        0 => SendRefusal::Full,
        1 => SendRefusal::TooLong,
        2 => SendRefusal::PortDown,
        _ => SendRefusal::Other,
    }
}
