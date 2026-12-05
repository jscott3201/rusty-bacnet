---
section: Migration notes
---
- **DCC order (wire, #2938):** a wrong or missing DeviceCommunicationControl
  password from a host that DenyAll or the source restriction refuses now gets
  SERVICES/SERVICE_REQUEST_DENIED, not SECURITY/PASSWORD_FAILURE, and counts
  as `policy_denied`. An undefined mode is refused as malformed whatever the
  password. Tools or tests that expect the old answers need updating.
