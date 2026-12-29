//! A [`Device`]'s calls on a BACnet/SC port's certificates (#2852): see
//! [`crate::sc_port`] for the steps and what each one sends. The requests
//! are boxed: they are rare, and would make each step's future larger.

use bacnet_encoding::primitives::encode_property_value;
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{NetworkPortCommand, PropertyIdentifier as P, ReinitializedState};
use bacnet_types::primitives::PropertyValue;
use bytes::BytesMut;

use super::{Device, DeviceAddress};
use crate::client::Wanted;
use crate::error::OpsError;
use crate::reading::IntoObject;
use crate::sc_port::{ScPortFault, ScPortFiles, Validation, Verdict, network_port};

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
    /// as for a read. An Abort that ended the read of Network_Type or of a
    /// certificate File's reference, when the properties are read one at a
    /// time, comes back as [`OpsError::Refused`] with that Abort, never as
    /// `NoCertificateFiles`: it isn't the port's answer (#3117).
    pub async fn sc_port(&self, port: impl IntoObject) -> Result<ScPortFiles, OpsError> {
        let port = network_port(port.into_object()?)?;
        let (rows, device) = sent!(self, |at| self
            .rows_at(at, port, Wanted::List(&ScPortFiles::PROPERTIES))
            .await
            .map(|(rows, _)| (rows, at.clone())))?;
        ScPortFiles::from_rows(device, port, &rows)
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
    /// so the File is not emptied for a write that could not go. The two go
    /// in one turn at the device, with nothing under the same
    /// [`RequestLimits`](crate::limits::RequestLimits) sent to it, or to its
    /// network behind a router, between them.
    ///
    /// One stager per File: stages by clients with limits of their own can
    /// interleave, one's File_Size 0 landing after the other's write, and
    /// nothing here stops that.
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
    /// timeout, an Abort, or a failure here as the request was sent.
    ///
    /// A request that never went leaves the File's state known: File_Size 0
    /// then fails as a write does, the File as it was, and the certificate's
    /// write with `Emptied`. That is one held back from the ones kept
    /// [`together`](Self::together) ([`OpsError::Together`]), one whose wait
    /// for the device's turn failed, and, with a following handle, one held
    /// back as another address claimed the instance while it waited
    /// ([`OpsError::Ambiguous`]) or the device there announced itself as
    /// another ([`OpsError::NotConfirmed`]): each of the two requests goes
    /// only where the handle holds the device as its turn comes, as a
    /// [`write`](Self::write) does.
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
        let client = self.client.low_level();
        let request = AtomicWriteFileRequest {
            file_identifier: file,
            access: FileWriteAccessMethod::Stream {
                file_start_position: 0,
                file_data: pem.to_vec(),
            },
        };
        // Each step's own values end with it, or the call's future would
        // hold them through the ones after it.
        {
            // Before a following handle confirms its device, which may ask
            // it, and before the wait for the device's turn.
            let here = self.address();
            if here != files.device {
                return Err(other(here));
            }
            let path = super::path_to(client, &here).await;
            let path = self.change_sent(&here, path).await?;
            let mut service_data = BytesMut::new();
            request.encode(&mut service_data);
            if let Err(error) = client.check_request_size(&path, &service_data) {
                let source = Box::new(OpsError::at(&here, error));
                return Err(OpsError::ScPort(ScPortFault::Unsendable {
                    slot,
                    file,
                    source,
                }));
            }
        }
        let may_be_empty = |emptied, source| {
            OpsError::ScPort(ScPortFault::MayBeEmpty {
                slot,
                file,
                emptied,
                source: Box::new(source),
            })
        };
        // One turn for both: the File is empty between them.
        let (to, path, turn) = {
            let (to, path, turn) = self.change_turn().await?;
            if to.at != files.device {
                return Err(other(to.at));
            }
            let empty = encoded(&PropertyValue::Unsigned(0))?;
            let write = client.write_property(&path, file, P::FILE_SIZE, None, empty, None);
            let sent = turn.send(Box::pin(write)).await;
            match self.change_sent(&to.at, sent).await {
                Ok(()) => (to, path, turn),
                Err(refused) if answered(&refused) => return Err(refused),
                Err(source) => return Err(may_be_empty(false, source)),
            }
        };
        let emptied = |source| {
            OpsError::ScPort(ScPortFault::Emptied {
                slot,
                file,
                source: Box::new(source),
            })
        };
        let AtomicWriteFileRequest { access, .. } = request;
        // Not sent: the place is contested by now (#3268), say.
        let turn = self.next_turn(&to, turn).await.map_err(emptied)?;
        let write = client.atomic_write_file(&path, file, access);
        let sent = turn.send(Box::pin(write)).await;
        drop(turn);
        match self.change_sent(&to.at, sent).await {
            Ok(_) => {}
            // Refused: it changed nothing.
            Err(source) if answered(&source) => return Err(emptied(source)),
            Err(source) => return Err(may_be_empty(true, source)),
        }
        Ok(crate::sc_port::Staged {
            device: to.at,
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
        let command = NetworkPortCommand::VALIDATE_CHANGES.to_raw();
        let command = encoded(&PropertyValue::Enumerated(command))?;
        let (to, path, turn) = self.change_turn().await?;
        let client = self.client.low_level();
        let write = client.write_property(&path, port, P::COMMAND, None, command, None);
        let sent = turn.send(Box::pin(write)).await;
        drop(turn);
        let at = to.at;
        self.change_sent(&at, sent).await?;
        let read = async {
            let (path, turn) = self.turn_at(&at).await?;
            let client = self.client.low_level();
            let read = client.read_property(&path, port, P::COMMAND_VALIDATION_RESULT, None);
            Ok(turn.send(Box::pin(read)).await?.property_value)
        };
        match read.await {
            Ok(octets) => Ok(Validation {
                device: at,
                port,
                verdict: Verdict::of(&octets),
            }),
            Err(error) => Err(OpsError::ScPort(ScPortFault::VerdictUnread {
                port,
                source: Box::new(self.failed_at(&at, error)),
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
        let (to, path, turn) = self.change_turn().await?;
        let state = ReinitializedState::ACTIVATE_CHANGES;
        let password = password.map(str::to_owned);
        let client = self.client.low_level();
        let sent = client.reinitialize_device(&path, state, password);
        let sent = turn.send(Box::pin(sent)).await;
        drop(turn);
        self.change_sent(&to.at, sent).await?;
        Ok(to.at)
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

/// `value` as a WriteProperty carries it.
fn encoded(value: &PropertyValue) -> Result<Vec<u8>, OpsError> {
    let mut octets = BytesMut::new();
    encode_property_value(&mut octets, value).map_err(OpsError::Client)?;
    Ok(octets.to_vec())
}
