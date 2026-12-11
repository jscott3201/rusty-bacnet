//! The echo filter, [`EchoFilter`].

use core::fmt;

use bacnet_mstp_codec::MAX_STANDARD_FRAME_LENGTH;

use crate::{Duration, Instant};

/// What to do after one octet read, from [`EchoFilter::push`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[must_use = "held octets the adapter doesn't pass on are lost"]
pub struct EchoPushed {
    /// Held octets dropped as a stale fragment of the echo, before this
    /// octet was looked at.
    pub stale: usize,
    /// How many of the oldest held octets to pass on, in order
    /// ([`EchoFilter::held`]).
    pub release: usize,
    /// Whether the octet itself passes on, after them.
    pub pass: bool,
    /// The octet completed the echo, which is dropped.
    pub echo: bool,
    /// The first octets of this hunt to pass on while the echo was expected
    /// (not in probe mode): the echo differed from what was sent, or other
    /// octets came with it.
    pub first_mismatch: bool,
}

impl EchoPushed {
    /// Nothing passes on, and nothing is dropped or counted.
    pub(crate) const NOTHING: Self = Self {
        stale: 0,
        release: 0,
        pass: false,
        echo: false,
        first_mismatch: false,
    };

    /// Whether anything passes on to the core.
    #[must_use]
    pub const fn passes(&self) -> bool {
        self.release > 0 || self.pass
    }
}

/// What a timer or a new start does to the hunt, from
/// [`EchoFilter::timer`] and [`EchoFilter::before_start`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[must_use = "held octets the adapter doesn't pass on are lost"]
pub struct EchoEnded {
    /// Held octets dropped as stale.
    pub stale: usize,
    /// Held octets to pass on ([`EchoFilter::held`]).
    pub release: usize,
    /// The grace ended with none of the echo held: count it missing.
    pub missing: bool,
}

impl EchoEnded {
    /// Nothing passes on, and nothing is dropped or counted.
    pub(crate) const NOTHING: Self = Self {
        stale: 0,
        release: 0,
        missing: false,
    };
}

/// [`EchoFilter::start`] refused a frame longer than the filter holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct EchoFrameTooLong {
    /// The frame's length.
    pub length: usize,
    /// The longest frame the filter holds, its `FRAME`.
    pub capacity: usize,
}

impl fmt::Display for EchoFrameTooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a frame of {} octets is longer than the echo filter's {}",
            self.length, self.capacity
        )
    }
}

impl core::error::Error for EchoFrameTooLong {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Off,
    /// Within the grace, which ends at the instant held.
    Grace(Instant),
    /// After the grace, part of the echo held.
    Residual,
    /// After a grace with none of the echo held, until the instant held.
    Probe(Instant),
}

