---
section: Fixed
---
- A device that fails the read asking which instance it is, as when short of
  resources, is no longer taken to refuse it for good: it is asked again later,
  after an hour if it did refuse it, and a watch that follows it starts then
  (#2833).
