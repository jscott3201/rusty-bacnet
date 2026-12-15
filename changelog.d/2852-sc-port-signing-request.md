---
section: Added
---
- `ScNodeTlsConfig::signing_request` and `ScPortTls::signing_request` build a
  BACnet/SC port's certificate signing request from the key the link already
  holds, signed by the TLS library's own signer; a key no request can be
  signed with is refused, naming its type (#2852).
