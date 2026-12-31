//! BBMD management by hand (Annex J, #1841): read and write a BBMD's
//! tables, delete a foreign device's entry, and register once as a foreign
//! device. Each sends one BVLC request to `address` and waits up to three
//! seconds for its answer; a failure raises what
//! [`crate::errors::bvlc_exchange_err`] makes of it.

use std::future::Future;

use bacnet_transport::bip::{BvlcExchangeError, BvlcTableReader};
use bacnet_transport::port::TransportPort;
use bacnet_types::error::{Error, Lifecycle};

use super::super::*;
use crate::bip_options::{bdt_entry, bdt_row, bip_mac, fdt_rows, parse_address};
use crate::client::state::{Owner, not_started};
use crate::client::table_reads::{Table, TableKey};
use crate::errors::bvlc_exchange_err;

/// A table read's failure on `inner`. A node's `close()` stops the link
/// under a read, which then raises what a read after the close does (#2612),
/// `BacnetStateError` with `state` `"not_running"` (#2819): the B/IP
/// transport reports one refused before it went as not running, and one
/// whose wait the stop dropped after it went as cut off (#1833). A read
/// changes nothing at the BBMD, so neither has anything more to say. A
/// standalone client's stop waits for its reads, so none is cut off.
fn table_read_error(inner: &ClientInner, error: BvlcExchangeError) -> PyErr {
    match &error {
        BvlcExchangeError::Transport(
            Error::State(Lifecycle::NotRunning, _) | Error::RequestCutOff { .. },
        ) if inner.owner() == Owner::Node => not_started(inner),
        _ => bvlc_exchange_err(error),
    }
}

impl BACnetClient {
    /// Start the read of `key`'s table that `read` sends, as an asyncio
    /// future of what `rows` makes of its answer. A cancelled read gives its
    /// request up before the same read starts again (#2612); see
    /// [`table_reads`](crate::client::table_reads).
    fn read_table<'py, F, R, T>(
        &self,
        py: Python<'py>,
        key: TableKey,
        read: impl FnOnce(BvlcTableReader) -> F + Send + 'static,
        rows: impl FnOnce(R) -> PyResult<T> + Send + 'static,
    ) -> PyResult<Bound<'py, PyAny>>
    where
        F: Future<Output = Result<R, BvlcExchangeError>> + Send + 'static,
        R: Send + 'static,
        T: for<'p> IntoPyObject<'p> + Send + 'static,
    {
        let (id, give_up) = self.table_reads.begin(py)?;
        let inner = self.inner.clone();
        let reads = give_up.clone();
        let future = async move {
            let client = started(&inner).await?;
            let bip = client.transport().as_bip().map_err(to_py_err)?;
            let table = read(bip.bvlc_table_reader().with_give_up(&reads))
                .await
                .map_err(|error| table_read_error(&inner, error))?;
            rows(table)
        };
        let on_done = self.table_reads.on_done(key, id, give_up.clone());
        let future = crate::py_async::future_into_py_on_done(py, future, on_done)?;
        self.table_reads.started(key, id, &future, give_up);
        Ok(future)
    }
}

#[pymethods]
impl BACnetClient {
    /// Read the Broadcast Distribution Table of the BBMD at `address`, as
    /// `("ip:port", "mask")` rows.
    fn read_bdt<'py>(&self, py: Python<'py>, address: String) -> PyResult<Bound<'py, PyAny>> {
        let target = bip_mac(&address, "address")?;
        self.read_table(
            py,
            (Table::Bdt, target),
            move |reader| async move { reader.read_bdt(&target).await },
            |rows| Ok(rows.iter().map(bdt_row).collect::<Vec<_>>()),
        )
    }

    /// Ask the BBMD at `address` to take `entries` (rows as `Bbmd(bdt=)`
    /// takes them) as its Broadcast Distribution Table, the path for an
    /// older BBMD. A BBMD that follows the 2020 standard refuses:
    /// `BacnetBvlcNakError`, result code 0x0010; its Network Port takes a
    /// `PropertyValue.bdt(rows)` write instead (#2710).
    fn write_bdt<'py>(
        &self,
        py: Python<'py>,
        address: String,
        entries: Vec<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let target = bip_mac(&address, "address")?;
        let entries = entries
            .iter()
            .map(bdt_entry)
            .collect::<PyResult<Vec<_>>>()?;
        let inner = self.inner.clone();
        let future = async move {
            started(&inner)
                .await?
                .write_bdt(&target, &entries)
                .await
                .map_err(bvlc_exchange_err)
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// Read the Foreign Device Table of the BBMD at `address`: a dict per
    /// entry with `address` (`"ip:port"`), `ttl` and `seconds_remaining`.
    fn read_fdt<'py>(&self, py: Python<'py>, address: String) -> PyResult<Bound<'py, PyAny>> {
        let target = bip_mac(&address, "address")?;
        self.read_table(
            py,
            (Table::Fdt, target),
            move |reader| async move { reader.read_fdt(&target).await },
            |entries: Vec<_>| crate::py_async::attach(|py| fdt_rows(py, &entries)),
        )
    }

    /// Ask the BBMD at `address` to delete the Foreign Device Table entry
    /// of the foreign device at `entry` (`"ip:port"`). A refusal, such as
    /// no such entry or a sender the BBMD doesn't allow, raises
    /// `BacnetBvlcNakError`, result code 0x0050.
    fn delete_fdt_entry<'py>(
        &self,
        py: Python<'py>,
        address: String,
        entry: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let target = bip_mac(&address, "address")?;
        let entry = parse_address(&entry, "entry")?;
        let inner = self.inner.clone();
        let future = async move {
            started(&inner)
                .await?
                .delete_fdt_entry(&target, entry.ip().octets(), entry.port())
                .await
                .map_err(bvlc_exchange_err)
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// Register once as a foreign device with the BBMD at `address`, for
    /// `ttl` seconds. A refusal raises `BacnetBvlcNakError`, result code
    /// 0x0030. This doesn't renew or route broadcasts through the BBMD:
    /// `foreign_device=` does that.
    fn register_foreign_device_bvlc<'py>(
        &self,
        py: Python<'py>,
        address: String,
        ttl: u16,
    ) -> PyResult<Bound<'py, PyAny>> {
        let target = bip_mac(&address, "address")?;
        let inner = self.inner.clone();
        let future = async move {
            started(&inner)
                .await?
                .register_foreign_device_bvlc(&target, ttl)
                .await
                .map_err(bvlc_exchange_err)
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }
}
