//! The database's leave to tell an object its claim (#2882).

/// Leave to tell an object the Protocol_Revision its device claims, which
/// only an [`ObjectDatabase`](crate::database::ObjectDatabase) gives.
/// [`BACnetObject::tell_claim`](crate::traits::BACnetObject::tell_claim)
/// takes one by reference, so an object the database holds learns a claim
/// only from it and is never out of step with it (#2846).
///
/// A wrapper passes on the one it is handed. Nothing outside this crate can
/// make one, and a borrowed one can't be kept past the call:
///
/// ```compile_fail,E0423
/// use bacnet_objects::traits::ClaimToken;
/// let token = ClaimToken(());
/// ```
#[derive(Debug)]
pub struct ClaimToken(());

impl ClaimToken {
    /// The database's own.
    pub(crate) const fn new() -> Self {
        Self(())
    }

    /// Not a stable API: for the forwarding tests of wrappers in other
    /// crates, under the `test-support` feature, which a product build
    /// never enables.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub const fn for_tests() -> Self {
        Self(())
    }
}
