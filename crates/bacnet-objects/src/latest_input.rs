//! The latest input an Analog, Binary or Multi-state Input's application
//! gave it, kept apart from the Present_Value it serves (#3156).
//!
//! While Out_Of_Service is TRUE the three types stop following their input
//! and let a client simulate Present_Value (Clauses 12.2.10, 12.6.10 and
//! 12.18.10). The clauses don't say what becomes of a reading that arrives
//! meanwhile, nor what Present_Value is once the object is back in service.
//! These objects answer both the same way:
//!
//! - The application's input is taken in either state and kept here. In
//!   service Present_Value follows it at once; out of service Present_Value
//!   stays the client's.
//! - The return to service makes Present_Value the latest input, whether it
//!   came before or during the time out of service, so a simulated value
//!   doesn't outlast the simulation where there is an input to serve.
//! - An object whose application never gave an input has nothing to return
//!   to: Present_Value stays as the client left it.
//!
//! The input lives as long as the object. No storage keeps it, as none keeps
//! an Input's Present_Value.

/// The latest input the application gave: a Present_Value for an Analog or
/// Multi-state Input, the physical state for a Binary Input, which derives
/// Present_Value from it through Polarity.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LatestInput<T>(Option<T>);

impl<T: Copy> LatestInput<T> {
    /// No input given yet.
    pub(crate) const fn none() -> Self {
        Self(None)
    }

    /// Keep `input`, in or out of service, in place of the one before it.
    pub(crate) fn keep(&mut self, input: T) {
        self.0 = Some(input);
    }

    /// The input kept, whether or not Present_Value follows it now.
    pub(crate) fn kept(&self) -> Option<T> {
        self.0
    }

    /// The input Present_Value follows: `None` while `out_of_service`, or
    /// before the application gave one, when Present_Value stays as it is.
    pub(crate) fn followed(&self, out_of_service: bool) -> Option<T> {
        if out_of_service { None } else { self.0 }
    }
}
