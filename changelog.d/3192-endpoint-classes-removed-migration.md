---
section: Migration notes
---
- **Endpoint classes (Python API, #3192):** on `BACnetNode` peers may write and set the clock by default: pass `mutation_policy="read_only"` and `time_sync_policy={"enabled": False}` to keep them out. `network_port_instance` defaults to 1 on every link; `ScEndpoint` had 2. `add_audit_reporter` takes `audit_level` and `auditable_operations` only for the `source_audit_reporter` one, and raises `ValueError` for any other.
