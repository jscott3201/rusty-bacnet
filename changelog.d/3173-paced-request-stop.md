---
section: Fixed
---
- A request still waiting for its pacing turn when a client's link fails ends as cut off, not with `Error::ReceiveEnded`, when the host stops the client before the request looks again, as a request refused at that moment does (#3173).
