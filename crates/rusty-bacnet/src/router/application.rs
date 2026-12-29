//! A client or a node on the router's own application port (#2071, #3191).
//!
//! The router's `application=` keyword, a bool, says at construction
//! whether it has one. Each start then makes a fresh port and parks it in
//! the session, and the one stack on it, a `BACnetClient` built with
//! `router=` or a `BACnetNode.router(...)`, takes it when it starts. A port
//! goes once per router start: stopping the router ends it, and a restarted
//! router makes another.

use super::lifecycle::Lifecycle;
use super::session::NativeSession;
use bacnet_network::router::{BACnetRouter, RouterApplicationPort, StartedRouter};
use bacnet_types::sync::MutexExt;
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use std::sync::Mutex;

/// The port one router start made, until a stack takes it. A leaf lock,
/// never held across an await.
#[derive(Default)]
pub(super) struct Slot(Mutex<Option<RouterApplicationPort>>);

impl Slot {
    /// The router of `started`, its application port parked when it has an
    /// `application`. Without one the router only forwards, and drops what
    /// it would deliver to itself.
    pub(super) fn park(application: bool, started: StartedRouter) -> (BACnetRouter, Self) {
        if !application {
            drop(started.apdus);
            return (started.router, Self::default());
        }
        let (router, port, _controls) = started.into_application_port();
        (router, Self(Mutex::new(Some(port))))
    }

    /// Take the port, once.
    fn take(&self) -> Option<RouterApplicationPort> {
        self.0.locked().take()
    }
}

/// What a client or a node on the router keeps: the router's lifecycle, not
/// the Python object, so the stack never keeps a dropped router alive.
#[derive(Clone)]
pub(crate) struct RouterApplication {
    owner: Lifecycle<NativeSession>,
}

impl RouterApplication {
    /// Take the port from the running router.
    ///
    /// Raises `BacnetStateError` when the router isn't running, or is
    /// closing, with the state [`Lifecycle::inspect`] found (#2819), and
    /// `RuntimeError` when this router start's port is already taken.
    pub(crate) async fn take(&self) -> PyResult<RouterApplicationPort> {
        match self.owner.inspect(|session| session.slot.take()).await {
            Err(state) => Err(crate::errors::lifecycle_error(
                state,
                "router not started or already closing: start the router before the client or \
                 the node on it",
            )),
            // One holder per router start: a cap reached, not a state.
            Ok(None) => Err(PyRuntimeError::new_err(
                "this router start's application port is already taken: one client or one node \
                 runs on it per router start, so restart the router, with close() and start(), \
                 before another start on it",
            )),
            Ok(Some(port)) => Ok(port),
        }
    }
}

impl super::PyBACnetRouter {
    /// The handle `stack`, "client" or "node", keeps to the router's
    /// application port, checked at the stack's construction: the router
    /// must have one.
    pub(crate) fn application_for(&self, stack: &str) -> PyResult<RouterApplication> {
        if !self.application {
            return Err(PyValueError::new_err(format!(
                "a {stack} on the router needs BACnetRouter(..., application=True); this \
                 router has no application"
            )));
        }
        Ok(RouterApplication {
            owner: self.lifecycle.clone(),
        })
    }
}

/// The `router=` keyword of `BACnetClient`: given exactly when
/// `transport='router'`. `ValueError` before any I/O otherwise.
pub(crate) fn client_router(
    transport: &str,
    router: Option<PyRef<'_, super::PyBACnetRouter>>,
) -> PyResult<Option<RouterApplication>> {
    match (transport, router) {
        ("router", None) => Err(PyValueError::new_err(
            "transport='router' needs router=BACnetRouter(...)",
        )),
        ("router", Some(router)) => router.application_for("client").map(Some),
        (_, Some(_)) => Err(PyValueError::new_err(
            "router applies only to transport='router'",
        )),
        (_, None) => Ok(None),
    }
}

#[cfg(test)]
#[path = "application_tests.rs"]
mod tests;
