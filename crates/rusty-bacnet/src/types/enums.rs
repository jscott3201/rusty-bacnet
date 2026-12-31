use super::int_enums::{self, PyIntEnum};
use super::*;

/// One of the enumerations that arguments take only as a member of its class,
/// where a property identifier can't stand in for an object type.
///
/// Extracting one takes a member of `T`'s own class, named or not: a plain int
/// and a member of any other class are a TypeError, though every member is an
/// int (#2930). A value going to Python becomes its member. An argument that
/// takes an enum *or* an int is read by `int_enums` instead.
#[derive(Clone, Copy)]
pub struct EnumMember<T> {
    pub(crate) inner: T,
}

impl<T: Copy> EnumMember<T> {
    pub fn to_rust(self) -> T {
        self.inner
    }
}

impl<'a, 'py, T: PyIntEnum> FromPyObject<'a, 'py> for EnumMember<T> {
    type Error = PyErr;

    fn extract(value: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        int_enums::member_from_py(&value).map(|inner| Self { inner })
    }
}

impl<'py, T: PyIntEnum> IntoPyObject<'py> for EnumMember<T> {
    type Target = PyAny;
    type Output = Bound<'py, PyAny>;
    type Error = PyErr;

    fn into_pyobject(self, py: Python<'py>) -> PyResult<Self::Output> {
        int_enums::to_py(py, self.inner)
    }
}

pub type PyObjectType = EnumMember<bacnet_enums::ObjectType>;
pub type PyPropertyIdentifier = EnumMember<bacnet_enums::PropertyIdentifier>;
pub type PyAuditOperation = EnumMember<bacnet_enums::AuditOperation>;
pub type PyEnableDisable = EnumMember<bacnet_enums::EnableDisable>;
pub type PyReinitializedState = EnumMember<bacnet_enums::ReinitializedState>;
pub type PySegmentation = EnumMember<bacnet_enums::Segmentation>;
pub type PyLifeSafetyOperation = EnumMember<bacnet_enums::LifeSafetyOperation>;
pub type PyReliability = EnumMember<bacnet_enums::Reliability>;
pub type PyEventState = EnumMember<bacnet_enums::EventState>;
pub type PyAcknowledgmentFilter = EnumMember<bacnet_enums::AcknowledgmentFilter>;
pub type PyEnrollmentSummaryEventStateFilter =
    EnumMember<bacnet_enums::EnrollmentSummaryEventStateFilter>;
pub type PyEventType = EnumMember<bacnet_enums::EventType>;
pub type PyNotifyType = EnumMember<bacnet_enums::NotifyType>;
pub type PyMessagePriority = EnumMember<bacnet_enums::MessagePriority>;
pub type PyVTClass = EnumMember<bacnet_enums::VTClass>;
