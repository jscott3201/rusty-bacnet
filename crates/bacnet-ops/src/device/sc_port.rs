//! A [`Device`]'s calls on a BACnet/SC port's certificates (#2852): see
//! [`crate::sc_port`] for the steps and what each one sends.

use bacnet_encoding::primitives::encode_property_value;
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{
    NetworkPortCommand, NetworkType, PropertyIdentifier as P, ReinitializedState,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::BytesMut;

use super::{Device, DeviceAddress};
use crate::client::Wanted;
use crate::error::OpsError;
use crate::format::{PropertyError, decode_all};
use crate::reading::IntoObject;
use crate::sc_port::{ScPortFault, ScPortFiles, Validation, Verdict, network_port};

/// What [`Device::sc_port`] reads of the port, in one request.
const PORT_FILES: [P; 5] = [
    P::NETWORK_TYPE,
    P::OPERATIONAL_CERTIFICATE_FILE,
    P::ISSUER_CERTIFICATE_FILES,
    P::CERTIFICATE_SIGNING_REQUEST_FILE,
    P::CHANGES_PENDING,
];

impl<T: TransportPort + 'static> Device<T> {
    /// Read `port`, a Network Port on the device, for its certificates:
    /// that it is a BACnet/SC port, and the File each certificate is in, as
    /// the port names them (Operational_Certificate_File and
    /// Issuer_Certificate_Files), with its signing request's File and
    /// Changes_Pending when it serves them. One ReadPropertyMultiple, or
    /// ReadProperty each once the device has refused RPM.
    ///
    /// # Errors
    ///
    /// [`OpsError::ScPort`] with [`ScPortFault::NotScPort`] for another
    /// object type (nothing sent) or network type, and
    /// [`ScPortFault::NoCertificateFiles`] when the port names no File for
    /// a certificate; the device's refusal of Network_Type, or no answer,
    /// as for a read.
    pub async fn sc_port(&self, port: impl IntoObject) -> Result<ScPortFiles, OpsError> {
        let port = network_port(port.into_object()?)?;
        let (rows, device) = sent!(self, |at| self
            .rows_at(at, port, Wanted::List(&PORT_FILES))
            .await
            .map(|(rows, _)| (rows, at.clone())))?;
        let value = |property: P| {
            let row = rows.iter().find(|(p, _)| *p == property);
            row.map(|(_, value)| value.as_ref())
        };
        let values = |property: P| match value(property) {
            Some(Ok(octets)) => decode_all(octets),
            _ => None,
        };
        let network_type = match value(P::NETWORK_TYPE) {
            Some(Ok(octets)) => match decode_all(octets).as_deref() {
                Some([PropertyValue::Enumerated(kind)]) => NetworkType::from_raw(*kind),
                _ => return Err(OpsError::Client(Error::decoding(0, "network-type"))),
            },
            Some(Err(PropertyError::Remote(error))) => {
                return Err(OpsError::Refused {
                    device,
                    error: *error,
                    detail: None,
                });
            }
            _ => return Err(OpsError::Client(Error::decoding(0, "network-type"))),
        };
        if network_type != NetworkType::SECURE_CONNECT {
            return Err(OpsError::ScPort(ScPortFault::NotScPort {
                port,
                network_type: Some(network_type),
            }));
        }
        let none = |property| OpsError::ScPort(ScPortFault::NoCertificateFiles { port, property });
        let files = |property| match values(property).as_deref() {
            Some(files) if !files.is_empty() => Ok(files.iter().map(file).collect::<Vec<_>>()),
            _ => Err(none(property)),
        };
        let operational = files(P::OPERATIONAL_CERTIFICATE_FILE)?;
        let issuers = files(P::ISSUER_CERTIFICATE_FILES)?;
        let (&[Some(operational)], &[Some(first), Some(second)]) =
            (operational.as_slice(), issuers.as_slice())
        else {
            let property = match operational.as_slice() {
                [Some(_)] => P::ISSUER_CERTIFICATE_FILES,
                _ => P::OPERATIONAL_CERTIFICATE_FILE,
            };
            return Err(none(property));
        };
        let signing_request = match values(P::CERTIFICATE_SIGNING_REQUEST_FILE).as_deref() {
            Some([value]) => file(value),
            _ => None,
        };
        let changes_pending = match values(P::CHANGES_PENDING).as_deref() {
            Some([PropertyValue::Boolean(pending)]) => Some(*pending),
            _ => None,
        };
        Ok(ScPortFiles {
            device,
            port,
            certificates: [operational, first, second],
            signing_request,
            changes_pending,
        })
    }

    /// Put `pem`, a certificate, in `slot` of the BACnet/SC port `files`
    /// names, where it waits until an activation. It is checked first
    /// ([`check_certificate`](crate::sc_port::check_certificate)), with
    /// nothing sent when it fails. Then two requests to the slot's File: a
    /// WriteProperty of File_Size 0, as the device takes a certificate only
    /// whole into an empty File, and an AtomicWriteFile of the PEM text
    /// from the start. Before the first, the second is checked with the
    /// client's own rules
    /// ([`BACnetClient::check_request_size`](bacnet_client::client::BACnetClient::check_request_size)),
    /// so the File is not emptied for a write that could not go.
    ///
    /// One stager per File: two stages to one File at once can interleave,
    /// one's File_Size 0 landing after the other's write, and nothing here
    /// stops that.
    ///
    /// # Errors
    ///
    /// [`OpsError::ScPort`], nothing sent, with
    /// [`ScPortFault::NotACertificate`], with [`ScPortFault::OtherDevice`]
    /// when `files` was read at another address than the handle sends to
    /// now (a following handle's device that has moved), and with
    /// [`ScPortFault::Unsendable`] when the certificate's write could not
    /// go. Then the device's Error or Reject to File_Size 0, as for a
    /// write, with the File as it was; [`ScPortFault::Emptied`] when the
    /// device answers the certificate's write with its Error or Reject, the
    /// File then empty; and [`ScPortFault::MayBeEmpty`] when either request
    /// ends any other way, the File's state then not known: no answer, as a
    /// timeout, an Abort, or a failure here before the request went. A
    /// following handle sends only where it holds the device, as a write
    /// does.
    #[cfg(feature = "sc-tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
    pub async fn stage_sc_certificate(
        &self,
        files: &ScPortFiles,
        slot: crate::sc_port::CertificateSlot,
        pem: &[u8],
    ) -> Result<crate::sc_port::Staged, OpsError> {
        use bacnet_services::file::{AtomicWriteFileRequest, FileWriteAccessMethod};
        let sha256 = crate::sc_port::check_certificate(slot, pem).map_err(OpsError::ScPort)?;
        let file = files.file(slot);
        let other = |sends_to: DeviceAddress| {
            OpsError::ScPort(ScPortFault::OtherDevice {
                read_at: files.device.clone(),
                sends_to,
            })
        };
        // Before a following handle confirms its device, which may ask it.
        let here = self.address();
        if here != files.device {
            return Err(other(here));
        }
        let at = self.write_target().await?;
        if at != files.device {
            return Err(other(at));
        }
        let request = AtomicWriteFileRequest {
            file_identifier: file,
            access: FileWriteAccessMethod::Stream {
                file_start_position: 0,
                file_data: pem.to_vec(),
            },
        };
        let mut service_data = BytesMut::new();
        request.encode(&mut service_data);
        let client = self.client.low_level();
        let path = super::path_to(client, &at).await;
        let path = self.change_sent(&at, path).await?;
        if let Err(error) = client.check_request_size(&path, &service_data) {
            let source = Box::new(OpsError::at(&at, error));
            return Err(OpsError::ScPort(ScPortFault::Unsendable {
                slot,
                file,
                source,
            }));
        }
        let may_be_empty = |emptied, source| {
            OpsError::ScPort(ScPortFault::MayBeEmpty {
                slot,
                file,
                emptied,
                source: Box::new(source),
            })
        };
        let empty = encoded(&PropertyValue::Unsigned(0))?;
        let sent = async {
            let (path, _turn) = self.turn_at(&at).await?;
            client
                .write_property(&path, file, P::FILE_SIZE, None, empty, None)
                .await
        };
        match self.change_sent(&at, sent.await).await {
            Ok(()) => {}
            Err(refused) if answered(&refused) => return Err(refused),
            Err(source) => return Err(may_be_empty(false, source)),
        }
        let AtomicWriteFileRequest { access, .. } = request;
        let sent = async {
            let (path, _turn) = self.turn_at(&at).await?;
            client.atomic_write_file(&path, file, access).await
        };
        match self.change_sent(&at, sent.await).await {
            Ok(_) => {}
            Err(source) if answered(&source) => {
                let source = Box::new(source);
                return Err(OpsError::ScPort(ScPortFault::Emptied {
                    slot,
                    file,
                    source,
                }));
            }
            Err(source) => return Err(may_be_empty(true, source)),
        }
        Ok(crate::sc_port::Staged {
            device: at,
            port: files.port,
            slot,
            file,
            sha256,
            octets: pem.len(),
        })
    }

    /// Have the device judge the changes waiting on `port`, a BACnet/SC
    /// Network Port: a WriteProperty of VALIDATE_CHANGES to its Command,
    /// which changes nothing, then a ReadProperty of its
    /// Command_Validation_Result, the verdict.
    ///
    /// # Errors
    ///
    /// [`OpsError::ScPort`] with [`ScPortFault::NotScPort`] for another
    /// object type, nothing sent; the device's refusal of the write, or no
    /// answer to it, as for a write; then [`ScPortFault::VerdictUnread`]
    /// when the verdict's read fails.
    pub async fn validate_sc_port(&self, port: impl IntoObject) -> Result<Validation, OpsError> {
        let port = network_port(port.into_object()?)?;
        let at = self.write_target().await?;
        let command = NetworkPortCommand::VALIDATE_CHANGES.to_raw();
        let command = encoded(&PropertyValue::Enumerated(command))?;
        let sent = async {
            let (path, _turn) = self.turn_at(&at).await?;
            let client = self.client.low_level();
            (client.write_property(&path, port, P::COMMAND, None, command, None)).await
        };
        self.change_sent(&at, sent.await).await?;
        let read = async {
            let (path, _turn) = self.turn_at(&at).await?;
            let client = self.client.low_level();
            let ack = client
                .read_property(&path, port, P::COMMAND_VALIDATION_RESULT, None)
                .await?;
            Ok(ack.property_value)
        };
        match read.await {
            Ok(octets) => Ok(Validation {
                device: at,
                port,
                verdict: Verdict::of(&octets),
            }),
            Err(error) => Err(OpsError::ScPort(ScPortFault::VerdictUnread {
                port,
                source: Box::new(OpsError::at(&at, error)),
            })),
        }
    }

    /// Have the device put the changes waiting on its ports in force: one
    /// ReinitializeDevice ACTIVATE_CHANGES with `password`, when the device
    /// asks for one. A BACnet/SC port then drops its connections and
    /// connects again under what it runs now, so a client reaching the
    /// device through it loses the device until then, or for good when the
    /// new trust does not take the hub. The address it went to comes back.
    ///
    /// # Errors
    ///
    /// The device's refusal, or no answer, as for a write: with no answer
    /// the activation may or may not have run.
    pub async fn activate_changes(
        &self,
        password: Option<&str>,
    ) -> Result<DeviceAddress, OpsError> {
        let at = self.write_target().await?;
        let sent = async {
            let (path, _turn) = self.turn_at(&at).await?;
            let state = ReinitializedState::ACTIVATE_CHANGES;
            let password = password.map(str::to_owned);
            (self
                .client
                .low_level()
                .reinitialize_device(&path, state, password))
            .await
        };
        self.change_sent(&at, sent.await).await?;
        Ok(at)
    }

    /// `result`, a change's request to `at`, as the call fails: one that
    /// found no route was not sent, and a following handle's device is not
    /// confirmed there, as for a write (#2795).
    async fn change_sent<R>(
        &self,
        at: &DeviceAddress,
        result: Result<R, Error>,
    ) -> Result<R, OpsError> {
        if self.follows() && matches!(result, Err(Error::UnknownDevice { .. })) {
            return Err(self.not_confirmed(at.clone(), None).await);
        }
        result.map_err(|error| OpsError::at(at, error))
    }
}

/// Whether `error` is the device's own refusal of the request, its Error
/// or Reject, which says the request was not carried out. An Abort never
/// is, whoever built it: the client aborts a segmented reply itself, after
/// the device has done the request. Any other failure leaves it unknown
/// too.
#[cfg(feature = "sc-tls")]
fn answered(error: &OpsError) -> bool {
    use bacnet_types::error::RemoteError;
    matches!(
        error.remote(),
        Some(RemoteError::Error { .. } | RemoteError::Reject { .. })
    )
}

/// A port's File as one of its values names it: `None` for anything but a
/// File's identifier.
fn file(value: &PropertyValue) -> Option<ObjectIdentifier> {
    match value {
        PropertyValue::ObjectIdentifier(file)
            if file.object_type() == bacnet_types::enums::ObjectType::FILE =>
        {
            Some(*file)
        }
        _ => None,
    }
}

/// `value` as a WriteProperty carries it.
fn encoded(value: &PropertyValue) -> Result<Vec<u8>, OpsError> {
    let mut octets = BytesMut::new();
    encode_property_value(&mut octets, value).map_err(OpsError::Client)?;
    Ok(octets.to_vec())
}
