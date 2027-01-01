use bacnet_types::error::{Error, Refusal};

use crate::io_context::context;

const SER_RS485_ENABLED: u32 = 1;
const SER_RS485_RTS_ON_SEND: u32 = 1 << 1;
const SER_RS485_RTS_AFTER_SEND: u32 = 1 << 2;

// The serial_rs485 layout and the ioctl requests live with the ioctl.
pub(super) use crate::sys::serial::{Request, SerialRs485};

/// Turn kernel RS-485 on as asked, through `ioctl`, or leave the port as it
/// was: the settings it has are read first, and any failure after that
/// writes them back.
pub(super) fn configure(
    invert_rts: bool,
    delay_before_send_us: u32,
    delay_after_send_us: u32,
    mut ioctl: impl FnMut(Request, &mut SerialRs485) -> std::io::Result<()>,
) -> Result<(), Error> {
    if !delay_before_send_us.is_multiple_of(1_000) || !delay_after_send_us.is_multiple_of(1_000) {
        // The port keeps the delays: configuration, not a one-call argument.
        return Err(Error::InvalidConfig(
            Refusal::new(
                "Kernel RS-485 delays must be multiples of 1000 microseconds: \
                 delay_before_send_us={}, delay_after_send_us={}",
            )
            .with_values(delay_before_send_us.into(), delay_after_send_us.into()),
        ));
    }

    let requested = SerialRs485 {
        flags: SER_RS485_ENABLED
            | if invert_rts {
                SER_RS485_RTS_AFTER_SEND
            } else {
                SER_RS485_RTS_ON_SEND
            },
        delay_rts_before_send: delay_before_send_us / 1_000,
        delay_rts_after_send: delay_after_send_us / 1_000,
        ..SerialRs485::default()
    };
    // What to put back if the change fails. Nothing has changed yet if
    // this read fails.
    let mut previous = SerialRs485::default();
    ioctl(Request::Get, &mut previous).map_err(|e| {
        let what = "TIOCGRS485 ioctl failed before setting RS-485; nothing was changed";
        Error::Transport(context(e, what))
    })?;
    let failure = match apply(&requested, &mut ioctl) {
        Ok(effective) => {
            tracing::info!(
                flags = effective.flags,
                delay_before_send_ms = effective.delay_rts_before_send,
                delay_after_send_ms = effective.delay_rts_after_send,
                "Kernel RS-485 mode enabled"
            );
            return Ok(());
        }
        Err(failure) => failure,
    };
    // A failed set may still have changed part of the configuration, and a
    // failed or mismatched readback leaves it unknown: write back what the
    // port had, and say whether that worked.
    let mut restore = previous;
    let rollback = match ioctl(Request::Set, &mut restore) {
        Ok(()) => "the earlier RS-485 settings were written back".to_owned(),
        Err(error) => format!(
            "writing the earlier RS-485 settings back failed too ({error}), \
             so the hardware configuration may have changed"
        ),
    };
    Err(match failure {
        Failure::Set(e) => {
            Error::Transport(context(e, format!("TIOCSRS485 ioctl failed; {rollback}")))
        }
        Failure::Readback(e) => Error::Transport(context(
            e,
            format!("TIOCGRS485 ioctl failed after setting RS-485; {rollback}"),
        )),
        Failure::Mismatch(effective) => Error::Unsupported(Refusal::text(format!(
            "RS-485 readback mismatch: effective flags={:#010x}, \
             delay_before_send_ms={}, delay_after_send_ms={}; {rollback}",
            effective.flags, effective.delay_rts_before_send, effective.delay_rts_after_send
        ))),
    })
}

/// How setting the configuration failed.
enum Failure {
    /// `TIOCSRS485` failed.
    Set(std::io::Error),
    /// `TIOCGRS485` failed after the set.
    Readback(std::io::Error),
    /// The readback differs from the request: the settings in effect.
    Mismatch(SerialRs485),
}

