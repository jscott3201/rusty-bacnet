---
section: Changed
---
- **Wire:** The BACnet/SC hub and direct listener move to tokio-tungstenite
  0.30 and refuse a WebSocket upgrade whose Sec-WebSocket-Key is not 16
  octets in base64, so a non-conforming node that 0.29 accepted is now
  refused and logged (#2871).