/// The echo filter for the frame this station sent last: it recognizes the
/// station's own echo among the octets read, for an adapter whose receiver
/// hears every octet its driver sends (see the [crate docs](crate#echo)).
///
/// After each frame the filter hunts for the frame's octets in what is read.
/// Octets that could begin the echo are held back; once the whole frame has
/// been matched they are dropped, as the echo. An octet that does not fit
/// makes the filter pass on its oldest held octets, as few as it can, until
/// what it still holds plus the new octet could again begin the echo; when
/// nothing does, the new octet passes on too. So a stray octet before the
/// echo (a peer's trailing pad octet, say) passes on and the echo behind it
/// is still dropped, while a peer's frame that only starts the way the echo
/// does (every frame starts with the same preamble) passes on whole. An
/// octet is dropped only as part of a complete copy of the frame just sent.
///
/// An adapter feeds the core what passes on, stamped with the time of the
/// read that released it, which keeps stamps monotonic even when a deadline
/// ran in between, and is late only in the safe direction.
///
/// The hunt runs in phases:
///
/// - **Grace.** From the frame's end until the grace runs out. The adapter
///   reports the frame complete at the first octet that passes on, or at the
///   end of the grace, and the hunt goes on.
/// - **Residual.** After a grace that ended with part of the echo held: the
///   rest of the echo is still hunted for and dropped as it arrives.
/// - **Probe.** After a grace with nothing held: one more grace in which a
///   late echo is still dropped; at its end what is held passes on.
///
/// Silence ends the residual hunt: more than T_frame_abort since the last
/// octet read (the probe has its own deadline instead). Held octets that
/// have waited longer than T_frame_abort for the octet that would release
/// them are dropped, as a stale fragment of the echo: a receiver would have
/// abandoned that fragment anyway, and having matched the frame, it cannot
/// be a whole frame of a peer's. Before this station tries to start a
/// frame, octets held in probe mode pass on (they may be a peer's); a
/// confirmed start then ends the hunt, dropping what the grace or residual
/// phases still hold as the echo's continuation.
///
/// The filter keeps its own copy of the frame, in an array of `FRAME`
/// octets, so the core's frame buffer is free again once the frame has
/// started. Size it as the core's frame buffer is: a core with extended
/// frames needs
/// [`MAX_EXTENDED_FRAME_LENGTH`](crate::codec::MAX_EXTENDED_FRAME_LENGTH).
/// `FRAME` defaults to a standard frame's [`MAX_STANDARD_FRAME_LENGTH`],
/// but a default only applies where the type is written, so name the type
/// (or give `FRAME`) wherever [`EchoFilter::new`] can't infer it. `new` is
/// a `const fn` whose array is all zeros, so on firmware the filter can live
/// in a static in `.bss`, beside the core's [`Storage`](crate::Storage).
///
/// ```
/// use bacnet_mstp_core::codec::MAX_EXTENDED_FRAME_LENGTH;
/// use bacnet_mstp_core::{Duration, EchoFilter, Instant, MAX_FRAME_ABORT};
///
/// // A standard frame's filter, the type named for the default `FRAME`,
/// // and one for a core with extended frames.
/// let mut filter: EchoFilter = EchoFilter::new(MAX_FRAME_ABORT);
/// let _extended = EchoFilter::<MAX_EXTENDED_FRAME_LENGTH>::new(MAX_FRAME_ABORT);
///
/// // The frame just sent ended 10 ms in; its echo comes back whole.
/// let frame = [0x55, 0xFF, 0x00, 0x04, 0x03, 0x00, 0x00, 0x8F];
/// let ended = Instant::from_millis(10);
/// filter.start(&frame, ended, Duration::from_millis(40)).unwrap();
/// let read = ended + Duration::from_millis(2);
/// let mut echo = false;
/// for octet in frame {
///     let pushed = filter.push(octet, read);
///     assert!(!pushed.passes(), "no octet of the echo reaches the core");
///     echo |= pushed.echo;
/// }
/// assert!(echo);
/// // The hunt is over: what comes next passes on.
/// assert!(filter.push(0x55, read).pass);
/// ```
pub struct EchoFilter<const FRAME: usize = MAX_STANDARD_FRAME_LENGTH> {
    /// The frame's octets, the first `length` of the array.
    expected: [u8; FRAME],
    length: usize,
    /// The held octets are the first `matched` of the frame.
    matched: usize,
    phase: Phase,
    grace: Duration,
    frame_abort: Duration,
    /// When the last octet was read, or the hunt began. While octets are
    /// held, the newest of them was read then.
    last_read: Instant,
    /// Octets passed on in this hunt while the echo was expected.
    mismatched: bool,
}

impl<const FRAME: usize> EchoFilter<FRAME> {
    /// A filter with no hunt under way, which drops held octets as a stale
    /// fragment of the echo once they have waited longer than
    /// `frame_abort` (an adapter that reads in chunks takes a longer
    /// T_frame_abort than the line's, as the Tokio transport does).
    #[must_use]
    pub const fn new(frame_abort: Duration) -> Self {
        Self {
            expected: [0; FRAME],
            length: 0,
            matched: 0,
            phase: Phase::Off,
            grace: Duration::ZERO,
            frame_abort,
            last_read: Instant::ZERO,
            mismatched: false,
        }
    }

    /// Start hunting for the echo of `frame`, which ended at `ended`, with
    /// a grace of `grace` from there. Call it once the frame has been sent,
    /// after [`confirmed_start`](Self::confirmed_start) ended the last
    /// hunt.
    ///
    /// # Errors
    ///
    /// [`EchoFrameTooLong`] when `frame` is longer than `FRAME` octets. No
    /// hunt is under way then, so every octet passes on.
    pub fn start(
        &mut self,
        frame: &[u8],
        ended: Instant,
        grace: Duration,
    ) -> Result<(), EchoFrameTooLong> {
        self.matched = 0;
        let Some(copy) = self.expected.get_mut(..frame.len()) else {
            self.length = 0;
            self.phase = Phase::Off;
            return Err(EchoFrameTooLong {
                length: frame.len(),
                capacity: FRAME,
            });
        };
        copy.copy_from_slice(frame);
        self.length = frame.len();
        self.phase = Phase::Grace(ended + grace);
        self.grace = grace;
        self.last_read = ended;
        self.mismatched = false;
        Ok(())
    }

    /// The first `count` held octets, oldest first: the octets a `release`
    /// the filter just returned passes on.
    ///
    /// # Panics
    ///
    /// If `count` is more than the frame's length, which no `release` is.
    #[must_use]
    pub fn held(&self, count: usize) -> &[u8] {
        &self.frame()[..count]
    }

