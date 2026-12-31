//! `BACnetClient`'s constructors, one per link (#2930), written by one
//! macro over the link keywords [`link_keywords`] lists for the node, the
//! client and the server alike.

use pyo3::exceptions::PyTypeError;
use pyo3::types::PyTuple;

use super::super::*;
use crate::node::NodeLink;
use crate::node::keywords::ClientKeywords;
use crate::node::links::link_keywords::link_keywords;
use crate::node::links::{no_keywords, router_link, sc_only_link};

/// The client every constructor makes from its link, the device instance
/// whose VMAC it takes on B/IPv6, and the keywords every link shares.
fn construct(
    (link, device_instance): (NodeLink, Option<u32>),
    apdu_timeout_ms: u64,
    min_request_interval_ms: u64,
    keywords: ClientKeywords,
) -> PyResult<BACnetClient> {
    Ok(BACnetClient {
        inner: Arc::new(state::ClientState::default()),
        table_reads: Default::default(),
        transport_type: link.transport(),
        link: Some(link),
        device_instance,
        min_request_interval_ms: parse_min_request_interval_ms(min_request_interval_ms)?,
        apdu_timeout_ms: parse_apdu_timeout_ms(apdu_timeout_ms)?,
        write_policy: keywords.seat.write_policy,
        resolve_scope: keywords.seat.resolve_scope,
        watch_settings: keywords.seat.watch_settings.unwrap_or_default(),
        accept_complex_ack_for_simple_services: keywords.accept_complex_ack_for_simple_services,
    })
}

/// One `BACnetClient` constructor: `$method`, documented by `$doc`. It
/// takes the link's keywords `$lk`, which `$read` checks
/// ([`link_keywords`] gives both), the keywords `$xk` that only a client on
/// this link has, then those every link shares; `$link` makes [`construct`]'s
/// link of what `$read` returned and of the client's own keywords. A router
/// is no keyword but the first argument, `(name: type)`, which `$link` takes
/// first.
macro_rules! client_constructor {
    (
        ( $( $first:ident : $ft:ty )? )
        $method:ident,
        $doc:literal,
        { $( $xk:ident : $xt:ty $( = $xd:tt )? ),* $(,)? },
        $link:expr,
        $read:path { $( $lk:ident : $lt:ty $( = $ld:tt )? ),* $(,)? }
    ) => {
        #[pymethods]
        impl BACnetClient {
            #[doc = $doc]
            #[classmethod]
            #[pyo3(signature = (
                $( $first, )?
                *,
                $( $lk $( = $ld )?, )*
                $( $xk $( = $xd )?, )*
                apdu_timeout_ms=6000,
                min_request_interval_ms=0,
                write_policy=None,
                resolve_scope=None,
                accept_complex_ack_for_simple_services=false,
                watch_lifetime_ms=300000,
                watch_poll_interval_ms=10000,
                watch_subscribe=true
            ))]
            #[allow(clippy::too_many_arguments)]
            fn $method(
                _cls: &Bound<'_, pyo3::types::PyType>,
                py: Python<'_>,
                $( $first: $ft, )?
                $( $lk: $lt, )*
                $( $xk: $xt, )*
                apdu_timeout_ms: u64,
                min_request_interval_ms: u64,
                write_policy: Option<PyRef<'_, crate::high_level::PyWritePolicy>>,
                resolve_scope: Option<Bound<'_, PyAny>>,
                accept_complex_ack_for_simple_services: bool,
                #[pyo3(from_py_with = crate::high_level::watch_lifetime_ms_arg)]
                watch_lifetime_ms: u64,
                #[pyo3(from_py_with = crate::high_level::watch_poll_ms_arg)]
                watch_poll_interval_ms: u64,
                #[pyo3(from_py_with = crate::high_level::watch_subscribe_arg)]
                watch_subscribe: bool,
            ) -> PyResult<Self> {
                construct(
                    ($link)($( $first, )? $read(py, $( $lk ),*)?, $( $xk ),*)?,
                    apdu_timeout_ms,
                    min_request_interval_ms,
                    ClientKeywords::parse(
                        write_policy,
                        resolve_scope.as_ref(),
                        accept_complex_ack_for_simple_services,
                        (watch_lifetime_ms, watch_poll_interval_ms, watch_subscribe),
                    )?,
                )
            }
        }
    };
}

link_keywords!(
    bip,
    client_constructor! {
        () bip,
        "A client on one B/IP UDP socket. See the class docs for the keywords \
         every link shares.",
        {},
        |link| PyResult::Ok((link, None)),
    }
);

link_keywords!(
    ipv6,
    client_constructor! {
        () ipv6,
        "A client on one B/IPv6 UDP socket. `device_instance`, 0 to 4194303, \
         chooses the VMAC it sends from (Clause H.7.2) and nothing else: the \
         client serves no Device. Left out, the VMAC is random, and \
         `foreign_device` needs it. See the class docs for the keywords every \
         link shares.",
        { device_instance: Option<u32> = None },
        |link: crate::node::links::Ipv6Node, device_instance| {
            check_vmac_instance(device_instance, link.is_foreign_device())?;
            PyResult::Ok((NodeLink::Ipv6(link), device_instance))
        },
    }
);

link_keywords!(
    sc,
    client_constructor! {
        () sc,
        "A client on one BACnet/SC hub connection. See the class docs for the \
         keywords every link shares.",
        {},
        |settings| PyResult::Ok((sc_only_link(settings), None)),
    }
);

link_keywords!(
    mstp,
    client_constructor! {
        () mstp,
        "A client on one MS/TP serial port, as one master station. See the class \
         docs for the keywords every link shares.",
        {},
        |link| PyResult::Ok((link, None)),
    }
);

client_constructor! {
    (router: PyRef<'_, crate::router::PyBACnetRouter>) router,
    "A client on `router`, a `BACnetRouter` made with `application=True` \
     (#2071). The router starts first, and one node or client runs on it per \
     router start. See the class docs for the keywords every link shares.",
    {},
    |router: PyRef<'_, crate::router::PyBACnetRouter>, ()| {
        router_link(&router, "client").map(|link| (link, None))
    },
    no_keywords {}
}

#[pymethods]
impl BACnetClient {
    /// Refused: a client is made by its link's constructor,
    /// `BACnetClient.bip(...)`, `.ipv6(...)`, `.sc(...)`, `.mstp(...)` or
    /// `.router(...)`.
    #[new]
    #[pyo3(signature = (*_args, **_kwargs))]
    fn py_new(_args: &Bound<'_, PyTuple>, _kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        Err(PyTypeError::new_err(
            "BACnetClient is made by its link's constructor: BACnetClient.bip(...), \
             BACnetClient.ipv6(...), BACnetClient.sc(...), BACnetClient.mstp(...) or \
             BACnetClient.router(...)",
        ))
    }
}

/// Check the `device_instance` whose VMAC a B/IPv6 client takes (H.7.2):
/// one out of range is refused, and so is none for a foreign device.
fn check_vmac_instance(instance: Option<u32>, foreign_device: bool) -> PyResult<()> {
    match instance {
        Some(instance) => bacnet_transport::bip6::vmac_from_device_instance(instance)
            .map(drop)
            .map_err(|_| {
                PyValueError::new_err(format!(
                    "device_instance must be in 0..=4194303, not {instance}"
                ))
            }),
        // A random VMAC would need the BBMD's help to settle a
        // collision, which the transport doesn't do yet.
        None if foreign_device => Err(PyValueError::new_err(
            "foreign_device needs device_instance: a B/IPv6 foreign device uses its \
             instance's VMAC",
        )),
        None => Ok(()),
    }
}