/// Set `requested` and read it back: the settings in effect when they match.
fn apply(
    requested: &SerialRs485,
    ioctl: &mut impl FnMut(Request, &mut SerialRs485) -> std::io::Result<()>,
) -> Result<SerialRs485, Failure> {
    // The set ioctl may replace the input with sanitized settings. Keep the
    // original request separately so that sanitization cannot hide a mismatch.
    let mut config = *requested;
    ioctl(Request::Set, &mut config).map_err(Failure::Set)?;
    let mut effective = SerialRs485::default();
    ioctl(Request::Get, &mut effective).map_err(Failure::Readback)?;
    let required_flags = SER_RS485_ENABLED | SER_RS485_RTS_ON_SEND | SER_RS485_RTS_AFTER_SEND;
    if effective.flags & required_flags != requested.flags
        || effective.delay_rts_before_send != requested.delay_rts_before_send
        || effective.delay_rts_after_send != requested.delay_rts_after_send
    {
        return Err(Failure::Mismatch(effective));
    }
    Ok(effective)
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::*;

    /// What the port had before: kernel RS-485 on with inverted RTS, other
    /// delays and a bus-termination flag, so a write-back is told apart.
    const EARLIER: SerialRs485 = SerialRs485 {
        flags: 0b101 | 1 << 5,
        delay_rts_before_send: 7,
        delay_rts_after_send: 9,
        padding: [0; 5],
    };

    /// One port's RS-485 settings behind the two ioctls. A set stores its
    /// input, or `sanitized` for anything but [`EARLIER`] when that is
    /// given, and hands back what it stored in the input, as `TIOCSRS485`
    /// does; a get returns what is stored. The call numbered `failing`
    /// (from zero) fails with its kind instead.
    struct Kernel {
        held: SerialRs485,
        sanitized: Option<SerialRs485>,
        failing: Option<(usize, ErrorKind)>,
        calls: Vec<Request>,
        /// What each set was given.
        sets: Vec<SerialRs485>,
    }

    impl Kernel {
        fn new() -> Self {
            Self {
                held: EARLIER,
                sanitized: None,
                failing: None,
                calls: Vec::new(),
                sets: Vec::new(),
            }
        }

        fn failing(mut self, call: usize, kind: ErrorKind) -> Self {
            self.failing = Some((call, kind));
            self
        }

        fn ioctl(&mut self, request: Request, config: &mut SerialRs485) -> std::io::Result<()> {
            let call = self.calls.len();
            self.calls.push(request);
            if request == Request::Set {
                self.sets.push(*config);
            }
            if let Some((failing, kind)) = self.failing
                && failing == call
            {
                return Err(std::io::Error::new(kind, format!("call {call} failed")));
            }
            match request {
                Request::Set => {
                    self.held = match self.sanitized {
                        Some(sanitized) if *config != EARLIER => sanitized,
                        _ => *config,
                    };
                    *config = self.held;
                }
                Request::Get => *config = self.held,
            }
            Ok(())
        }
    }

    const ROLLED_BACK: &str = "the earlier RS-485 settings were written back";
    const SET_THEN_ROLLED_BACK: [Request; 4] =
        [Request::Get, Request::Set, Request::Get, Request::Set];

    #[test]
    fn rejects_fractional_milliseconds_before_any_ioctl() {
        for (before_us, after_us) in [
            (1, 0),
            (999, 0),
            (1_001, 0),
            (0, 1),
            (0, 999),
            (0, 1_001),
            (u32::MAX, 0),
            (0, u32::MAX),
        ] {
            let error = configure(false, before_us, after_us, |_, _| {
                panic!("invalid delays must not reach the ioctl boundary")
            })
            .unwrap_err();
            assert!(matches!(error, Error::InvalidConfig(_)), "{error:?}");
            assert!(error.to_string().contains("multiples of 1000 microseconds"));
        }
    }

    #[test]
    fn reads_the_earlier_settings_then_sets_and_reads_back_in_milliseconds() {
        let mut kernel = Kernel::new();
        configure(false, 1_000, 2_000, |r, c| kernel.ioctl(r, c)).unwrap();
        assert_eq!(kernel.calls, [Request::Get, Request::Set, Request::Get]);
        let expected = SerialRs485 {
            flags: 0b011,
            delay_rts_before_send: 1,
            delay_rts_after_send: 2,
            padding: [0; 5],
        };
        assert_eq!(kernel.sets, [expected]);
        assert_eq!(kernel.held, expected);
    }

    #[test]
    fn a_mismatched_readback_writes_the_earlier_settings_back() {
        for (invert_rts, flags, before_ms, after_ms) in [
            (false, 0b010, 1, 2), // RS-485 disabled
            (false, 0b001, 1, 2), // RTS on send cleared
            (false, 0b111, 1, 2), // RTS after send set
            (true, 0b100, 1, 2),  // RS-485 disabled
            (true, 0b111, 1, 2),  // RTS on send set
            (true, 0b001, 1, 2),  // RTS after send cleared
            (false, 0b011, 0, 2), // before-send delay clamped
            (false, 0b011, 1, 0), // after-send delay clamped
        ] {
            let mut kernel = Kernel::new();
            // TIOCSRS485 can overwrite its input with sanitized settings.
            kernel.sanitized = Some(SerialRs485 {
                flags,
                delay_rts_before_send: before_ms,
                delay_rts_after_send: after_ms,
                ..SerialRs485::default()
            });
            let error = configure(invert_rts, 1_000, 2_000, |r, c| kernel.ioctl(r, c)).unwrap_err();
            assert!(matches!(error, Error::Unsupported(_)), "{error:?}");
            let message = error.to_string();
            assert!(message.contains("RS-485 readback mismatch"));
            assert!(message.contains(&format!("flags={flags:#010x}")));
            assert!(message.contains(&format!("delay_before_send_ms={before_ms}")));
            assert!(message.contains(&format!("delay_after_send_ms={after_ms}")));
            assert!(message.contains(ROLLED_BACK), "{message}");
            assert_eq!(kernel.calls, SET_THEN_ROLLED_BACK);
            assert_eq!(kernel.sets.last(), Some(&EARLIER));
            assert_eq!(kernel.held, EARLIER);
        }
    }

    #[test]
    fn a_failed_set_writes_the_earlier_settings_back() {
        let mut kernel = Kernel::new().failing(1, ErrorKind::PermissionDenied);
        let error = configure(false, 0, 0, |r, c| kernel.ioctl(r, c)).unwrap_err();
        // The ioctl's own failure, with its kind (#1833).
        assert!(
            matches!(&error, Error::Transport(io) if io.kind() == ErrorKind::PermissionDenied),
            "{error:?}"
        );
        let message = error.to_string();
        assert!(message.contains("TIOCSRS485 ioctl failed"), "{message}");
        assert!(message.contains("call 1 failed"), "{message}");
        assert!(message.contains(ROLLED_BACK), "{message}");
        // No readback, no retry: the one set after it is the write-back.
        assert_eq!(kernel.calls, [Request::Get, Request::Set, Request::Set]);
        assert_eq!(kernel.sets.last(), Some(&EARLIER));
        assert_eq!(kernel.held, EARLIER);
    }

    #[test]
    fn a_failed_readback_writes_the_earlier_settings_back() {
        let mut kernel = Kernel::new().failing(2, ErrorKind::Unsupported);
        let error = configure(false, 0, 0, |r, c| kernel.ioctl(r, c)).unwrap_err();
        assert!(
            matches!(&error, Error::Transport(io) if io.kind() == ErrorKind::Unsupported),
            "{error:?}"
        );
        let message = error.to_string();
        assert!(message.contains("TIOCGRS485 ioctl failed after setting RS-485"));
        assert!(message.contains("call 2 failed"), "{message}");
        assert!(message.contains(ROLLED_BACK), "{message}");
        assert_eq!(kernel.calls, SET_THEN_ROLLED_BACK);
        assert_eq!(kernel.held, EARLIER);
    }

    #[test]
    fn a_failed_first_read_changes_nothing() {
        let mut kernel = Kernel::new().failing(0, ErrorKind::PermissionDenied);
        let error = configure(false, 0, 0, |r, c| kernel.ioctl(r, c)).unwrap_err();
        assert!(
            matches!(&error, Error::Transport(io) if io.kind() == ErrorKind::PermissionDenied),
            "{error:?}"
        );
        let message = error.to_string();
        assert!(message.contains("nothing was changed"), "{message}");
        assert_eq!(kernel.calls, [Request::Get]);
        assert_eq!(kernel.held, EARLIER);
    }

    #[test]
    fn a_failed_write_back_says_the_configuration_may_have_changed() {
        let mut kernel = Kernel::new().failing(3, ErrorKind::Other);
        kernel.sanitized = Some(SerialRs485::default());
        let error = configure(false, 0, 0, |r, c| kernel.ioctl(r, c)).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("RS-485 readback mismatch"), "{message}");
        assert!(
            message.contains("back failed too (call 3 failed)"),
            "{message}"
        );
        assert!(message.contains("may have changed"), "{message}");
        assert!(!message.contains(ROLLED_BACK), "{message}");
        assert_eq!(kernel.calls, SET_THEN_ROLLED_BACK);
    }

    #[test]
    fn accepts_exact_boundary_delays_and_preserves_both_rts_polarities() {
        for (before_us, after_us, before_ms, after_ms) in [
            (0, 0, 0, 0),
            (0, 4_294_967_000, 0, 4_294_967),
            (4_294_967_000, 0, 4_294_967, 0),
        ] {
            for (invert_rts, flags) in [(false, 0b011), (true, 0b101)] {
                let expected = SerialRs485 {
                    flags,
                    delay_rts_before_send: before_ms,
                    delay_rts_after_send: after_ms,
                    padding: [0; 5],
                };
                let mut kernel = Kernel::new();
                configure(invert_rts, before_us, after_us, |r, c| kernel.ioctl(r, c)).unwrap();
                assert_eq!(kernel.sets, [expected]);
                assert_eq!(kernel.held, expected);
            }
        }
    }

    #[test]
    fn allows_unrelated_readback_flags() {
        let mut kernel = Kernel::new();
        // Driver-reported bus termination on top of what was asked.
        kernel.sanitized = Some(SerialRs485 {
            flags: 0b011 | 1 << 5,
            ..SerialRs485::default()
        });
        configure(false, 0, 0, |r, c| kernel.ioctl(r, c)).unwrap();
        assert_eq!(kernel.calls, [Request::Get, Request::Set, Request::Get]);
    }
}
