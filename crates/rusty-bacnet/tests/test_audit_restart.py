"""Target Audit across a restart (#2617, lead decision 2026-12-15).

A start takes the objects; the Audit configuration stays the server's. The
recipient, the Reporters' settings and the device bindings given before the
first start are in force for the second, after the program adds its
objects again, on a standalone ``BACnetServer`` and on ``node.server``.
Between runs the configuration calls work again.
"""
import asyncio
from pathlib import Path
import tempfile
import unittest

import rusty_bacnet as rb

PARENT = 8590
P = rb.PropertyIdentifier
AUDIT_ALL = 1  # The Reporter's Audit_Level, as configured
TARGET = rb.ObjectIdentifier(rb.ObjectType.BINARY_VALUE, 1)
REPORTER = rb.ObjectIdentifier(rb.ObjectType.AUDIT_REPORTER, 1)
RECIPIENT = {"kind": "device", "object_identifier": rb.ObjectIdentifier(rb.ObjectType.DEVICE, PARENT)}
REPORTER_SETTINGS = {
    "instance": 1, "audit_level": "audit_all",
    "auditable_operations": 1 << rb.AuditOperation.WRITE.to_raw(),
    "issue_confirmed_notifications": True,
}


def add_objects(server):
    """What each run serves: the Reporter and its target."""
    server.add_audit_reporter(1, "Target Reporter")
    server.add_binary_value(1, "Target")


async def stopped(owner):
    await owner.stop()


class AuditRestartTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.parent = rb.BACnetServer(PARENT, interface="127.0.0.1", port=0)
        self.parent.add_audit_log(1, "sink", str(Path(directory.name) / "audit"), buffer_size=32)
        self.parent.configure_audit_notification_sink(1, policy="allow_all")
        await self.parent.start()
        self.addAsyncCleanup(stopped, self.parent)
        self.destination = await self.parent.local_address()
        self.client = rb.BACnetClient(interface="127.0.0.1", port=0, apdu_timeout_ms=1000)
        await self.client.__aenter__()
        self.addAsyncCleanup(stopped, self.client)

    async def records(self, child_instance):
        query = {
            "audit_log": rb.ObjectIdentifier(rb.ObjectType.AUDIT_LOG, 1),
            "query_parameters": {
                "kind": "by_target",
                "target_device_identifier": rb.ObjectIdentifier(rb.ObjectType.DEVICE, child_instance),
                "successful_actions_only": 0,
            },
            "requested_count": 32,
        }
        result = await self.client.audit_log_query_typed(self.destination, query)
        return result["records"]

    async def run_writes(self, address, child_instance, expected):
        """Write the target on the running child, and wait until the parent
        holds `expected` records of the child's writes."""
        self.assertEqual(
            await self.client.read_property(address, REPORTER, P.AUDIT_LEVEL),
            rb.PropertyValue.enumerated(AUDIT_ALL))
        await self.client.write_property(address, TARGET, P.PRESENT_VALUE,
                                         rb.PropertyValue.enumerated(expected % 2))
        async with asyncio.timeout(5):
            while len(await self.records(child_instance)) < expected:
                await asyncio.sleep(0.01)
        self.assertEqual(len(await self.records(child_instance)), expected)

    def configure(self, server):
        add_objects(server)
        server.configure_audit_reporters([REPORTER_SETTINGS])
        server.configure_audit_recipient(RECIPIENT)
        server.add_device_binding(PARENT, self.destination)

    def between_runs(self, server):
        """After a stop: the objects again. The configuration calls work,
        and the binding is still held; the recipient and the Reporter's
        settings are not given again."""
        add_objects(server)
        with self.assertRaisesRegex(ValueError, "duplicate configured Device"):
            server.add_device_binding(PARENT, self.destination)

    async def test_a_standalone_server_keeps_its_audit_configuration(self):
        child = rb.BACnetServer(8591, interface="127.0.0.1", port=0)
        self.configure(child)
        await child.start()
        try:
            await self.run_writes(await child.local_address(), 8591, 1)
        finally:
            await child.stop()
        self.between_runs(child)
        await child.start()
        try:
            await self.run_writes(await child.local_address(), 8591, 2)
        finally:
            await child.stop()

    async def test_a_node_keeps_its_audit_configuration(self):
        child = rb.BACnetNode.bip(8592, interface="127.0.0.1", port=0,
                                  broadcast_address="127.255.255.255")
        self.configure(child.server)
        async with child:
            await self.run_writes(await child.local_address(), 8592, 1)
        self.between_runs(child.server)
        async with child:
            await self.run_writes(await child.local_address(), 8592, 2)


if __name__ == "__main__":
    unittest.main()
