//! A BACnet/SC port step's faults as Python exceptions, and the steps'
//! arguments and verdict (#2852). The steps themselves run over the wire in
//! the Python suite (`tests/test_sc_port_steps.py`).

use std::time::Duration;

use bacnet_ops::sc_port::{CertificateSlot, ScPortFault};
use bacnet_ops::target::AddressStyle;
use bacnet_ops::{DeviceAddress, OpsError};
use bacnet_types::constructed::BACnetHealth;
use bacnet_types::enums::{
    AbortReason, ErrorClass, ErrorCode, NetworkType, ObjectType, PropertyIdentifier,
};
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::types::{PyBytes, PyString};

use super::*;
use crate::errors::{BacnetAbortError, BacnetProtocolError, BacnetTimeoutError};
use crate::high_level::sc_port_steps::{PyScPortVerdict, pem_arg, slot_arg};

fn vmac(last: u8) -> DeviceAddress {
    DeviceAddress::local(&[2, 0, 0, 0, 0, last]).unwrap()
}

fn file() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::FILE, 4194299).unwrap()
}

fn port() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1).unwrap()
}

/// `fault` on a BACnet/SC client, its addresses as VMACs.
fn raised(fault: ScPortFault) -> PyErr {
    fault_err(fault, AddressStyle::Hex)
}

fn timed_out() -> Box<OpsError> {
    Box::new(OpsError::Unreachable {
        device: vmac(6),
        source: Error::Timeout(Duration::from_secs(1)),
    })
}

fn aborted() -> Box<OpsError> {
    Box::new(OpsError::Refused {
        device: vmac(6),
        error: RemoteError::Abort {
            reason: AbortReason::OUT_OF_RESOURCES,
        },
        detail: None,
    })
}

fn denied() -> Box<OpsError> {
    Box::new(OpsError::Refused {
        device: vmac(6),
        error: RemoteError::Error {
            class: ErrorClass::SECURITY,
            code: ErrorCode::WRITE_ACCESS_DENIED,
        },
        detail: None,
    })
}

fn attribute<'py, T: FromPyObjectOwned<'py>>(py: Python<'py>, error: &PyErr, name: &str) -> T {
    let value = error.value(py).getattr(name).unwrap();
    value.extract().map_err(Into::<PyErr>::into).unwrap()
}

