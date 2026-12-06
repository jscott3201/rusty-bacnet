//! The octet layout of a `router_engine` input: a [`Config`], then
//! [`Timed`] steps until the input ends. Every octet string reads as some
//! script (a short tail reads as zeros), and [`Config::encode`] and
//! [`Timed::encode`] write the layout the readers take, for the seeds.
//!
//! ```text
//! config  ports-1, then per port: network (2), MAC length-1, MAC,
//!         unicast limit (2), broadcast limit (2), flags (bit 0 isolated);
//!         options, route cap, host refusals
//! step    op, time step, refusals, why, then the op's fields
//! ```

/// The most ports a script configures.
pub const MAX_PORTS: usize = 4;
/// The least and greatest NPDU limit a port gets.
pub const LIMITS: (u16, u16) = (64, 1497);
/// A time step of this value goes back two seconds instead.
pub const STEP_BACK: u8 = 0xFF;

/// Reads a script's octets, zeros past the end.
#[derive(Debug)]
pub struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    /// A reader of `input`.
    pub fn new(input: &'a [u8]) -> Self {
        Self { rest: input }
    }

    /// Whether every octet has been read.
    pub fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    /// The next octet, or 0.
    pub fn u8(&mut self) -> u8 {
        match self.rest.split_first() {
            Some((&octet, rest)) => {
                self.rest = rest;
                octet
            }
            None => 0,
        }
    }

    /// The next two octets, high first.
    pub fn u16(&mut self) -> u16 {
        u16::from_be_bytes([self.u8(), self.u8()])
    }

    /// The next `length` octets, or as many as are left.
    pub fn take(&mut self, length: usize) -> &'a [u8] {
        let (taken, rest) = self.rest.split_at(length.min(self.rest.len()));
        self.rest = rest;
        taken
    }
}

/// One port of the router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortSpec {
    /// Its network number, before the reader makes it valid and unique.
    pub network: u16,
    /// The router's MAC there, 1 to 6 octets.
    pub mac: Vec<u8>,
    /// The NPDU limit to one node, before clamping to [`LIMITS`].
    pub unicast: u16,
    /// The NPDU limit for a broadcast, likewise.
    pub broadcast: u16,
    /// Whether the port is isolated.
    pub isolated: bool,
}

/// The router a script runs: its ports, options and host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// One to [`MAX_PORTS`] ports.
    pub ports: Vec<PortSpec>,
    /// Bit 0 hardened convergence, 1 a route cap, 2 next-hop rejects, 3
    /// duplicate suppression, 4 remote table updates, 5 congestion.
    pub options: u8,
    /// The route cap, modulo the table's size plus one, when bit 1 is set.
    pub cap: u8,
    /// The protected classes the host refuses, one bit each in
    /// `ControlClass` order.
    pub refusals: u8,
}

/// An NPDU limit from any value, within [`LIMITS`].
pub fn clamp_limit(value: u16) -> u16 {
    LIMITS.0 + value % (LIMITS.1 - LIMITS.0 + 1)
}

impl Config {
    /// Read a configuration.
    pub fn read(reader: &mut Reader<'_>) -> Self {
        let count = 1 + usize::from(reader.u8()) % MAX_PORTS;
        let ports = (0..count)
            .map(|_| {
                let network = reader.u16();
                let mac_len = 1 + usize::from(reader.u8()) % 6;
                // Zeros past the end, as the reader's other reads give, so
                // a port's MAC holds 1 to 6 octets even from a cut input.
                let mut mac = reader.take(mac_len).to_vec();
                mac.resize(mac_len, 0);
                PortSpec {
                    network,
                    mac,
                    unicast: reader.u16(),
                    broadcast: reader.u16(),
                    isolated: reader.u8() & 1 != 0,
                }
            })
            .collect();
        Self {
            ports,
            options: reader.u8(),
            cap: reader.u8(),
            refusals: reader.u8(),
        }
    }

    /// Write the configuration as [`read`](Self::read) takes it.
    pub fn encode(&self, out: &mut Vec<u8>) {
        assert!((1..=MAX_PORTS).contains(&self.ports.len()));
        out.push(u8::try_from(self.ports.len() - 1).unwrap());
        for port in &self.ports {
            assert!((1..=6).contains(&port.mac.len()));
            out.extend_from_slice(&port.network.to_be_bytes());
            out.push(u8::try_from(port.mac.len() - 1).unwrap());
            out.extend_from_slice(&port.mac);
            out.extend_from_slice(&port.unicast.to_be_bytes());
            out.extend_from_slice(&port.broadcast.to_be_bytes());
            out.push(u8::from(port.isolated));
        }
        out.extend_from_slice(&[self.options, self.cap, self.refusals]);
    }
}

