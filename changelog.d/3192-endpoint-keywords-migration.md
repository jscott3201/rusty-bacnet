---
section: Migration notes
---
- **Endpoint keywords (Python API, #3192):** everything after `device_instance` is by keyword, and link keywords lose their prefix (`sc_hub=` is `hub=`, `mstp_baud=` is `baud=`). `segmentation=` is `segmentation_supported=` and `read_work_limit=` is `rpm_max_result_elements=`. With `extended_frames=True`, MS/TP's `max_apdu` defaults to 1476, not 480. [All rows](docs/python-api.md#migration-the-endpoint-classes-to-bacnetnode-3192).
