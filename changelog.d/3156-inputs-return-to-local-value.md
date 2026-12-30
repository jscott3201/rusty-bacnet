---
section: Changed
---
- **Breaking (behaviour):** out of service, an Analog, Binary or Multi-state
  Input keeps its application's updates instead of refusing them, and
  Present_Value returns to the latest one when the object goes back in service
  (#3156).
