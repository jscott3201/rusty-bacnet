---
section: Migration notes
---
- **Confirmation text (#3002):** a program that reads it finds each value
  after a label. A write's `- TARGET: 55 -> 42` is now `- TARGET`, then
  `now:    55` and `writes: 42`; a revert's `- TARGET at ADDRESS: 42 -> 55`
  is `- TARGET at ADDRESS`, then `before: 42` and `after:  55`. In Rust,
  `text::confirmation`'s `shown` also takes the label's columns.
