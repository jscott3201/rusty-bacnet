"""A node's Groups and its server's read work limit (#1250).

The installed extension: ``rpm_max_result_elements`` checked by each link's
constructor, Group registration, and a real B/IP Group read over the limit,
which the node answers with an Abort (OUT_OF_RESOURCES).
"""

from __future__ import annotations

import asyncio
import inspect
import struct
import unittest
from collections.abc import Callable
from typing import Any

from rusty_bacnet import (
    BACnetClient,
    BACnetNode,
    BacnetAbortError,
    ObjectIdentifier,
    ObjectType,
    PropertyIdentifier,
)

OUT_OF_RESOURCES = 9
PV = PropertyIdentifier.PRESENT_VALUE
AI_1 = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)

# No I/O happens in a constructor, so placeholder addresses and paths serve.
OWNERS: list[tuple[Callable[..., Any], dict[str, Any]]] = [
    (BACnetNode.bip, {"port": 0}),
    (
        BACnetNode.sc,
        {
            "hub": "wss://localhost:1",
            "vmac": b"\x02\x00\x00\x00\x00\x01",
            "ca_cert": "ca.pem",
            "client_cert": "cert.pem",
            "client_key": "key.pem",
            "device_uuid": bytes.fromhex("8e62ac46d7084226913776a32b619315"),
        },
    ),
    (BACnetNode.mstp, {"serial_port": "/tmp/nonexistent"}),
]


class ReadWorkLimitConstructorTests(unittest.TestCase):
    def test_keyword_only_and_range(self):
        native_max = (1 << (8 * struct.calcsize("P"))) - 1
        for cls, args in OWNERS:
            with self.subTest(owner=cls.__name__):
                parameter = inspect.signature(cls).parameters["rpm_max_result_elements"]
                self.assertEqual(parameter.kind, inspect.Parameter.KEYWORD_ONLY)
                for value, error in [
                    (0, ValueError),
                    (-1, OverflowError),
                    (1 << 200, OverflowError),
                    (1.5, TypeError),
                ]:
                    with self.subTest(owner=cls.__name__, value=value):
                        with self.assertRaises(error):
                            cls(123, **args, rpm_max_result_elements=value)
                with self.assertRaisesRegex(ValueError, "rpm_max_result_elements"):
                    cls(123, **args, rpm_max_result_elements=0)
                # The limit is a count, never an allocation size.
                cls(123, **args, rpm_max_result_elements=native_max)


class NodeGroupRegistrationTests(unittest.TestCase):
    def test_members_are_validated_when_added(self):
        group_1 = ObjectIdentifier(ObjectType.GROUP, 1)
        for cls, args in OWNERS:
            with self.subTest(owner=cls.__name__):
                endpoint = cls(123, **args)
                endpoint.server.add_group(1, "Empty")
                endpoint.server.add_group(2, "Members", [(AI_1, [(PV, None)]), (group_1, [(PropertyIdentifier.OBJECT_NAME, None)])])
                self.assertEqual(endpoint.server._pending_registration_count(), 2)
                # Each refusal names the member's position and the rule it breaks.
                for members, message in (
                    ([(AI_1, [])], r"^group member 0: the member lists no properties$"),
                    ([(group_1, [(PV, None)])], r"^group member 0: the member reports a Group"),
                    ([(group_1, [(PropertyIdentifier.ALL, None)])], r"^group member 0: the member reports a Group"),
                ):
                    with self.subTest(owner=cls.__name__, members=members):
                        with self.assertRaisesRegex(ValueError, message):
                            endpoint.server.add_group(3, "Refused", members)
                # Any property identifier, those ASHRAE assigns past 4194303
                # included (#887), and any unsigned32 index, are accepted.
                wide_identifiers = [
                    (PropertyIdentifier.from_raw(raw), 0)
                    for raw in (4_194_303, 4_194_304, (1 << 32) - 1)
                ]
                endpoint.server.add_group(
                    4,
                    "Edges",
                    [(AI_1, [*wide_identifiers, (PropertyIdentifier.DEFAULT_COLOR, None), (PV, (1 << 32) - 1)])],
                )
                # Indexes outside unsigned32 fail conversion, as for read_property_multiple specs.
                for index in (-1, 1 << 32):
                    with self.subTest(owner=cls.__name__, index=index):
                        with self.assertRaises(OverflowError):
                            endpoint.server.add_group(3, "Refused", [(AI_1, [(PV, index)])])
                with self.assertRaises(TypeError):
                    endpoint.server.add_group(3, "Malformed", [AI_1])
                self.assertEqual(endpoint.server._pending_registration_count(), 3)


class ReadWorkLimitWireTests(unittest.IsolatedAsyncioTestCase):
    async def read_groups(self, **limit: int) -> list[int | None]:
        """Reads Group 1 (three rows) then Group 2 (two rows) from a B/IP
        node; each result is None when served, else the abort reason."""
        endpoint = BACnetNode.bip(
            device_instance=9201,
            interface="127.0.0.1",
            broadcast_address="127.255.255.255",
            port=0,
            **limit,
        )
        endpoint.server.add_analog_input(1, "AI-1", present_value=21.5)
        endpoint.server.add_group(1, "Three rows", [(AI_1, [(PV, None), (PropertyIdentifier.OBJECT_NAME, None)])])
        endpoint.server.add_group(2, "Two rows", [(AI_1, [(PV, None)])])
        results: list[int | None] = []
        async with endpoint:
            address = await endpoint.local_address()
            async with BACnetClient.bip(interface="127.0.0.1", port=0, apdu_timeout_ms=2000) as client:
                for instance in (1, 2):
                    group = ObjectIdentifier(ObjectType.GROUP, instance)
                    try:
                        async with asyncio.timeout(5):
                            await client.read_property(address, group, PV)
                        results.append(None)
                    except BacnetAbortError as error:
                        results.append(error.reason)
        return results

    async def test_group_read_over_the_limit_aborts_out_of_resources(self):
        self.assertEqual(await self.read_groups(rpm_max_result_elements=2), [OUT_OF_RESOURCES, None])
        # The default, 256, serves both.
        self.assertEqual(await self.read_groups(), [None, None])


if __name__ == "__main__":
    unittest.main()
