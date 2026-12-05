//! The constructor's keyword-only `password_throttle` dict (#2915), read into
//! the Rust `PasswordThrottle` the server starts with.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use bacnet_server::server::{PasswordFailureLimit, PasswordThrottle};

use super::policy_dict::{entries, unexpected_key};

const POLICY: &str = "password_throttle";

/// Read `password_throttle` into a validated `PasswordThrottle`.
///
/// `per_source` and `global` are `(capacity, refill_interval_ms)` pairs, the
/// shape `dcc_disable_rate_limit` takes, and `max_sources` is an int. A key
/// left out keeps the Rust default, so `None` and `{}` both give
/// `PasswordThrottle::default()`: the throttle is always on.
///
/// An unknown or non-str key and a value of the wrong type raise TypeError, a
/// negative or oversized integer OverflowError, and what
/// `PasswordThrottle::validate` refuses ValueError: a capacity outside
/// 1..=65535, an interval outside 1..=86400000 ms, or `max_sources` outside
/// 1..=65536.
///
/// Neither the destructuring of the defaults nor the literal that rebuilds
/// the throttle uses `..`, so a field added to `PasswordThrottle` stops the
/// bindings compiling until it is bound here.
pub(crate) fn password_throttle(dict: Option<&Bound<'_, PyDict>>) -> PyResult<PasswordThrottle> {
    let PasswordThrottle {
        mut per_source,
        mut global,
        mut max_sources,
    } = PasswordThrottle::default();
    for (key, value) in entries(POLICY, dict)? {
        match key.as_str() {
            "per_source" => per_source = limit(field(&key, &value)?),
            "global" => global = limit(field(&key, &value)?),
            "max_sources" => max_sources = field(&key, &value)?,
            _ => return Err(unexpected_key(POLICY, &key)),
        }
    }
    let throttle = PasswordThrottle {
        per_source,
        global,
        max_sources,
    };
    throttle
        .validate()
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(throttle)
}

/// A bucket from its `(capacity, refill_interval_ms)` pair.
fn limit((capacity, refill_interval_ms): (u32, u64)) -> PasswordFailureLimit {
    PasswordFailureLimit {
        capacity,
        refill_interval_ms,
    }
}

/// Extract one `password_throttle` value; see [`super::policy_dict::field`].
fn field<'py, T: FromPyObjectOwned<'py>>(key: &str, value: &Bound<'py, PyAny>) -> PyResult<T> {
    super::policy_dict::field(POLICY, key, value)
}
