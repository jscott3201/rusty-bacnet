---
section: Fixed
---
- A write or command to a device named by its instance is no longer sent when
  another device claimed that instance while the first was asked, in a burst of
  announcements, or while the write waited for its turn: it asks again first,
  and fails as ambiguous when both answer (#3268).
