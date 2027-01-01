//! Audit records for operations on the device as a whole (Clause 19.6,
//! Table 19-5): DeviceCommunicationControl (#1387) and ReinitializeDevice
//! (#1564).
use super::*;

impl<T: TransportPort + 'static> WriteAudit<'_, T> {
    /// Report an operation on the whole device that has taken effect, named
    /// by `operation`: DEVICE_DISABLE_COMM or DEVICE_ENABLE_COMM for a
    /// DeviceCommunicationControl change, DEVICE_RESET, DEVICE_BACKUP or
    /// DEVICE_RESTORE for an accepted ReinitializeDevice request or a reset
    /// the application reports.
    ///
    /// The operation is on the device, so the record goes through the
    /// Reporter that monitors the local Device object, filtered by that
    /// Device's audit policy, with its Maximum_Send_Delay, and its resource
    /// losses summarized as AUDITING_FAILURE, as a CREATE is. Table 19-5
    /// gives these operations no target object, property or value, so the
    /// record names only this Device as its target. Its source and invoke ID
    /// are the requester's, or this device's own with no invoke ID for a
    /// change no request caused ([`WriteAudit::local`]). Only an operation
    /// carried out is reported, so the record has no Result.
    ///
    /// Called under the database guard, once the operation has been carried
    /// out.
    pub(in crate::server) fn device_operation(
        &mut self,
        db: &mut ObjectDatabase,
        operation: AuditOperation,
    ) {
        let device = crate::local_device::initiating_device(&self.config.device);
        self.before_lifecycle(db, operation, Some(device), ObjectType::DEVICE, true);
        if let Some(pending) = self.pending.as_mut() {
            pending.notification.target_object = None;
        }
        self.lifecycle_completed(db, &Ok(()));
    }

    /// Report an activation of the values written to the BACnet/SC port
    /// `port`, carried out or refused (#2852), by a ReinitializeDevice or
    /// the application's port API. Table 19-5 has no operation for it, so
    /// the record is a GENERAL one, the table's entry for what no other
    /// operation covers, on the port, with a comment that says what was
    /// asked and names the SHA-256 fingerprint of each certificate in
    /// effect after it (design note §6.10), and a Result when it was
    /// refused. The fingerprints are read from the port's copy in effect,
    /// never from the request or what waited: after a refusal they are
    /// still the earlier set's. It goes through the Reporter that monitors
    /// the port, under the port's audit policy.
    ///
    /// Called under the database guard, once the swap is made or
    /// refused, with the digests the activation took for a port it
    /// activated.
    pub(in crate::server) fn sc_port_activation(
        &mut self,
        db: &mut ObjectDatabase,
        port: ObjectIdentifier,
        result: &Result<(), Error>,
        in_effect: Option<&str>,
    ) {
        self.before_lifecycle(
            db,
            AuditOperation::GENERAL,
            Some(port),
            port.object_type(),
            true,
        );
        if let Some(pending) = self.pending.as_mut() {
            let instance = port.instance_number();
            // Taken by the activation for a port it activated; read here
            // for a refusal.
            let read;
            let in_effect = match in_effect {
                Some(in_effect) => in_effect,
                None => {
                    read = super::sc_port_activation::in_effect_on(db, port);
                    &*read
                }
            };
            pending.notification.target_comment = Some(format!(
                "BACnet/SC Network Port {instance}: activation of pending changes; {in_effect}"
            ));
        }
        self.lifecycle_completed(db, result);
    }
}
