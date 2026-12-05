---
section: Migration notes
---
- **ops discovery (Rust API, #2560):** write `engine.who_is(scope, range)` as
  `client.discover(Discover::from(scope).range(low..=high).wait(wait))`, or as
  `bacnet_ops::raw::who_is(client.low_level(), &scope, range)`, which carries
  no rate cap. `WhoIsScope` is `Scope`, and `Scope::Directed` takes a
  `DeviceAddress`: build it with
  `DeviceAddress::local(&client.station_mac(text).await?)`.
