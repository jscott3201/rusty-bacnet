"""The ``apdu_timeout_ms`` keyword's range (#2928).

The constructors of ``BACnetClient`` and ``BACnetNode`` take an APDU timeout of
1 to 4294967295 ms, the range a Device can state. Zero, or more, raises
ValueError naming the keyword at construction, before any I/O.
"""

from __future__ import annotations

import unittest
from collections.abc import Callable
from typing import Any

from rusty_bacnet import BACnetClient, BACnetNode

LONGEST_MS = 4_294_967_295

# No I/O happens in a constructor, so placeholder addresses and paths serve.
OWNERS: list[tuple[Callable[..., Any], dict[str, Any]]] = [
    (BACnetClient.bip, {"interface": "127.0.0.1", "port": 0}),
    (BACnetNode.bip, {"device_instance": 2928, "port": 0}),
    (BACnetNode.mstp, {"device_instance": 2928, "serial_port": "/tmp/nonexistent"}),
]


class ApduTimeoutRangeTests(unittest.TestCase):
    def test_zero_and_more_than_a_device_states_raise_value_error(self) -> None:
        for owner, keywords in OWNERS:
            for refused in (0, LONGEST_MS + 1):
                with self.subTest(owner=owner.__qualname__, apdu_timeout_ms=refused):
                    with self.assertRaisesRegex(
                        ValueError,
                        rf"apdu_timeout_ms must be 1\.\.={LONGEST_MS}, got {refused}",
                    ):
                        owner(apdu_timeout_ms=refused, **keywords)

    def test_the_ends_of_the_range_are_taken(self) -> None:
        for owner, keywords in OWNERS:
            for taken in (1, 6000, LONGEST_MS):
                with self.subTest(owner=owner.__qualname__, apdu_timeout_ms=taken):
                    owner(apdu_timeout_ms=taken, **keywords)


if __name__ == "__main__":
    unittest.main()
