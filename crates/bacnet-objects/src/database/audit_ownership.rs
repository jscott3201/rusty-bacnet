//! Lifetime protection for one installed target Audit runtime.
use super::*;
use alloc::sync::Weak;
use core::sync::atomic::{AtomicBool, Ordering};

/// A lease retained by the runtime and every task that can still use its profile.
/// Sealing denies writes; structural protection lasts until all leases are gone.
pub struct AuditOwnership {
    device: ObjectIdentifier,
    reporters: Vec<ObjectIdentifier>,
    association: Option<Arc<crate::audit::TargetAuditAssociation>>,
    active: AtomicBool,
}

impl AuditOwnership {
    /// The hold of a source Audit on its Device and its one Reporter.
    pub fn for_source(device: ObjectIdentifier, reporter: ObjectIdentifier) -> Arc<Self> {
        Arc::new(Self {
            device,
            reporters: vec![reporter],
            association: None,
            active: AtomicBool::new(true),
        })
    }
    /// The hold of a target Audit on its Device and the Reporters of
    /// `association`, which learns of the objects added and removed.
    pub fn for_target(
        device: ObjectIdentifier,
        association: Arc<crate::audit::TargetAuditAssociation>,
    ) -> Arc<Self> {
        Arc::new(Self {
            device,
            reporters: association
                .reporters()
                .iter()
                .map(|(oid, _)| *oid)
                .collect(),
            association: Some(association),
            active: AtomicBool::new(true),
        })
    }
    /// End the runtime's writes: it is active no longer. What it protects
    /// stays protected until the last lease drops.
    pub fn seal(&self) {
        self.active.store(false, Ordering::Release);
    }
    /// Whether the runtime still takes writes ([`seal`](Self::seal)).
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
    fn protects(&self, oid: &ObjectIdentifier) -> bool {
        *oid == self.device || self.reporters.contains(oid)
    }
}

impl crate::host::AuditProtection for ObjectDatabase {
    fn protect_audit(&mut self, owner: &Arc<AuditOwnership>) -> Result<(), Error> {
        self.validate_audit_installation()?;
        if let Some(association) = &owner.association {
            association.set_subjects(self.list_objects());
        }
        self.audit_owner = Some(Arc::downgrade(owner));
        Ok(())
    }

    fn validate_audit_installation(&self) -> Result<(), Error> {
        if self.audit_owner.as_ref().and_then(Weak::upgrade).is_some() {
            return Err(protected());
        }
        Ok(())
    }

    fn release_audit(&mut self, owner: &Arc<AuditOwnership>) {
        if !owner.is_active()
            && self
                .audit_owner
                .as_ref()
                .and_then(Weak::upgrade)
                .is_some_and(|current| Arc::ptr_eq(&current, owner))
        {
            self.audit_owner = None;
        }
    }
}

impl ObjectDatabase {
    pub(super) fn audit_membership_changed(&self, oid: ObjectIdentifier, present: bool) {
        if let Some(owner) = self.audit_owner.as_ref().and_then(Weak::upgrade)
            && let Some(association) = &owner.association
        {
            association.membership_changed(oid, present);
        }
    }
    pub(super) fn check_audit_membership(
        &self,
        oid: &ObjectIdentifier,
        insertion: bool,
    ) -> Result<(), Error> {
        if self
            .audit_owner
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|owner| {
                owner.protects(oid) || (insertion && oid.object_type() == ObjectType::DEVICE)
            })
        {
            return Err(protected());
        }
        Ok(())
    }
}

fn protected() -> Error {
    Error::protocol(ErrorClass::OBJECT, ErrorCode::OBJECT_DELETION_NOT_PERMITTED)
}
