---
section: Added
---
- **Python API (experimental):** `BACnetClient.export_223_experimental()`
  reads a device's points, in batches, into an `Inventory223Experimental`,
  whose `to_turtle()` writes the same Standard 223 point list as the CLI; an
  object whose read failed reports `error`
  ([docs](docs/python-api.md#standard-223-export-experimental), #2436, #2560).
