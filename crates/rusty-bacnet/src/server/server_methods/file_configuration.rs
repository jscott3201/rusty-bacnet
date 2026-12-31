use super::super::*;

use bacnet_objects::file::FileConfiguration;
use bacnet_types::enums::{FileAccessMethod, ObjectType};
use bacnet_types::primitives::ObjectIdentifier;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::types::{PyBytes, PyList};

const INVALID_ACCESS_METHOD: &str = "access_method must be 'stream' or 'record'";
const STARTED_CONFIGURATION: &str =
    "cannot configure files after start() — server is already running";

fn parse_access_method(access_method: &str) -> PyResult<FileAccessMethod> {
    match access_method {
        "stream" => Ok(FileAccessMethod::STREAM_ACCESS),
        "record" => Ok(FileAccessMethod::RECORD_ACCESS),
        _ => Err(PyValueError::new_err(INVALID_ACCESS_METHOD)),
    }
}

fn file_oid(instance: u32) -> PyResult<ObjectIdentifier> {
    ObjectIdentifier::new(ObjectType::FILE, instance).map_err(to_py_err)
}

fn missing_file(instance: u32) -> PyErr {
    PyValueError::new_err(format!("no pending File object with instance {instance}"))
}

fn missing_configuration(instance: u32) -> PyErr {
    PyTypeError::new_err(format!(
        "pending File object with instance {instance} does not support built-in File configuration"
    ))
}

impl BACnetServer {
    fn with_pending_file_configuration<R>(
        &self,
        instance: u32,
        operation: impl FnOnce(&dyn FileConfiguration) -> PyResult<R>,
    ) -> PyResult<R> {
        let oid = file_oid(instance)?;
        let guard = self.lock_pending();
        self.check_start_not_in_flight()?;
        if self.started.load(Ordering::Acquire) {
            return Err(already_started(STARTED_CONFIGURATION));
        }
        let object = guard
            .iter()
            .find(|object| object.object_identifier() == oid)
            .ok_or_else(|| missing_file(instance))?;
        let configuration = object
            .file_configuration()
            .ok_or_else(|| missing_configuration(instance))?;
        operation(configuration)
    }

    fn with_pending_file_configuration_mut<R>(
        &self,
        instance: u32,
        operation: impl FnOnce(&mut dyn FileConfiguration) -> PyResult<R>,
    ) -> PyResult<R> {
        let oid = file_oid(instance)?;
        let mut guard = self.lock_pending();
        self.check_start_not_in_flight()?;
        if self.started.load(Ordering::Acquire) {
            return Err(already_started(STARTED_CONFIGURATION));
        }
        let object = guard
            .iter_mut()
            .find(|object| object.object_identifier() == oid)
            .ok_or_else(|| missing_file(instance))?;
        let configuration = object
            .file_configuration_mut()
            .ok_or_else(|| missing_configuration(instance))?;
        operation(configuration)
    }
}

#[pymethods]
impl BACnetServer {
    /// Select a pending built-in File's access method before start().
    ///
    /// Choose the access method before loading the corresponding payload;
    /// changing it does not convert stream data to records or vice versa.
    #[pyo3(signature = (instance, access_method))]
    fn set_file_access_method(&self, instance: u32, access_method: &str) -> PyResult<()> {
        let access_method = parse_access_method(access_method)?;
        self.with_pending_file_configuration_mut(instance, |configuration| {
            configuration.set_access_method(access_method);
            Ok(())
        })
    }

    /// Copy bytes into a pending stream-access built-in File before start().
    #[pyo3(signature = (instance, data))]
    fn set_file_data(&self, instance: u32, data: &Bound<'_, PyBytes>) -> PyResult<()> {
        let data = data.as_bytes().to_vec();
        self.with_pending_file_configuration_mut(instance, |configuration| {
            configuration.set_stream_data(data).map_err(to_py_err)
        })
    }

