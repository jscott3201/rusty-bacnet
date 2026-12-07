//! The database's leave to tell an object its claim (#2882).

/// Leave to tell an object the Protocol_Revision its device claims, which
/// only an [`ObjectDatabase`](crate::database::ObjectDatabase) gives.
/// [`BACnetObject::tell_claim`](crate::traits::BACnetObject::tell_claim)
/// takes one by reference, so code that merely holds an object, through
/// [`get_mut`](crate::database::ObjectDatabase::get_mut) or otherwise,
/// can't tell it a claim the database doesn't have (#2846).
///
/// It seals out callers, not implementers. A wrapper handed one passes it
/// on to the object it wraps, and could as well pass it on with another
/// claim, or to another object it holds: the trait trusts each
/// implementation with that. Nor does it keep every object in step: one
/// inside a wrapper that doesn't forward the call keeps the claim it had
/// when wrapped, and one that refuses its claim back after a refused
/// change keeps the claim it was told last.
///
/// Nothing outside this crate can make one, and a borrowed one can't be
/// kept past the call:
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
