//! The BACnet enumerations as Python `enum.IntEnum` classes (#1816, #2580,
//! #2930): all 21 are built here, on one base.
//!
//! Many values travel as plain integers in the API (an enumerated value read
//! from a device, the `units=` and `polarity=` arguments, an event's
//! `new_state`), so the members are `int`s: a member compares equal to its
//! number, hashes like it and passes wherever an `int` does.
//!
//! That makes a member of one class look like a number for another, so the
//! arguments that name an enum check the class:
//!
//! - one that takes only a member (an object type, a property) extracts an
//!   [`EnumMember`](super::EnumMember), which refuses a plain int and any
//!   other class's member;
//! - one that takes a member or an int (`units`, `polarity`, an error class
//!   and code pair) goes through [`from_py`], [`units_arg`] or
//!   [`polarity_arg`], which refuse any other class's member.
//!
//! An argument that is a plain number (an instance, a priority) takes any
//! int, a member included.
//!
//! A value without a name (a proprietary code, or one the stack doesn't know)
//! is a pseudo-member of its class: `ErrorCode(300)` or `ErrorCode.from_raw(300)`
//! returns an `ErrorCode` that equals 300, has `name` `None` and reads as
//! `ErrorCode(300)`. So every value the stack hands out is an instance of its
//! class, named or not. A number outside the field's range is a `ValueError`.
//!
//! The members come from `ALL_NAMED` in `bacnet-types`, so nothing is listed
//! twice. Each class is built on first use, by the module's init or by the
//! first conversion, whichever comes first.

use std::ffi::CString;

use bacnet_types::enums as bacnet_enums;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyBool, PyDict, PyInt, PyList, PyType};

/// The shared base class: the pseudo-members, `from_raw`, `to_raw` and the
/// repr, which names the member (`ErrorClass.PROPERTY`).
const BASE: &str = r#"
import enum


class BacnetIntEnum(enum.IntEnum):
    """Base of the rusty_bacnet IntEnum classes."""

    @classmethod
    def _missing_(cls, value):
        if isinstance(value, bool) or not isinstance(value, int):
            return None
        if not 0 <= value <= cls._raw_max:
            return None
        member = int.__new__(cls, value)
        member._name_ = None
        member._value_ = int(value)
        return member

    @classmethod
    def from_raw(cls, value):
        """The member for ``value``; a pseudo-member when it has no name."""
        return cls(value)

    def to_raw(self):
        """The raw integer value."""
        return int(self)

    def __repr__(self):
        if self._name_ is None:
            return f"{type(self).__name__}({int(self)})"
        return f"{type(self).__name__}.{self._name_}"
"#;

static BASE_CLASS: PyOnceLock<Py<PyType>> = PyOnceLock::new();

/// One of the IntEnum classes.
pub(crate) trait PyIntEnum: Copy {
    /// The class name in `rusty_bacnet`.
    const NAME: &'static str;
    /// The class docstring.
    const DOC: &'static str;
    /// The largest raw value the field holds.
    const RAW_MAX: u32;

    /// Where the built class is kept.
    fn cell() -> &'static PyOnceLock<Py<PyType>>;
    /// The named values, in `ALL_NAMED` order.
    fn named() -> Vec<(&'static str, u32)>;
    /// The raw value.
    fn raw(self) -> u32;
    /// The value for a raw number within `RAW_MAX`.
    fn from_raw_checked(raw: u32) -> Self;
}

/// Implements [`PyIntEnum`] for each enumeration of the table, and
/// [`register`], which adds their classes to the module.
macro_rules! py_int_enums {
    ($($Rust:ident, $raw:ty, $doc:literal;)*) => {
        $(
            impl PyIntEnum for bacnet_enums::$Rust {
                const NAME: &'static str = stringify!($Rust);
                const DOC: &'static str = $doc;
                const RAW_MAX: u32 = <$raw>::MAX as u32;

                fn cell() -> &'static PyOnceLock<Py<PyType>> {
                    static CELL: PyOnceLock<Py<PyType>> = PyOnceLock::new();
                    &CELL
                }

                fn named() -> Vec<(&'static str, u32)> {
                    Self::ALL_NAMED
                        .iter()
                        .map(|(name, value)| (*name, u32::from(value.to_raw())))
                        .collect()
                }

                fn raw(self) -> u32 {
                    u32::from(self.to_raw())
                }

                fn from_raw_checked(raw: u32) -> Self {
                    // RAW_MAX bounds `raw`, so the cast keeps every bit.
                    Self::from_raw(raw as $raw)
                }
            }
        )*

        /// Add the classes to the module.
        pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
            let py = m.py();
            $(m.add(stringify!($Rust), class::<bacnet_enums::$Rust>(py)?)?;)*
            Ok(())
        }
    };
}