    /// Return a fresh bytes copy from a pending stream-access File before start().
    #[pyo3(signature = (instance))]
    fn get_file_data<'py>(&self, py: Python<'py>, instance: u32) -> PyResult<Bound<'py, PyBytes>> {
        let data = self.with_pending_file_configuration(instance, |configuration| {
            configuration
                .stream_data()
                .map(|data| data.to_vec())
                .map_err(to_py_err)
        })?;
        Ok(PyBytes::new(py, &data))
    }

    /// Copy a list of bytes records into a pending record-access File before start().
    #[pyo3(signature = (instance, records))]
    fn set_file_records(&self, instance: u32, records: &Bound<'_, PyList>) -> PyResult<()> {
        let records = records
            .iter()
            .map(|record| {
                record
                    .cast::<PyBytes>()
                    .map(|record| record.as_bytes().to_vec())
                    .map_err(Into::into)
            })
            .collect::<PyResult<Vec<_>>>()?;
        self.with_pending_file_configuration_mut(instance, |configuration| {
            configuration.set_record_data(records).map_err(to_py_err)
        })
    }

    /// Return a fresh list with fresh bytes values from a pending record File before start().
    #[pyo3(signature = (instance))]
    fn get_file_records<'py>(
        &self,
        py: Python<'py>,
        instance: u32,
    ) -> PyResult<Bound<'py, PyList>> {
        let records = self.with_pending_file_configuration(instance, |configuration| {
            configuration
                .record_data()
                .map(|records| records.to_vec())
                .map_err(to_py_err)
        })?;
        let result = PyList::empty(py);
        for record in records {
            result.append(PyBytes::new(py, &record))?;
        }
        Ok(result)
    }

    /// Set and return a pending File's effective octet growth cap before start().
    ///
    /// The cap is clamped by FileObject and does not truncate preloaded content.
    #[pyo3(signature = (instance, max_octets))]
    fn set_max_file_size(&self, instance: u32, max_octets: u64) -> PyResult<u64> {
        self.with_pending_file_configuration_mut(instance, |configuration| {
            Ok(configuration.set_max_file_size(max_octets))
        })
    }

    /// Set and return a pending File's effective record growth cap before start().
    ///
    /// The cap is clamped by FileObject and does not truncate preloaded records.
    #[pyo3(signature = (instance, max_records))]
    fn set_max_record_count(&self, instance: u32, max_records: u64) -> PyResult<u64> {
        self.with_pending_file_configuration_mut(instance, |configuration| {
            Ok(configuration.set_max_record_count(max_records))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bacnet_objects::binary::BinaryValueObject;
    use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier};
    use bacnet_types::error::Error;
    use pyo3::exceptions::PyRuntimeError;
    use std::borrow::Cow;

    fn test_server() -> BACnetServer {
        Python::initialize();
        let link = Python::attach(|py| {
            let any = "0.0.0.0";
            crate::node::links::bip_link(py, any, 0, any, false, false, None, None, None).unwrap()
        });
        let mut server = BACnetServer::unconfigured(crate::server::ServerHost::own(), link, 1);
        server.device_name = "Test Device".into();
        server
    }

    fn file(instance: u32, name: &str, data: &[u8]) -> FileObject {
        let mut file = FileObject::new(instance, name, "application/octet-stream").unwrap();
        file.set_data(data.to_vec());
        file
    }

    fn py_message(py: Python<'_>, error: &PyErr) -> String {
        error
            .value(py)
            .str()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    struct NoConfigurationFile;

    impl BACnetObject for NoConfigurationFile {
        fn object_identifier(&self) -> ObjectIdentifier {
            ObjectIdentifier::new(ObjectType::FILE, 7).unwrap()
        }

        fn object_name(&self) -> &str {
            "NO-CONFIGURATION"
        }

        fn read_property(
            &self,
            _property: PropertyIdentifier,
            _array_index: Option<u32>,
        ) -> Result<PropertyValue, Error> {
            Err(Error::unsupported("not used by this test"))
        }

        fn write_property(
            &mut self,
            _property: PropertyIdentifier,
            _array_index: Option<u32>,
            _value: PropertyValue,
            _priority: Option<u8>,
        ) -> Result<(), Error> {
            Err(Error::unsupported("not used by this test"))
        }

        fn property_metadata(
            &self,
        ) -> Cow<'_, [bacnet_objects::property_metadata::PropertyMetadata]> {
            use bacnet_objects::property_metadata::{
                PropertyConformance as C, PropertyMetadata as M, PropertyWriteCapability as W,
            };
            const ROWS: &[M] = &[
                M::new(
                    PropertyIdentifier::OBJECT_IDENTIFIER,
                    C::RequiredRead,
                    None,
                    W::ReadOnly,
                ),
                M::new(
                    PropertyIdentifier::OBJECT_NAME,
                    C::RequiredRead,
                    None,
                    W::ReadOnly,
                ),
                M::new(
                    PropertyIdentifier::OBJECT_TYPE,
                    C::RequiredRead,
                    None,
                    W::ReadOnly,
                ),
                M::new(
                    PropertyIdentifier::PROPERTY_LIST,
                    C::RequiredRead,
                    None,
                    W::ReadOnly,
                ),
            ];
            Cow::Borrowed(ROWS)
        }
    }

    #[test]
    fn pending_lookup_uses_file_identity() {
        Python::initialize();
        let server = test_server();
        server
            .push_pending(Box::new(file(4, "FIRST", b"first")))
            .unwrap();
        server
            .push_pending(Box::new(BinaryValueObject::new(4, "NON-FILE").unwrap()))
            .unwrap();
        server
            .push_pending(Box::new(file(5, "SECOND", b"second")))
            .unwrap();

        Python::attach(|py| {
            server
                .set_file_data(4, &PyBytes::new(py, b"effective"))
                .unwrap();
        });

        let guard = server.lock_pending();
        assert_eq!(
            guard[0]
                .file_configuration()
                .unwrap()
                .stream_data()
                .unwrap(),
            b"effective"
        );
        assert_eq!(
            guard[2]
                .file_configuration()
                .unwrap()
                .stream_data()
                .unwrap(),
            b"second"
        );
    }

    /// A panic under the pending-objects lock leaves configuration working:
    /// the lock is taken as the panic left it, where it once raised
    /// `RuntimeError` "lock poisoned" (#2559).
    #[test]
    fn a_poisoned_pending_lock_still_configures_files() {
        Python::initialize();
        let server = test_server();
        server
            .push_pending(Box::new(file(9, "FILE", b"kept")))
            .unwrap();
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = server.pending_objects.lock();
            panic!("poison the pending objects");
        }));
        assert!(unwound.is_err());
        assert!(server.pending_objects.is_poisoned());
        Python::attach(|py| {
            server
                .set_file_data(9, &PyBytes::new(py, b"changed"))
                .unwrap();
            assert_eq!(server.get_file_data(py, 9).unwrap().as_bytes(), b"changed");
        });
        server
            .push_pending(Box::new(file(10, "SECOND", b"two")))
            .unwrap();
        assert_eq!(server.lock_pending().len(), 2);
    }

    #[test]
    fn missing_wrong_capability_invalid_method_and_mode_errors_are_atomic() {
        Python::initialize();
        let server = test_server();
        server
            .push_pending(Box::new(BinaryValueObject::new(5, "NON-FILE").unwrap()))
            .unwrap();
        server
            .push_pending(Box::new(file(6, "FILE", b"kept")))
            .unwrap();
        server.push_pending(Box::new(NoConfigurationFile)).unwrap();

        Python::attach(|py| {
            let missing = server.get_file_data(py, 5).unwrap_err();
            assert!(missing.is_instance_of::<PyValueError>(py));
            assert_eq!(
                py_message(py, &missing),
                "no pending File object with instance 5"
            );

            let wrong_capability = server.get_file_data(py, 7).unwrap_err();
            assert!(wrong_capability.is_instance_of::<PyTypeError>(py));

            let invalid = server.set_file_access_method(6, "STREAM").unwrap_err();
            assert!(invalid.is_instance_of::<PyValueError>(py));
            assert_eq!(py_message(py, &invalid), INVALID_ACCESS_METHOD);
            assert_eq!(server.get_file_data(py, 6).unwrap().as_bytes(), b"kept");

            server.set_file_access_method(6, "record").unwrap();
            let records = PyList::new(py, [PyBytes::new(py, b"one")]).unwrap();
            server.set_file_records(6, &records).unwrap();
            let mismatch = server
                .set_file_data(6, &PyBytes::new(py, b"changed"))
                .unwrap_err();
            assert!(mismatch.is_instance_of::<crate::errors::BacnetProtocolError>(py));
            assert_eq!(
                mismatch
                    .value(py)
                    .getattr("error_class")
                    .unwrap()
                    .extract::<u32>()
                    .unwrap(),
                u32::from(ErrorClass::SERVICES.to_raw())
            );
            assert_eq!(
                mismatch
                    .value(py)
                    .getattr("error_code")
                    .unwrap()
                    .extract::<u32>()
                    .unwrap(),
                u32::from(ErrorCode::INVALID_FILE_ACCESS_METHOD.to_raw())
            );
            assert_eq!(
                server
                    .get_file_records(py, 6)
                    .unwrap()
                    .get_item(0)
                    .unwrap()
                    .cast::<PyBytes>()
                    .unwrap()
                    .as_bytes(),
                b"one"
            );
        });
    }

    #[test]
    fn started_and_drained_states_reject_without_mutation() {
        Python::initialize();
        let started = test_server();
        started
            .push_pending(Box::new(file(8, "STARTED", b"kept")))
            .unwrap();
        started.started.store(true, Ordering::Release);
        Python::attach(|py| {
            let error = started
                .set_file_data(8, &PyBytes::new(py, b"changed"))
                .unwrap_err();
            // A lifecycle refusal (#2819): BacnetStateError, still a
            // RuntimeError, with its text unchanged.
            assert!(error.is_instance_of::<PyRuntimeError>(py));
            assert!(error.is_instance_of::<crate::errors::BacnetError>(py));
            let state: String = error.value(py).getattr("state").unwrap().extract().unwrap();
            assert_eq!(state, "already_started");
            assert_eq!(py_message(py, &error), STARTED_CONFIGURATION);
        });
        assert_eq!(
            started.lock_pending()[0]
                .file_configuration()
                .unwrap()
                .stream_data()
                .unwrap(),
            b"kept"
        );

        let drained = test_server();
        drained
            .push_pending(Box::new(file(9, "DRAINED", b"gone")))
            .unwrap();
        drained.lock_pending().drain(..);
        Python::attach(|py| {
            let error = drained.get_file_data(py, 9).unwrap_err();
            assert!(error.is_instance_of::<PyValueError>(py));
            assert_eq!(
                py_message(py, &error),
                "no pending File object with instance 9"
            );
        });
    }

    #[test]
    fn cap_methods_return_the_file_objects_effective_values() {
        let server = test_server();
        server
            .push_pending(Box::new(file(10, "CAPPED", b"preloaded")))
            .unwrap();
        assert_eq!(
            server.set_max_file_size(10, u64::MAX).unwrap(),
            i32::MAX as u64
        );
        assert_eq!(
            server.set_max_record_count(10, u64::MAX).unwrap(),
            bacnet_objects::file::DEFAULT_MAX_RECORD_COUNT
        );
        assert_eq!(server.set_max_file_size(10, 2).unwrap(), 2);
        assert_eq!(
            server
                .with_pending_file_configuration(10, |configuration| {
                    Ok(configuration.stream_data().unwrap().to_vec())
                })
                .unwrap(),
            b"preloaded"
        );
    }
}
