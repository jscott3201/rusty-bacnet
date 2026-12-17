//! The TUI's write worker reads which Files the device's BACnet/SC port
//! names once for its session (#3117), the device at revision 24: a
//! File_Size write to one previews as for a person only, at T3, and to a
//! File no port names at T3 as before. A reference the port changes
//! behind the TUI isn't seen until the TUI reinitializes the device (the
//! limit the design note gives); then the device is read again, and the
//! File it named before stays for a person only beside the new one. On
//! paused time.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use bacnet_objects::device_identity::build_database_with_extra;
use bacnet_objects::file::FileObject;
use bacnet_objects::property_metadata::{
    PropertyConformance, PropertyMetadata, PropertyWriteCapability,
};
use bacnet_objects::traits::BACnetObject;
use bacnet_ops::DeviceAddress;
use bacnet_tool::safety::certs::CERTIFICATE_FILE;
use bacnet_tool::safety::{Gate, Preview, Tier, WriteSpec};
use bacnet_types::enums::{
    ErrorClass, ErrorCode, NetworkType, ObjectType, PropertyIdentifier as P, ReinitializedState,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::protocol_revision::ProtocolRevision;

use super::device_mgmt::{DANGEROUS, PASSWORD};
use super::lab::lab_identity;
use super::site::{ClientLimits, Server, Site};
use super::writes::{LAB, LAB_MAC, arm, options};
use super::*;
use crate::tui::safety::audit::Secret;
use crate::tui::safety::manage::{Action, Request};
use crate::tui::safety::{SafetyCommand, SafetyEvent};

/// Network Port 2, a BACnet/SC port keeping its operational certificate
/// in the File `operational` holds and its issuers' in Files 6 and 7.
pub(super) struct ScPort {
    operational: Arc<AtomicU32>,
}

impl BACnetObject for ScPort {
    fn object_identifier(&self) -> ObjectIdentifier {
        ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap()
    }
    fn object_name(&self) -> &str {
        "SC port"
    }
    fn read_property(&self, property: P, index: Option<u32>) -> Result<PropertyValue, Error> {
        let file = |instance| {
            PropertyValue::ObjectIdentifier(
                ObjectIdentifier::new(ObjectType::FILE, instance).unwrap(),
            )
        };
        match (property, index) {
            (P::OBJECT_IDENTIFIER, None) => {
                Ok(PropertyValue::ObjectIdentifier(self.object_identifier()))
            }
            (P::OBJECT_NAME, None) => Ok(PropertyValue::CharacterString(self.object_name().into())),
            (P::OBJECT_TYPE, None) => {
                Ok(PropertyValue::Enumerated(ObjectType::NETWORK_PORT.to_raw()))
            }
            (P::NETWORK_TYPE, None) => Ok(PropertyValue::Enumerated(
                NetworkType::SECURE_CONNECT.to_raw(),
            )),
            (P::OPERATIONAL_CERTIFICATE_FILE, None) => {
                Ok(file(self.operational.load(Ordering::Relaxed)))
            }
            (P::ISSUER_CERTIFICATE_FILES, None) => Ok(PropertyValue::List(vec![file(6), file(7)])),
            (P::CHANGES_PENDING, None) => Ok(PropertyValue::Boolean(false)),
            _ => Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            )),
        }
    }
    fn write_property(
        &mut self,
        _: P,
        _: Option<u32>,
        _: PropertyValue,
        _: Option<u8>,
    ) -> Result<(), Error> {
        Err(Error::protocol(
            ErrorClass::PROPERTY,
            ErrorCode::WRITE_ACCESS_DENIED,
        ))
    }
    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        let row = |property, conformance| {
            PropertyMetadata::new(
                property,
                conformance,
                None,
                PropertyWriteCapability::ReadOnly,
            )
        };
        let (required, optional) = (
            PropertyConformance::RequiredRead,
            PropertyConformance::Optional,
        );
        Cow::Owned(vec![
            row(P::OBJECT_IDENTIFIER, required),
            row(P::OBJECT_NAME, required),
            row(P::OBJECT_TYPE, required),
            row(P::NETWORK_TYPE, required),
            row(P::CHANGES_PENDING, required),
            row(P::OPERATIONAL_CERTIFICATE_FILE, optional),
            row(P::ISSUER_CERTIFICATE_FILES, optional),
        ])
    }
}

