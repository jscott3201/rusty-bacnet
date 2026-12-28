---
section: Fixed
---
- A client busy with one peer's segmented notifications now ends another
  peer's unfinished one before it takes any segment that came after its time
  was up. Before, it took every waiting segment first (#3257). By Andrew
  Rodgers, ACE IoT Solutions.
