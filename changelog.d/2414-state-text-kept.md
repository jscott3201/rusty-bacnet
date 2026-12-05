---
section: Added
---
- A Multi-state Input, Output or Value built `with_reporting_persistence`
  keeps a written State_Text, and so its state count, until
  `clear_written_reporting`, refusing a write leaving over 1,024 labels or a
  label past 512 octets (#2414). **Python API:** `storage_path` covers it.
