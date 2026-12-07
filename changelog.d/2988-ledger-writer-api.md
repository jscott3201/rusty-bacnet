---
section: Changed
---
- **Breaking (Rust API):** `Ledger::begin`, `covered` and `desk::prepare`
  take the writer's `Origin`, and `Ledger::written_by` is removed; new are
  `Origin::tui`, `is_tui`, `known`, `who`, `mark`, `WHO_CHARS`, `Entry::by`,
  `Ledger::later` and `newer`, `desk::OVERTAKEN` and `NEWER_FIRST` (#2988).
