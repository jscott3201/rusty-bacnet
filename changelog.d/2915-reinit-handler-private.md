---
section: Removed
---
- **Breaking (Rust API):** `bacnet_server::handlers::handle_reinitialize_device`
  is no longer public: it checked the password without the server's password
  throttle. The server's own dispatch is the way in (#2915).