/// The lab device at revision 24 with [`ScPort`], whose operational File
/// `operational` holds, and Files 5 to 8, taking ReinitializeDevice with
/// [`PASSWORD`].
pub(super) fn server(operational: &Arc<AtomicU32>) -> Server {
    let identity = lab_identity(LAB).with_protocol_revision(ProtocolRevision::R24);
    let port = ScPort {
        operational: Arc::clone(operational),
    };
    let mut objects: Vec<Box<dyn BACnetObject>> = vec![Box::new(port)];
    for instance in 5..=8 {
        let mut file = FileObject::new(instance, format!("FILE-{instance}"), "text/plain").unwrap();
        file.set_data(b"old".to_vec());
        objects.push(Box::new(file));
    }
    Server {
        database: Some(build_database_with_extra(&identity, objects).unwrap()),
        password: Some(PASSWORD),
        ..Server::lab(100, LAB)
    }
}

/// [`server`], a dangerous profile's workspace in `dir`, and an armed
/// session.
async fn site(dir: &std::path::Path, operational: &Arc<AtomicU32>) -> Site {
    let options = options(dir, DANGEROUS, false);
    let servers = vec![server(operational)];
    let mut site = Site::start_with_options(servers, ClientLimits::default(), options).await;
    site.pump_until(|app| app.safety.policy.is_some()).await;
    arm(&mut site).await;
    site
}

/// The worker's preview, request `req`, of File `instance`'s File_Size 0.
async fn previewed(site: &mut Site, req: u64, instance: u32) -> Preview {
    let spec = WriteSpec {
        address: DeviceAddress::local(&LAB_MAC).unwrap(),
        device: LAB,
        object: ObjectIdentifier::new(ObjectType::FILE, instance).unwrap(),
        property: P::FILE_SIZE,
        index: None,
        value: Some("0".into()),
        priority: None,
    };
    let prepare = SafetyCommand::Prepare {
        req,
        specs: vec![spec],
        batch: false,
        named: None,
    };
    site.send(vec![Command::Safety(prepare)]).await;
    let mut got = None;
    site.pump_events_until(|event| match event {
        WorkerEvent::Safety(SafetyEvent::Preview { req: r, preview }) if *r == req => {
            got = Some(preview.as_ref().clone());
            true
        }
        WorkerEvent::Safety(SafetyEvent::Refused {
            req: Some(r),
            reason,
        }) if *r == req => {
            panic!("{reason}")
        }
        _ => false,
    })
    .await;
    got.unwrap()
}

/// Why File `instance`'s File_Size is for a person only, if it is, as the
/// worker previews it at T3.
async fn person_only(site: &mut Site, req: u64, instance: u32) -> Option<&'static str> {
    let preview = previewed(site, req, instance).await;
    assert_eq!(preview.gate, Gate::Allowed(Tier::T3), "{preview:?}");
    preview.items[0].person_only
}

#[tokio::test(start_paused = true)]
async fn a_reinitialize_has_the_session_read_the_port_again() {
    let dir = tempfile::tempdir().unwrap();
    let operational = Arc::new(AtomicU32::new(5));
    let mut site = site(dir.path(), &operational).await;
    assert_eq!(person_only(&mut site, 1, 5).await, Some(CERTIFICATE_FILE));
    assert_eq!(person_only(&mut site, 2, 8).await, None);

    // Moved behind the TUI: not seen until the TUI changes the device.
    operational.store(8, Ordering::Relaxed);
    assert_eq!(person_only(&mut site, 3, 8).await, None, "the limit");
    let reinit = Request {
        device: LAB,
        at: DeviceAddress::local(&LAB_MAC).unwrap(),
        action: Action::Reinit {
            state: ReinitializedState::WARMSTART,
        },
        password: Some(Secret::new(PASSWORD)),
    };
    let manage = SafetyCommand::Manage {
        req: 4,
        request: Box::new(reinit),
    };
    site.send(vec![Command::Safety(manage)]).await;
    site.pump_events_until(|event| {
        matches!(event, WorkerEvent::Safety(SafetyEvent::Done { req: 4, .. }))
    })
    .await;
    assert_eq!(person_only(&mut site, 5, 8).await, Some(CERTIFICATE_FILE));
    let kept = person_only(&mut site, 6, 5).await;
    assert_eq!(kept, Some(CERTIFICATE_FILE), "File 5 stays");
    site.stop().await;
}
