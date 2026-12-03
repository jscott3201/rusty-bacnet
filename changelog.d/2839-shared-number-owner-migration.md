---
section: Migration notes
---
- **Network number (wire and Rust API, #2839):** a server or endpoint
  without a configured Network Port number learns it about 15 to 18 s
  after a router's announcement, and not at all where no router answers
  What-Is-Network-Number: configure the port's number there.
  `bacnet_server::network_number::NetworkNumberOwner` and
  `ClientOptions::with_number_window` are gone: use
  `bacnet_network::network_number::NumberOwner` and `waits_for_tests`.