py_int_enums! {
    ObjectType, u32, "BACnet object type (Clause 12). Members are ints.";
    PropertyIdentifier, u32, "BACnet property identifier (Clause 12). Members are ints.";
    EngineeringUnits, u32,
        "BACnet engineering units (Clause 21, BACnetEngineeringUnits). Members are ints.";
    ErrorClass, u16, "BACnet error class (Clause 18). Members are ints.";
    ErrorCode, u16, "BACnet error code (Clause 18). Members are ints.";
    RejectReason, u8, "BACnet reject reason (Clause 18.9). Members are ints.";
    AbortReason, u8, "BACnet abort reason (Clause 18.10). Members are ints.";
    Polarity, u32,
        "BACnet polarity of a Binary Input or Output (Clause 12, BACnetPolarity). Members are ints.";
    AuditOperation, u32,
        "BACnet audited operation (Clause 21, BACnetAuditOperation). Members are ints.";
    EnableDisable, u32,
        "What DeviceCommunicationControl asks for (Clause 16.1). Members are ints.";
    ReinitializedState, u32,
        "What ReinitializeDevice asks for (Clause 16.4). Members are ints.";
    Segmentation, u8, "BACnet segmentation support (Clause 20.1.2.4). Members are ints.";
    LifeSafetyOperation, u32,
        "BACnet life safety operation (Clause 12.15.13). Members are ints.";
    Reliability, u32, "BACnet reliability (Clause 12). Members are ints.";
    EventState, u32, "BACnet event state (Clause 12). Members are ints.";
    AcknowledgmentFilter, u32,
        "GetEnrollmentSummary's acknowledgment filter (Clause 13.11.1.1). Members are ints.";
    EnrollmentSummaryEventStateFilter, u32,
        "GetEnrollmentSummary's event state filter (Clause 13.11.1.1). Members are ints.";
    EventType, u32, "BACnet event type (Clause 12.12.6). Members are ints.";
    NotifyType, u32, "BACnet notify type (Clause 21, BACnetNotifyType). Members are ints.";
    MessagePriority, u32, "BACnet text message priority (Clause 16.5). Members are ints.";
    VTClass, u32, "BACnet virtual terminal class (Clause 17.2). Members are ints.";
}

fn base_class(py: Python<'_>) -> PyResult<&Bound<'_, PyType>> {
    BASE_CLASS
        .get_or_try_init(py, || {
            let code = CString::new(BASE).expect("no NUL in the base class source");
            let module = PyModule::from_code(
                py,
                &code,
                c"rusty_bacnet/_int_enum.py",
                c"rusty_bacnet._int_enum",
            )?;
            Ok(module
                .getattr("BacnetIntEnum")?
                .cast_into::<PyType>()?
                .unbind())
        })
        .map(|class| class.bind(py))
}

/// `T`'s class, built on first use.
pub(crate) fn class<T: PyIntEnum>(py: Python<'_>) -> PyResult<&Bound<'_, PyType>> {
    T::cell()
        .get_or_try_init(py, || {
            let members = PyList::empty(py);
            for (name, value) in T::named() {
                members.append((name, value))?;
            }
            let options = PyDict::new(py);
            options.set_item("module", "rusty_bacnet")?;
            options.set_item("qualname", T::NAME)?;
            let class = base_class(py)?
                .call((T::NAME, members), Some(&options))?
                .cast_into::<PyType>()?;
            class.setattr("_raw_max", T::RAW_MAX)?;
            class.setattr("__doc__", T::DOC)?;
            Ok(class.unbind())
        })
        .map(|class| class.bind(py))
}

/// `value` as a member of its class: the named member, or a pseudo-member
/// for a value without a name.
pub(crate) fn to_py<'py, T: PyIntEnum>(py: Python<'py>, value: T) -> PyResult<Bound<'py, PyAny>> {
    class::<T>(py)?.call1((value.raw(),))
}

/// A value's class name, for the refusals.
fn type_name(value: &Bound<'_, PyAny>) -> String {
    value
        .get_type()
        .name()
        .map_or_else(|_| "object".to_owned(), |name| name.to_string())
}

/// Whether `value` is a member of `T`'s own class, named or not. The type is
/// compared, since `isinstance` believes an object's own `__class__`
/// (`MagicMock(spec=ObjectType)`), and a class with members has no subclasses.
pub(crate) fn is_member<T: PyIntEnum>(value: &Bound<'_, PyAny>) -> PyResult<bool> {
    Ok(value.get_type().is(class::<T>(value.py())?))
}