    /// When the hunt next needs attention without an octet: the end of the
    /// grace or of the probe. Call [`timer`](Self::timer) then.
    #[must_use]
    pub const fn deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Grace(end) | Phase::Probe(end) => Some(end),
            Phase::Off | Phase::Residual => None,
        }
    }

    /// Filter one octet read at `now`.
    pub fn push(&mut self, octet: u8, now: Instant) -> EchoPushed {
        let mut pushed = EchoPushed::NOTHING;
        if self.phase == Phase::Off {
            pushed.pass = true;
            return pushed;
        }
        let silent = now.saturating_duration_since(self.last_read) > self.frame_abort;
        if self.matched > 0 && silent {
            pushed.stale = core::mem::take(&mut self.matched);
        }
        self.last_read = now;
        // The probe has its own deadline; only the residual hunt ends with
        // silence.
        if silent && self.phase == Phase::Residual {
            self.phase = Phase::Off;
            self.matched = 0;
            pushed.pass = true;
            return pushed;
        }
        if self.frame().get(self.matched) == Some(&octet) {
            self.matched += 1;
            if self.matched == self.length {
                self.phase = Phase::Off;
                self.matched = 0;
                pushed.echo = true;
            }
            return pushed;
        }
        let shift = self.shift(octet);
        if shift <= self.matched {
            pushed.release = shift;
            self.matched = self.matched + 1 - shift;
        } else {
            pushed.release = self.matched;
            pushed.pass = true;
            self.matched = 0;
        }
        if !matches!(self.phase, Phase::Probe(_)) && !self.mismatched {
            self.mismatched = true;
            pushed.first_mismatch = true;
        }
        pushed
    }

    /// The fewest held octets to pass on so that the rest, then `octet`,
    /// could begin the echo again; one more than are held means none can,
    /// and `octet` passes on too.
    fn shift(&self, octet: u8) -> usize {
        let frame = self.frame();
        let held = self.matched;
        (1..=held)
            .find(|&shift| {
                let rest = held - shift;
                frame[shift..held] == frame[..rest] && frame.get(rest) == Some(&octet)
            })
            .unwrap_or(held + 1)
    }

    /// The grace or the probe ran out at `now`.
    pub fn timer(&mut self, now: Instant) -> EchoEnded {
        let mut ended = EchoEnded::NOTHING;
        match self.phase {
            Phase::Grace(end) if now >= end => {
                if self.matched == 0 {
                    // Missing only if nothing at all came where the echo
                    // should have: octets passed on are a mismatch instead.
                    ended.missing = !self.mismatched;
                    self.phase = Phase::Probe(end + self.grace);
                } else {
                    self.phase = Phase::Residual;
                }
            }
            Phase::Probe(end) if now >= end => ended = self.end_probe(now),
            _ => {}
        }
        ended
    }

    /// Before this station tries to start a frame: octets held in probe
    /// mode may be a peer's, so they pass on now, as line activity. The
    /// other phases are left alone until a start is confirmed: a start can
    /// still be refused, and what they hold may yet prove to be a peer's.
    pub fn before_start(&mut self, now: Instant) -> EchoEnded {
        match self.phase {
            Phase::Probe(_) => self.end_probe(now),
            Phase::Off | Phase::Grace(_) | Phase::Residual => EchoEnded::NOTHING,
        }
    }

    /// This station's start was confirmed: octets still held in the grace or
    /// residual phases were the last echo's continuation. End the hunt and
    /// return how many octets were dropped.
    #[must_use = "the octets dropped are a fragment of the echo, which an adapter counts"]
    pub fn confirmed_start(&mut self) -> usize {
        self.phase = Phase::Off;
        core::mem::take(&mut self.matched)
    }

    /// End the probe: release what it holds, or drop it if it has waited
    /// longer than T_frame_abort.
    fn end_probe(&mut self, now: Instant) -> EchoEnded {
        let mut ended = EchoEnded::NOTHING;
        let held = core::mem::take(&mut self.matched);
        if held > 0 {
            if now.saturating_duration_since(self.last_read) > self.frame_abort {
                ended.stale = held;
            } else {
                ended.release = held;
            }
        }
        self.phase = Phase::Off;
        ended
    }

    /// The frame being hunted for.
    fn frame(&self) -> &[u8] {
        &self.expected[..self.length]
    }
}

/// The frame and the hunt's state, not the unused part of the array.
impl<const FRAME: usize> fmt::Debug for EchoFilter<FRAME> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EchoFilter")
            .field("expected", &self.frame())
            .field("matched", &self.matched)
            .field("phase", &self.phase)
            .field("grace", &self.grace)
            .field("frame_abort", &self.frame_abort)
            .field("last_read", &self.last_read)
            .field("mismatched", &self.mismatched)
            .finish()
    }
}

#[cfg(test)]
mod tests;
