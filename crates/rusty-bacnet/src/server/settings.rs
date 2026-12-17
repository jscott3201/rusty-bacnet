//! `BACnetServer`'s server keywords (#2617): the ones that say what the
//! server lets peers do and how much work it takes on, as opposed to the
//! keywords that pick its link or describe its Device. One parser reads
//! them, [`ServerKeywordArgs::parse`], and one place puts them on a Rust
//! server builder, [`ServerSettings::apply`], so a constructor that takes
//! the same keywords (the Python node's, the next step of #2617) reads
//! them with the same names, defaults and refusals as `BACnetServer()`.
//!
//! The keywords: `mutation_policy`, `dcc_password`, `dcc_policy`,
//! `dcc_source_restriction`, `dcc_disable_rate_limit`, `reinit_password`,
//! `password_throttle`, `on_reinitialize`, `after_reinitialize`, the seven
//! request-admission limits, the seventeen service budgets, `cov_policy`,
//! `time_sync_policy`, `utc_offset_minutes`, `daylight_savings` and
//! `clock_zone_writable`.

use std::sync::Arc;

use bacnet_device_core::cov::CovPolicy;
use bacnet_server::server::{
    ClockConfig, DccDisableRateLimit, DccPolicy, DccSourceRestriction, PasswordThrottle,
    ServerBuilder, TimeSyncPolicy,
};
use bacnet_transport::port::TransportPort;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use super::server_methods::constructor_budgets::{
    BudgetKeywords, Budgets, DccConfiguration, budgets, dcc_configuration,
};
use crate::mutation_policy::MutationSetting;
use crate::reinitialize::PyReinitialize;
use crate::sc_port::ScPortKeywords;

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;

/// The server keywords as the caller gave them, `mutation_policy` already
/// read by its own argument converter.
pub(crate) struct ServerKeywordArgs<'a, 'py> {
    pub(crate) mutation_policy: MutationSetting,
    pub(crate) dcc_password: Option<String>,
    pub(crate) dcc_policy: &'a str,
    pub(crate) dcc_source_restriction: Option<Vec<(Option<u16>, Vec<u8>)>>,
    pub(crate) dcc_disable_rate_limit: Option<(u32, u64)>,
    pub(crate) reinit_password: Option<String>,
    pub(crate) password_throttle: Option<&'a Bound<'py, PyDict>>,
    pub(crate) on_reinitialize: Option<&'a Bound<'py, PyAny>>,
    pub(crate) after_reinitialize: Option<&'a Bound<'py, PyAny>>,
    pub(crate) budgets: BudgetKeywords,
    pub(crate) cov_policy: Option<&'a Bound<'py, PyDict>>,
    pub(crate) time_sync_policy: Option<&'a Bound<'py, PyDict>>,
    pub(crate) utc_offset_minutes: i16,
    pub(crate) daylight_savings: bool,
    pub(crate) clock_zone_writable: bool,
}

/// The validated server keywords a start builds its server with.
#[derive(Clone)]
pub(crate) struct ServerSettings {
    pub(crate) mutation: MutationSetting,
    dcc_password: Option<String>,
    dcc_policy: DccPolicy,
    dcc_source_restriction: Option<DccSourceRestriction>,
    dcc_disable_rate_limit: Option<DccDisableRateLimit>,
    reinit_password: Option<String>,
    /// The throttle on wrong DCC and ReinitializeDevice passwords (#2915).
    password_throttle: PasswordThrottle,
    /// The `on_reinitialize` and `after_reinitialize` callables (#1566).
    reinitialize: Option<Arc<PyReinitialize>>,
    budgets: Budgets,
    cov_policy: CovPolicy,
    time_sync_policy: TimeSyncPolicy,
    /// The zone the Device clock starts in.
    clock_zone: ClockConfig,
    /// Whether a peer may write the Device's UTC_Offset and
    /// Daylight_Savings_Status (#2395).
    clock_zone_writable: bool,
    /// The BACnet/SC port's policy and storage (#2852), which a server on
    /// such a link sets after [`ServerKeywordArgs::parse`].
    pub(crate) sc_port: ScPortKeywords,
}

impl ServerKeywordArgs<'_, '_> {
    /// Check every keyword and read it into the settings, raising what
    /// `BACnetServer()` raises: ValueError for a value out of range or a
    /// combination refused (a DCC policy without the password it needs, a
    /// password past 20 characters, a zero budget, `after_reinitialize`
    /// without `on_reinitialize`), TypeError for a dict key or value of the
    /// wrong kind, OverflowError for a negative or oversized integer in a
    /// dict.
    pub(crate) fn parse(self) -> PyResult<ServerSettings> {
        let reinitialize =
            crate::reinitialize::parse(self.on_reinitialize, self.after_reinitialize)?;
        let DccConfiguration {
            policy: dcc_policy,
            source_restriction: dcc_source_restriction,
            disable_rate_limit: dcc_disable_rate_limit,
        } = dcc_configuration(
            self.dcc_policy,
            &self.dcc_password,
            self.dcc_source_restriction,
            self.dcc_disable_rate_limit,
        )?;
        crate::reinitialize::password_limit("reinit_password", self.reinit_password.as_deref())?;
        let budgets = budgets(self.budgets)?;
        let cov_policy = super::cov_policy::cov_policy(self.cov_policy)?;
        let time_sync_policy = super::time_sync_policy::time_sync_policy(self.time_sync_policy)?;
        let password_throttle =
            super::server_methods::password_throttle::password_throttle(self.password_throttle)?;
        let clock_zone = ClockConfig::new(self.utc_offset_minutes, self.daylight_savings)
            .map_err(|error| pyo3::exceptions::PyValueError::new_err(error.to_string()))?;
        Ok(ServerSettings {
            mutation: self.mutation_policy,
            dcc_password: self.dcc_password,
            dcc_policy,
            dcc_source_restriction,
            dcc_disable_rate_limit,
            reinit_password: self.reinit_password,
            password_throttle,
            reinitialize,
            budgets,
            cov_policy,
            time_sync_policy,
            clock_zone,
            clock_zone_writable: self.clock_zone_writable,
            sc_port: ScPortKeywords::default(),
        })
    }
}

