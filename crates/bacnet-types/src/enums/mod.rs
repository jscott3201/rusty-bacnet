//! BACnet enumeration types per ASHRAE 135-2020.
//!
//! Uses newtype wrappers (e.g. `ObjectType(u32)`) with associated constants
//! rather than Rust enums so that vendor-proprietary values pass through
//! without panicking. Every type provides `from_raw` / `to_raw` for
//! wire-level conversion and a human-readable `Display` impl.

// ---------------------------------------------------------------------------
// Macro to reduce boilerplate for newtype enum wrappers
// ---------------------------------------------------------------------------

/// Generates a newtype wrapper struct with associated constants, `from_raw`,
/// `to_raw`, `Display`, and optional `Debug` that shows the symbolic name.
///
/// A member that a revision after 135-2020 introduced carries that revision
/// after its value, `const X = 47828 => 26;` (#2848), which
/// `introduced_in` reports. A member without a mark is in 135-2020 (revision
/// 22) or an earlier edition. `=> unknown` marks one that a later revision
/// introduced through an addendum this crate's sources don't hold.
macro_rules! bacnet_enum {
    (@revision) => {
        Some(22)
    };
    (@revision unknown) => {
        None
    };
    (@revision $revision:literal) => {
        Some($revision)
    };
    (@revision_doc unknown) => {
        "Introduced after protocol revision 22 by an addendum whose revision is not confirmed here."
    };
    (@revision_doc $revision:literal) => {
        concat!("Introduced in protocol revision ", stringify!($revision), ".")
    };
    (
        $(#[$meta:meta])*
        $vis:vis struct $Name:ident($inner:ty);
        $(
            $(#[$vmeta:meta])*
            const $VARIANT:ident = $val:expr_2021 $(=> $revision:tt)?;
        )*
    ) => {
        $(#[$meta])*
        // Ordered by raw value, so a value can key a B-tree map (#2303).
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        $vis struct $Name($inner);

        impl $Name {
            $(
                // Hand-written docs come first and stay the summary; the wire
                // value follows as its own paragraph (#902).
                $(#[$vmeta])*
                #[doc = ""]
                #[doc = concat!("Wire value `", stringify!($val), "`.")]
                $(
                    #[doc = ""]
                    #[doc = bacnet_enum!(@revision_doc $revision)]
                )?
                pub const $VARIANT: Self = Self($val);
            )*

            /// Create from a raw wire value.
            #[inline]
            pub const fn from_raw(value: $inner) -> Self {
                Self(value)
            }

            /// Return the raw wire value.
            #[inline]
            pub const fn to_raw(self) -> $inner {
                self.0
            }

            /// The constant's name, or `None` for a value without one.
            pub const fn name(self) -> Option<&'static str> {
                match self.0 {
                    $( $val => Some(stringify!($VARIANT)), )*
                    _ => None,
                }
            }

            /// The protocol revision that introduced this value (#2848): 22
            /// for one that 135-2020 or an earlier edition already has
            /// (earlier revisions are not told apart), the revision of the
            /// addendum that added a later one, and `None` for a value the
            /// table doesn't name or one whose introducing revision is not
            /// confirmed. A value an older edition had and 135-2020 removed
            /// still reads 22, and a later addendum's new name for an older
            /// value doesn't change its revision.
            pub const fn introduced_in(self) -> Option<u16> {
                match self.0 {
                    $( $val => bacnet_enum!(@revision $($revision)?), )*
                    _ => None,
                }
            }

            /// All named constants as (name, value) pairs.
            pub const ALL_NAMED: &[(&str, Self)] = &[
                $( (stringify!($VARIANT), Self($val)), )*
            ];
        }

        impl core::fmt::Debug for $Name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                match self.0 {
                    $( $val => f.write_str(concat!(stringify!($Name), "::", stringify!($VARIANT))), )*
                    other => write!(f, "{}({})", stringify!($Name), other),
                }
            }
        }

        impl core::fmt::Display for $Name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                match self.0 {
                    $( $val => f.write_str(stringify!($VARIANT)), )*
                    other => write!(f, "{}", other),
                }
            }
        }

        impl core::str::FromStr for $Name {
            type Err = $crate::enums::ParseEnumError;

            /// Parse a symbolic constant name, ignoring `_`/`-` separators and
            /// ASCII case, so every common spelling of a name is accepted
            /// (`ANALOG_INPUT`, `analog-input`, `AnalogInput`, `analogInput`, ...).
            ///
            /// Raw numeric values are *not* accepted; use
            /// [`from_raw`](Self::from_raw) for those.
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::ALL_NAMED
                    .iter()
                    .find(|(name, _)| $crate::enums::names_eq(name, s))
                    .map(|&(_, value)| value)
                    .ok_or($crate::enums::ParseEnumError {
                        type_name: stringify!($Name),
                    })
            }
        }
    };
}

// ---------------------------------------------------------------------------
// Name parsing
// ---------------------------------------------------------------------------

/// Returned by the `FromStr` impls of the BACnet enum newtypes when a string
/// does not name any known constant of that type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ParseEnumError {
    type_name: &'static str,
}

impl ParseEnumError {
    /// The name of the enum type that failed to parse, e.g. `"ObjectType"`.
    #[inline]
    pub const fn type_name(&self) -> &'static str {
        self.type_name
    }
}

impl core::fmt::Display for ParseEnumError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "not a known {} name", self.type_name)
    }
}

impl core::error::Error for ParseEnumError {}

/// Compare two enum names for equality, ignoring `_`/`-` separators and ASCII
/// case. Dropping separators and folding case collapses every supported spelling
/// (lowercase, UPPERCASE, PascalCase, camelCase, snake_case,
/// SCREAMING_SNAKE_CASE, kebab-case, SCREAMING-KEBAB-CASE) onto the same form,
/// and comparing lazily keeps this allocation-free.
pub(crate) fn names_eq(a: &str, b: &str) -> bool {
    fn significant(s: &str) -> impl Iterator<Item = char> + '_ {
        s.chars()
            .filter(|c| *c != '_' && *c != '-')
            .map(|c| c.to_ascii_lowercase())
    }

    significant(a).eq(significant(b))
}

mod object_type;
pub use object_type::*;
mod property_id;
pub use property_id::*;
mod protocol;
pub use protocol::*;
mod object_level;
pub use object_level::*;
mod network_port;
pub use network_port::*;
mod life_safety;
pub use life_safety::*;
mod scheduling;
pub use scheduling::*;
mod access;
pub use access::*;
mod lighting;
pub use lighting::*;
mod lift;
pub use lift::*;
mod misc;
pub use misc::*;
mod audit;
pub use audit::*;
mod units;
pub use units::*;
// Resolution promotes a PropertyValue, which needs alloc.
#[cfg(feature = "alloc")]
mod resolve;
#[cfg(feature = "alloc")]
pub use resolve::*;

#[cfg(test)]
mod service_names_tests;

// The tests resolve values, which needs alloc.
#[cfg(all(test, feature = "alloc"))]
mod tests;
// The values named through revision 30, and the members renamed to the
// newest published names (#2848).
#[cfg(all(test, feature = "alloc"))]
mod later_names_tests;
#[cfg(all(test, feature = "alloc"))]
mod newest_names_tests;
// Each mark #2848 added, by addendum.
#[cfg(all(test, feature = "alloc"))]
mod marks_tests;
