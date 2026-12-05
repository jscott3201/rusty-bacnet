---
section: Changed
---
- **Breaking (Python API):** `BacnetStateError`, a `BacnetError` and a
  `RuntimeError` whose `state` names the lifecycle state, is raised for every
  state refusal: a stopped transport's send (was `BacnetTransportError`), a
  call in the wrong state (was `RuntimeError`) and the rest (#1833, #2819).