/// A member of `T`'s own class as the value. Anything else is a TypeError: a
/// plain int, and a member of another BACnet enum, though both are ints.
pub(crate) fn member_from_py<T: PyIntEnum>(value: &Bound<'_, PyAny>) -> PyResult<T> {
    if !is_member::<T>(value)? {
        return Err(PyTypeError::new_err(format!(
            "expected {}, not {}",
            T::NAME,
            type_name(value)
        )));
    }
    // `_missing_` holds a pseudo-member to RAW_MAX, as the table does a member.
    Ok(T::from_raw_checked(value.extract()?))
}

/// Refuse a member of a BACnet enum other than `T` where `T` or an int is
/// taken: without this, `units=ObjectType.DEVICE` is unit 8 (#2930). Any
/// other value passes, for the caller to read. `isinstance` decides here, not
/// the exact type as in [`is_member`]: a proxy of a member of another enum
/// claims its class, and is refused too.
fn refuse_other_enum<T: PyIntEnum>(value: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = value.py();
    if value.is_instance(base_class(py)?)? && !value.is_instance(class::<T>(py)?)? {
        return Err(PyTypeError::new_err(format!(
            "expected {} or int, not {}",
            T::NAME,
            type_name(value)
        )));
    }
    Ok(())
}

/// A member of `T`'s class or a plain int in its range, as the value. A
/// bool is refused, though Python counts it as an int, and so is a member of
/// another BACnet enum.
pub(crate) fn from_py<T: PyIntEnum>(value: &Bound<'_, PyAny>) -> PyResult<T> {
    if value.is_instance_of::<PyBool>() {
        return Err(PyTypeError::new_err(format!(
            "expected {} or int, not bool",
            T::NAME
        )));
    }
    refuse_other_enum::<T>(value)?;
    let raw: i128 = value
        .extract()
        .map_err(|_| PyTypeError::new_err(format!("expected {} or int", T::NAME)))?;
    match u32::try_from(raw) {
        Ok(raw) if raw <= T::RAW_MAX => Ok(T::from_raw_checked(raw)),
        _ => Err(PyValueError::new_err(format!(
            "{raw} is outside {}'s range 0..={}",
            T::NAME,
            T::RAW_MAX
        ))),
    }
}

/// A `units` argument: an `EngineeringUnits` member or an int, as its raw
/// value. A member of another BACnet enum is a TypeError; an int is read as
/// any unsigned 32-bit argument is.
pub(crate) fn units_arg(value: &Bound<'_, PyAny>) -> PyResult<u32> {
    refuse_other_enum::<bacnet_enums::EngineeringUnits>(value)?;
    value.extract()
}

/// [`units_arg`] for an argument that may be None.
pub(crate) fn optional_units_arg(value: &Bound<'_, PyAny>) -> PyResult<Option<u32>> {
    (!value.is_none()).then(|| units_arg(value)).transpose()
}

/// A `polarity` argument (#2580): a `Polarity` member or an int, as its raw
/// value. Anything but NORMAL (0) or REVERSE (1), however large or negative,
/// raises the BacnetProtocolError PROPERTY / VALUE_OUT_OF_RANGE that the
/// objects' `set_polarity` raises; a bool, a member of another BACnet enum or
/// anything that isn't an int is a TypeError.
pub(crate) fn polarity_arg(value: &Bound<'_, PyAny>) -> PyResult<u32> {
    if value.is_instance_of::<PyBool>() || !value.is_instance_of::<PyInt>() {
        return Err(PyTypeError::new_err(
            "polarity must be a Polarity or an int",
        ));
    }
    refuse_other_enum::<bacnet_enums::Polarity>(value)?;
    value
        .extract::<i64>()
        .ok()
        .and_then(|raw| u32::try_from(raw).ok())
        .filter(|raw| *raw <= bacnet_enums::Polarity::REVERSE.to_raw())
        .ok_or_else(|| {
            crate::errors::to_py_err(bacnet_types::error::Error::protocol(
                bacnet_enums::ErrorClass::PROPERTY,
                bacnet_enums::ErrorCode::VALUE_OUT_OF_RANGE,
            ))
        })
}

/// A value converted to its IntEnum member when it goes to Python.
#[derive(Clone, Copy)]
pub(crate) struct IntEnumValue<T>(pub(crate) T);

impl<'py, T: PyIntEnum> IntoPyObject<'py> for IntEnumValue<T> {
    type Target = PyAny;
    type Output = Bound<'py, PyAny>;
    type Error = PyErr;

    fn into_pyobject(self, py: Python<'py>) -> PyResult<Self::Output> {
        to_py(py, self.0)
    }
}
