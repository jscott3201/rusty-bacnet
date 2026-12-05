---
section: Changed
---
- **Breaking (Python API):** `BacnetStateError`, a `BacnetError` and a
  `RuntimeError` naming the lifecycle `state`, is raised for every state
  refusal: a stopped transport's send (was `BacnetTransportError`), a call in
  the wrong state (was a plain `RuntimeError`) and the rest (#1833, #2819).