/// Every fault raises its own class, a BacnetScPortError and a
/// BacnetError, and none a BacnetTimeoutError however its request ended:
/// a retry on timeouts must not take a stage that may have emptied a File
/// for one that did nothing.
#[test]
fn each_fault_raises_its_own_class() {
    Python::initialize();
    Python::attach(|py| {
        let faults: [(ScPortFault, Bound<'_, pyo3::types::PyType>); 8] = [
            (
                ScPortFault::NotScPort {
                    port: port(),
                    network_type: Some(NetworkType::IPV4),
                },
                py.get_type::<BacnetNotScPortError>(),
            ),
            (
                ScPortFault::NoCertificateFiles {
                    port: port(),
                    property: PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE,
                },
                py.get_type::<BacnetNoCertificateFilesError>(),
            ),
            (
                ScPortFault::OtherDevice {
                    read_at: vmac(6),
                    sends_to: vmac(7),
                },
                py.get_type::<BacnetOtherDeviceError>(),
            ),
            (
                ScPortFault::Unsendable {
                    slot: CertificateSlot::Operational,
                    file: file(),
                    source: timed_out(),
                },
                py.get_type::<BacnetCertificateUnsendableError>(),
            ),
            (
                ScPortFault::Emptied {
                    slot: CertificateSlot::Operational,
                    file: file(),
                    source: denied(),
                },
                py.get_type::<BacnetFileEmptiedError>(),
            ),
            (
                ScPortFault::MayBeEmpty {
                    slot: CertificateSlot::Operational,
                    file: file(),
                    emptied: false,
                    source: timed_out(),
                },
                py.get_type::<BacnetFileMayBeEmptyError>(),
            ),
            (
                ScPortFault::VerdictUnread {
                    port: port(),
                    source: timed_out(),
                },
                py.get_type::<BacnetVerdictUnreadError>(),
            ),
            (
                ScPortFault::MayBeEmpty {
                    slot: CertificateSlot::SecondIssuer,
                    file: file(),
                    emptied: true,
                    source: aborted(),
                },
                py.get_type::<BacnetFileMayBeEmptyError>(),
            ),
        ];
        let all = py.get_type::<BacnetScPortError>();
        for (fault, class) in faults {
            let shown = fault.to_string();
            let error = raised(fault);
            let value = error.value(py);
            assert!(value.is_exact_instance(&class), "{shown}: {error}");
            assert!(value.is_instance(&all).unwrap(), "{shown}");
            assert!(error.is_instance_of::<crate::errors::BacnetError>(py));
            assert!(!error.is_instance_of::<BacnetTimeoutError>(py), "{shown}");
        }
        // Through `ops_err` too, ahead of its timeout rule.
        let through = ops_err(
            OpsError::ScPort(ScPortFault::MayBeEmpty {
                slot: CertificateSlot::Operational,
                file: file(),
                emptied: true,
                source: timed_out(),
            }),
            AddressStyle::Hex,
        );
        assert!(
            through.is_instance_of::<BacnetFileMayBeEmptyError>(py),
            "{through}"
        );
    });
}

/// The faults `fault_err` gives a class of their own, which are every
/// `ScPortFault` variant today. The enum is `#[non_exhaustive]` and ops has
/// no list of its variants, so its source is read: a variant added there
/// fails this test, and until it is mapped it raises the base
/// BacnetScPortError.
#[test]
fn the_faults_known_today_are_all_mapped() {
    const KNOWN: [&str; 8] = [
        "NotScPort",
        "NoCertificateFiles",
        "NotACertificate",
        "OtherDevice",
        "Unsendable",
        "Emptied",
        "MayBeEmpty",
        "VerdictUnread",
    ];
    let source = include_str!("../../../bacnet-ops/src/sc_port.rs");
    let (_, body) = source
        .split_once("pub enum ScPortFault {\n")
        .expect("ScPortFault in bacnet-ops/src/sc_port.rs");
    let (body, _) = body.split_once("\n}\n").unwrap();
    let variants: Vec<&str> = body
        .lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter(|line| line.starts_with(|c: char| c.is_ascii_uppercase()))
        .map(|line| {
            line.split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap()
        })
        .collect();
    assert_eq!(
        variants, KNOWN,
        "ScPortFault changed: give a new fault its class in `fault_err`"
    );
}

/// The facts each fault carries, as attributes: a write that may have
/// emptied the File says whether File_Size 0 was confirmed, and the
/// request's own exception is the `__cause__`. An Abort is never the
/// device's answer: it stays a BacnetAbortError under a
/// BacnetFileMayBeEmptyError.
#[test]
fn a_fault_keeps_its_facts() {
    Python::initialize();
    Python::attach(|py| {
        let cause = |error: &PyErr| error.cause(py).expect("a cause");
        for (emptied, source) in [(false, timed_out()), (true, aborted())] {
            let error = raised(ScPortFault::MayBeEmpty {
                slot: CertificateSlot::FirstIssuer,
                file: file(),
                emptied,
                source,
            });
            assert_eq!(attribute::<bool>(py, &error, "emptied"), emptied);
            assert_eq!(attribute::<String>(py, &error, "slot"), "issuer-1");
            let named: crate::types::PyObjectIdentifier = attribute(py, &error, "file");
            assert_eq!(named.to_rust(), file());
            let cause = cause(&error);
            if emptied {
                assert!(cause.is_instance_of::<BacnetAbortError>(py), "{cause}");
            } else {
                assert!(cause.is_instance_of::<BacnetTimeoutError>(py), "{cause}");
            }
        }
        let emptied = raised(ScPortFault::Emptied {
            slot: CertificateSlot::Operational,
            file: file(),
            source: denied(),
        });
        assert!(cause(&emptied).is_instance_of::<BacnetProtocolError>(py));
        assert!(emptied.value(py).getattr("emptied").is_err());
        let unsendable = raised(ScPortFault::Unsendable {
            slot: CertificateSlot::Operational,
            file: file(),
            source: Box::new(OpsError::Client(Error::Segmentation(
                bacnet_types::error::SegmentationError::TooManySegments { segments: 300 },
            ))),
        });
        assert!(unsendable.to_string().contains("not sent"), "{unsendable}");
        assert_eq!(attribute::<String>(py, &unsendable, "slot"), "operational");

        let other = raised(ScPortFault::OtherDevice {
            read_at: vmac(6),
            sends_to: vmac(7),
        });
        assert_eq!(
            attribute::<String>(py, &other, "read_at"),
            "02:00:00:00:00:06"
        );
        assert_eq!(
            attribute::<String>(py, &other, "sends_to"),
            "02:00:00:00:00:07"
        );
        assert!(other.value(py).getattr("__cause__").unwrap().is_none());
        assert!(
            other.to_string().contains("not sent")
                && other.to_string().contains("02:00:00:00:00:07"),
            "{other}"
        );

        let unread = raised(ScPortFault::VerdictUnread {
            port: port(),
            source: timed_out(),
        });
        let named: crate::types::PyObjectIdentifier = attribute(py, &unread, "port");
        assert_eq!(named.to_rust(), port());
        assert!(cause(&unread).is_instance_of::<BacnetTimeoutError>(py));

        let not_sc = raised(ScPortFault::NotScPort {
            port: port(),
            network_type: Some(NetworkType::IPV4),
        });
        assert_eq!(attribute::<String>(py, &not_sc, "network_type"), "ipv4");
        let not_a_port = raised(ScPortFault::NotScPort {
            port: file(),
            network_type: None,
        });
        assert!(
            not_a_port
                .value(py)
                .getattr("network_type")
                .unwrap()
                .is_none()
        );

        let no_files = raised(ScPortFault::NoCertificateFiles {
            port: port(),
            property: PropertyIdentifier::ISSUER_CERTIFICATE_FILES,
        });
        let property: crate::types::PyPropertyIdentifier = attribute(py, &no_files, "property_id");
        assert_eq!(property.inner, PropertyIdentifier::ISSUER_CERTIFICATE_FILES);

        // A certificate the slot doesn't take is a bad argument.
        let refused =
            bacnet_ops::sc_port::check_certificate(CertificateSlot::Operational, b"x").unwrap_err();
        let refused = raised(refused);
        assert!(refused.is_instance_of::<PyValueError>(py), "{refused}");
    });
}

/// The classes carry their attributes as None, so a caller reads them on
/// any instance.
#[test]
fn the_classes_name_their_attributes() {
    Python::initialize();
    Python::attach(|py| {
        let module = pyo3::types::PyModule::new(py, "sc_port_errors").unwrap();
        register(&module).unwrap();
        for (name, attributes) in ATTRIBUTES {
            let class = module.getattr(name).unwrap();
            for attribute in attributes {
                assert!(
                    class.getattr(*attribute).unwrap().is_none(),
                    "{name}.{attribute}"
                );
            }
        }
        let refused = port_refused("no".into(), 1, "nothing_waits");
        assert!(refused.is_instance_of::<BacnetScPortRefusedError>(py));
        assert_eq!(attribute::<u32>(py, &refused, "instance"), 1);
        assert_eq!(attribute::<String>(py, &refused, "reason"), "nothing_waits");
    });
}

/// A slot is one of its three names, a PEM bytes or str.
#[test]
fn a_slot_is_named_and_a_pem_is_text() {
    Python::initialize();
    Python::attach(|py| {
        for slot in CertificateSlot::ALL {
            let name = PyString::new(py, slot.name());
            assert_eq!(slot_arg(name.as_any()).unwrap(), slot);
        }
        for bad in ["Operational", "issuer-3", "issuer_1", ""] {
            let error = slot_arg(PyString::new(py, bad).as_any()).unwrap_err();
            assert!(error.is_instance_of::<PyValueError>(py), "{bad}: {error}");
        }
        let error = slot_arg(1u8.into_pyobject(py).unwrap().as_any()).unwrap_err();
        assert!(error.is_instance_of::<PyTypeError>(py), "{error}");

        let pem = b"-----BEGIN CERTIFICATE-----\n";
        assert_eq!(pem_arg(PyBytes::new(py, pem).as_any()).unwrap(), pem);
        let text = std::str::from_utf8(pem).unwrap();
        assert_eq!(pem_arg(PyString::new(py, text).as_any()).unwrap(), pem);
        let error = pem_arg(py.None().bind(py)).unwrap_err();
        assert!(error.is_instance_of::<PyTypeError>(py), "{error}");
    });
}

/// A verdict reads as words, the same rule deciding what passed whether
/// the octets came over the wire or the application's own port judged.
#[test]
fn a_verdict_reads_as_words() {
    Python::initialize();
    Python::attach(|py| {
        let health = |class, code| BACnetHealth {
            timestamp: (
                Date {
                    year: 126,
                    month: 12,
                    day: 17,
                    day_of_week: 4,
                },
                Time {
                    hour: 9,
                    minute: 30,
                    second: 0,
                    hundredths: 0,
                },
            ),
            result: (class, code),
            property: None,
            details: None,
        };
        let passed =
            PyScPortVerdict::of_health(&health(ErrorClass::OBJECT, ErrorCode::SUCCESS)).unwrap();
        let passed = Bound::new(py, passed).unwrap();
        assert!(passed.getattr("passed").unwrap().extract::<bool>().unwrap());
        assert!(passed.str().unwrap().to_string().starts_with("passed"));
        assert!(passed.getattr("octets").unwrap().is_none());
        let failed = PyScPortVerdict::of_health(&health(
            ErrorClass::PROPERTY,
            ErrorCode::INVALID_CONFIGURATION_DATA,
        ))
        .unwrap();
        let failed = Bound::new(py, failed).unwrap();
        assert!(!failed.getattr("passed").unwrap().extract::<bool>().unwrap());
        let text = failed.str().unwrap().to_string();
        assert!(text.starts_with("failed") && text.contains("invalid-configuration-data"));
        let health = failed.getattr("health").unwrap();
        assert!(!health.is_none());
        assert!(
            failed
                .repr()
                .unwrap()
                .to_string()
                .starts_with("ScPortVerdict('failed")
        );
    });
}
