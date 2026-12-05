---
section: Migration notes
---
- **Endpoint bursts and older peers (#2635):** a request or answer a full
  endpoint queue drops costs its requester one APDU timeout, in full for a
  peer with a long timeout or no retries. Where bursts are expected, raise
  `queue_capacity`, and keep `apdu_retries` above 0.
