---
section: Migration notes
---
- **Ledger checked on load (#2985):** an older ledger is refused only if
  it holds what no write records, such as over 10,000 entries; an old
  value a device sent that doesn't decode loads as unknown (that change
  can't be reverted). To recover, fix or delete the entry the reason names
  in `ledger.json`; the rest keep their reverts. Values show from their
  bytes, cut to 200 characters; a state read back from the file shows as
  its number. In Rust, match on `OpenError`.
