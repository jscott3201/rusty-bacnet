---
section: Fixed
---
- A watch tells of a restart at once when a device that refuses to say which
  device it is announces it, not up to an hour later, and tells of the first
  announced one also where every point is polled. After a call of `read_again`
  whose answer is lost it looks again within minutes (#3343).
- A watched device that says it has no Device object of its own instance is asked
  for its restart time once an hour, not after each poll (#3343).
