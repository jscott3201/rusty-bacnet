---
section: Migration notes
---
- **TUI (#2871, #2890):** the SC screen's "Hub certificates" view is now "Hub
  connection", its footer tab `connection`, and the credentials view names a
  key as the transport does (`ECDSA P-256`, not the CLI's earlier wording). A
  signature algorithm with no name now reads `OID 1.2.3` where the hub view
  showed the bare dotted identifier. Scripts that match the screen text follow
  the new strings; keys and layout are unchanged.
