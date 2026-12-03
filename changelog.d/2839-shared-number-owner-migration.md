---
section: Migration notes
---
- **Network number (wire and Rust API, #2839):** a server or endpoint
  without a configured Network Port number learns it about 15 to 18 s
  after it hears a Network-Number-Is. A server asks only then, never at
  start; an endpoint's client also asks on its first need. Where no node
  holding the number answers What-Is-Network-Number (routers older than
  the message), it stays unknown: configure the port's number there.
  The router check listens 3 s at least, so a client with a shorter
  APDU timeout learns that much later, and an announcement of the number
  already held that nobody asked for no longer raises its quality.
  `bacnet_server::network_number::NetworkNumberOwner` and
  `ClientOptions::with_number_window` are gone: use
  `bacnet_network::network_number::NumberOwner` and `waits_for_tests`.
