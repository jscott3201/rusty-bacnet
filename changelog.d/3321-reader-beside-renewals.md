---
section: Fixed
---
- Beside renewals behind a router, requests without a turn (as a Who-Is) and
  unanswered renewals no longer keep requests elsewhere waiting without an end.
  That holds where the router's network has no rate of its own; keep the sum of
  such rates below the global one (#3321).
