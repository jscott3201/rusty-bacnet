---
section: Migration notes
---
- **Policy before password (wire, #2938):** a wrong or missing DCC password
  from a host that DenyAll or the source restriction refuses, and any
  ReinitializeDevice password sent to a server with no `on_reinitialize`
  handler or for an undefined state, now gets SERVICES/SERVICE_REQUEST_DENIED
  rather than SECURITY/PASSWORD_FAILURE. An undefined DCC mode is refused as
  malformed whatever the password. Update tools or tests expecting the old
  answers.
