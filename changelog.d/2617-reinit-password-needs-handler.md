---
section: Changed
---
- **Breaking (Rust API, Python API):** a server given a ReinitializeDevice password without an `on_reinitialize` handler refuses to start, naming both: with no handler every such request is refused before its password is compared (#2617).
