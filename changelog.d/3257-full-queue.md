---
section: Fixed
---
- A client too busy to take a segment of a confirmed notification no longer
  answers it with an Abort: the peer could be told that a notification failed
  which the application then received. The peer sends the segment again
  (#3257). By Andrew Rodgers, ACE IoT Solutions.