/// What one step asks of the router.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step<'a> {
    /// A frame arrives: on `port` (one past the last is a port the router
    /// doesn't have), from `source` (0 to 23 octets), as a link broadcast
    /// or not.
    Receive {
        /// The arrival port's index.
        port: u8,
        /// The link source.
        source: &'a [u8],
        /// Whether it came as a link broadcast.
        link_group: bool,
        /// The NPDU.
        npdu: &'a [u8],
    },
    /// The sweep's deadline.
    Deadline,
    /// A port's egress backlog.
    Backlog {
        /// The port's index.
        port: u8,
        /// Sends waiting.
        queued: u8,
        /// The queue's size.
        capacity: u8,
    },
    /// New NPDU limits for a port, as given (the router may refuse them).
    Limits {
        /// The port's index.
        port: u8,
        /// To one node.
        unicast: u16,
        /// For a broadcast.
        broadcast: u16,
    },
    /// A request from the router's own application.
    Originate {
        /// DNET.
        dnet: u16,
        /// DADR, 0 to 20 octets: up to two past the longest MAC, which the
        /// router must refuse.
        dadr: &'a [u8],
        /// The APDU.
        apdu: &'a [u8],
        /// Bit 0 expecting a reply, bits 1-2 the priority, bit 3 from a
        /// port's address (bits 4-5 the port) rather than the egress port's.
        flags: u8,
    },
    /// The startup announcements.
    Start,
    /// The last send polled is refused later.
    RefusedLater,
}

/// A step with the time it comes at and how its sends fare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timed<'a> {
    /// Tenths of a second after the step before; [`STEP_BACK`] goes back
    /// two seconds instead, which the router must take as no time passing.
    pub time: u8,
    /// Bit `n` refuses the step's `n`th send.
    pub refusals: u8,
    /// Why a send is refused: `SendRefusal` by its order.
    pub why: u8,
    /// The step.
    pub step: Step<'a>,
}

/// Op codes, as [`Timed::read`] maps them: four of ten receive.
const RECEIVE: u8 = 0;
const DEADLINE: u8 = 4;
const BACKLOG: u8 = 5;
const LIMITS_OP: u8 = 6;
const ORIGINATE: u8 = 7;
const START: u8 = 8;
const REFUSED_LATER: u8 = 9;

/// The longest DADR an originate step carries: two octets past
/// [`MAX_MAC_LEN`](bacnet_router_core::npdu::MAX_MAC_LEN).
const MAX_DADR: usize = 20;

impl<'a> Timed<'a> {
    /// Read a step.
    pub fn read(reader: &mut Reader<'a>) -> Self {
        let op = reader.u8() % 10;
        let (time, refusals, why) = (reader.u8(), reader.u8(), reader.u8());
        let step = match op {
            DEADLINE => Step::Deadline,
            BACKLOG => Step::Backlog {
                port: reader.u8(),
                queued: reader.u8(),
                capacity: reader.u8(),
            },
            LIMITS_OP => Step::Limits {
                port: reader.u8(),
                unicast: reader.u16(),
                broadcast: reader.u16(),
            },
            ORIGINATE => {
                let dnet = reader.u16();
                let dadr_len = usize::from(reader.u8()) % (MAX_DADR + 1);
                let dadr = reader.take(dadr_len);
                let apdu_len = usize::from(reader.u8());
                let apdu = reader.take(apdu_len);
                Step::Originate {
                    dnet,
                    dadr,
                    apdu,
                    flags: reader.u8(),
                }
            }
            START => Step::Start,
            REFUSED_LATER => Step::RefusedLater,
            _ => {
                let port = reader.u8();
                let source_len = usize::from(reader.u8()) % 24;
                let source = reader.take(source_len);
                let link_group = reader.u8() & 1 != 0;
                let npdu_len = usize::from(reader.u16());
                Step::Receive {
                    port,
                    source,
                    link_group,
                    npdu: reader.take(npdu_len),
                }
            }
        };
        Self {
            time,
            refusals,
            why,
            step,
        }
    }

    /// Write the step as [`read`](Self::read) takes it.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let op = match self.step {
            Step::Receive { .. } => RECEIVE,
            Step::Deadline => DEADLINE,
            Step::Backlog { .. } => BACKLOG,
            Step::Limits { .. } => LIMITS_OP,
            Step::Originate { .. } => ORIGINATE,
            Step::Start => START,
            Step::RefusedLater => REFUSED_LATER,
        };
        out.extend_from_slice(&[op, self.time, self.refusals, self.why]);
        match self.step {
            Step::Receive {
                port,
                source,
                link_group,
                npdu,
            } => {
                assert!(source.len() < 24);
                out.extend_from_slice(&[port, u8::try_from(source.len()).unwrap()]);
                out.extend_from_slice(source);
                out.push(u8::from(link_group));
                out.extend_from_slice(&u16::try_from(npdu.len()).unwrap().to_be_bytes());
                out.extend_from_slice(npdu);
            }
            Step::Backlog {
                port,
                queued,
                capacity,
            } => out.extend_from_slice(&[port, queued, capacity]),
            Step::Limits {
                port,
                unicast,
                broadcast,
            } => {
                out.push(port);
                out.extend_from_slice(&unicast.to_be_bytes());
                out.extend_from_slice(&broadcast.to_be_bytes());
            }
            Step::Originate {
                dnet,
                dadr,
                apdu,
                flags,
            } => {
                assert!(dadr.len() <= MAX_DADR);
                out.extend_from_slice(&dnet.to_be_bytes());
                out.push(u8::try_from(dadr.len()).unwrap());
                out.extend_from_slice(dadr);
                out.push(u8::try_from(apdu.len()).unwrap());
                out.extend_from_slice(apdu);
                out.push(flags);
            }
            Step::Deadline | Step::Start | Step::RefusedLater => {}
        }
    }
}
