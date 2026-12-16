---
section: Migration notes
---
- **Host modules, database (Rust API, #2929):** `ObjectDatabase`'s hidden
  methods for hosts are methods of the `bacnet_objects::host` traits
  `HostedDatabase`, `DeviceListReads`, `EventNumbers`, `MembershipChanges`
  and `AuditProtection`, without `_internal`; import the trait.
  `AuditOwnership`, `EventSequence`, `EventSequenceReservation`,
  `MembershipWork` and `MembershipWaker` moved there from `database`, and
  `ServingInternal` is `host::Serving`.