impl Default for ServerSettings {
    /// The Rust server's defaults: what a server that was never given the
    /// keywords runs with (an endpoint's server handle keeps these, unused).
    fn default() -> Self {
        Self {
            mutation: MutationSetting::default(),
            dcc_password: None,
            dcc_policy: DccPolicy::default(),
            dcc_source_restriction: None,
            dcc_disable_rate_limit: None,
            reinit_password: None,
            password_throttle: PasswordThrottle::default(),
            reinitialize: None,
            budgets: Budgets::default(),
            cov_policy: CovPolicy::default(),
            time_sync_policy: TimeSyncPolicy::default(),
            clock_zone: ClockConfig::default(),
            clock_zone_writable: false,
            sc_port: ScPortKeywords::default(),
        }
    }
}

impl ServerSettings {
    /// The running event loop the `after_reinitialize` callable is to be
    /// bound to, read by a start with the interpreter attached; `None`
    /// without one. [`bind_event_loop`](Self::bind_event_loop) binds it
    /// once the start's checks have passed.
    pub(crate) fn running_loop(&self, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        match &self.reinitialize {
            Some(reinitialize) => reinitialize.running_loop(py),
            None => Ok(None),
        }
    }

    /// Bind the `after_reinitialize` callable to `event_loop`.
    pub(crate) fn bind_event_loop(&self, py: Python<'_>, event_loop: Py<PyAny>) {
        if let Some(reinitialize) = &self.reinitialize {
            reinitialize.set_event_loop(py, event_loop.into_bound(py));
        }
    }

    /// `builder` with every one of these settings. `audit_allow_all` is
    /// whether the server's Audit Log sink takes every Audit notification,
    /// which the one policy a Python server installs decides beside its
    /// mutations and its BACnet/SC port's changes
    /// ([`crate::mutation_policy::server_policy`]). `"deny_all"`
    /// keeps the Rust server's fail-closed defaults.
    pub(crate) fn apply<T: TransportPort + 'static>(
        &self,
        builder: ServerBuilder<T>,
        audit_allow_all: bool,
    ) -> ServerBuilder<T> {
        let Budgets {
            request_admission_policy,
            read_property_multiple_budget,
            get_alarm_summary_budget,
            get_enrollment_summary_budget,
            atomic_read_file_budget,
            atomic_write_file_budget,
            read_range_budget,
            get_event_information_budget,
        } = self.budgets;
        let mut builder = builder
            .mutation_policy(self.mutation.mode)
            .request_admission_policy(request_admission_policy)
            .read_property_multiple_budget(read_property_multiple_budget)
            .get_alarm_summary_budget(get_alarm_summary_budget)
            .get_enrollment_summary_budget(get_enrollment_summary_budget)
            .atomic_read_file_budget(atomic_read_file_budget)
            .atomic_write_file_budget(atomic_write_file_budget)
            .read_range_budget(read_range_budget)
            .get_event_information_budget(get_event_information_budget)
            .cov_policy(self.cov_policy.clone())
            .time_sync_policy(self.time_sync_policy.clone())
            .clock_zone(self.clock_zone)
            .clock_zone_writable(self.clock_zone_writable);
        let sc_port = self.sc_port.policy();
        if let Some(policy) =
            crate::mutation_policy::server_policy(audit_allow_all, &self.mutation, sc_port)
        {
            builder = builder.policy(policy);
        }
        if let Some(storage) = self.sc_port.storage() {
            builder = builder.sc_port_persistence(storage.clone());
        }
        if let Some(password) = &self.dcc_password {
            builder = builder.dcc_password(password.clone());
        }
        builder = builder
            .dcc_policy(self.dcc_policy)
            .dcc_source_restriction(self.dcc_source_restriction.clone())
            .dcc_disable_rate_limit(self.dcc_disable_rate_limit)
            .password_throttle(self.password_throttle);
        if let Some(password) = &self.reinit_password {
            builder = builder.reinit_password(password.clone());
        }
        // With a handler, a BBMD port's written rows become writable and
        // ACTIVATE_CHANGES or WARMSTART activates them (#1578).
        if let Some(reinitialize) = &self.reinitialize {
            builder = builder.on_reinitialize(reinitialize.handler());
        }
        builder
    }
}
