---
section: Fixed
---
- Requests to the devices behind a router keep to the rate: those that waited
  behind one that got no answer left all at once when it was given up. They now
  go one by one: requests kept together, the application's own and a watch's
  take turns (#3188).
