"""A node's own writes reach its Audit recipient (#2617).

``node.server.add_audit_reporter`` gives the Reporter that
``source_audit_reporter`` names its Audit_Level and Auditable_Operations,
which nothing can set later. A start refuses one added without them, and a
Reporter that has them where nothing audits through it. The same on MS/TP,
over a serial port a test injects, is in ``src/node/links/mstp_tests.rs``.
"""
import asyncio
import tempfile
import unittest
from pathlib import Path

import rusty_bacnet as rb
from rusty_bacnet import BACnetNode, BACnetServer, ObjectIdentifier, ObjectType
from sc_client_fixture import ClientScFixture, mtls

INSTANCE = 2620
SINK = 2621
REPORTER = ObjectIdentifier(ObjectType.AUDIT_REPORTER, 1)
SINK_DEVICE = ObjectIdentifier(ObjectType.DEVICE, SINK)
RECIPIENT = {"kind": "device", "object_identifier": SINK_DEVICE}
AV1 = ObjectIdentifier(ObjectType.ANALOG_VALUE, 1)
WRITE = 1 << rb.AuditOperation.WRITE.to_raw()
SETTINGS = {"audit_level": "audit_all", "auditable_operations": WRITE,
            "issue_confirmed_notifications": True}
LOOPBACK = {"interface": "127.0.0.1", "port": 0, "broadcast_address": "127.255.255.255"}
SOURCE = {"mutation_policy": "read_only", "source_audit_reporter": REPORTER,
          "audit_recipient": RECIPIENT}


class RecordsMixin:
    """Each link's test: a server with an Audit Log, and a node that writes
    to it and reports each write there."""

    async def start_sink(self, sink):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        sink.add_analog_value(1, "AV 1")
        sink.add_audit_log(1, "sink", str(Path(directory.name) / "audit"), buffer_size=32)
        sink.configure_audit_notification_sink(1, policy="allow_all")

        async def stop_sink():
            await asyncio.wait_for(sink.stop(), 5)
        self.addAsyncCleanup(stop_sink)
        await asyncio.wait_for(sink.start(), 10)

    async def priorities(self, client, sink, count):
        """The priorities the node's recorded writes had, oldest first, once
        `count` of them are in the sink's log."""
        query = {"audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 1),
                 "query_parameters": {
                     "kind": "by_source", "successful_actions_only": 0,
                     "source_device_identifier": ObjectIdentifier(ObjectType.DEVICE, INSTANCE)},
                 "requested_count": 32}
        async with asyncio.timeout(10):
            while True:
                result = await client.audit_log_query_typed(sink, query)
                found = [entry["record"]["datum"]["audit_notification"]
                         for entry in result["records"]]
                if len(found) >= count:
                    break
                await asyncio.sleep(0.01)
        for record in found:
            self.assertEqual(record["operation"], rb.AuditOperation.WRITE)
            self.assertEqual(record["target_object"], AV1)
        return [record["target_priority"] for record in reversed(found)]

    async def check_records(self, owner, sink):
        """Three runs of one node, each adding its Reporter again and making
        one write, at a priority of its own: "none" records nothing, so the
        log holds the second and third runs' writes alone."""
        for priority, level, expected in ((8, "none", []), (9, "audit_all", [9]),
                                          (10, "audit_all", [9, 10])):
            with self.subTest(priority=priority, level=level):
                owner.server.add_audit_reporter(
                    1, "Source", **{**SETTINGS, "audit_level": level})
                await asyncio.wait_for(owner.start(), 10)
                await owner.client.write_property(sink, AV1, rb.PropertyIdentifier.PRESENT_VALUE,
                                                  rb.PropertyValue.real(1.0), priority=priority)
                self.assertEqual(await self.priorities(owner.client, sink, len(expected)),
                                 expected)
                await asyncio.wait_for(owner.close(), 10)


class BipRecordTests(RecordsMixin, unittest.IsolatedAsyncioTestCase):
    async def test_a_nodes_own_writes_are_recorded(self):
        sink = BACnetServer(SINK, **LOOPBACK)
        await self.start_sink(sink)
        address = await sink.local_address()
        owner = BACnetNode.bip(INSTANCE, **LOOPBACK, **SOURCE,
                               audit_device_bindings=[(SINK_DEVICE, address)])
        await self.check_records(owner, address)


class ScRecordTests(RecordsMixin, ClientScFixture):
    async def test_a_nodes_own_writes_are_recorded(self):
        hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 5)
        url, address = await hub.url(), "02:00:00:00:00:08"
        sink = BACnetServer(SINK, transport="sc", sc_hub=url, sc_vmac=b"\x02\0\0\0\0\x08",
                            sc_device_uuid=mtls.CLIENT_UUID, sc_ca_cert=self.path("site.pem"),
                            sc_client_cert=self.path("client.pem"),
                            sc_client_key=self.path("client.key"))
        await self.start_sink(sink)
        owner = BACnetNode.sc(INSTANCE, hub=url, vmac=b"\x02\0\0\0\0\x06",
                              device_uuid=mtls.SERVER_UUID, ca_cert=self.path("site.pem"),
                              client_cert=self.path("server.pem"),
                              client_key=self.path("server.key"), **SOURCE,
                              audit_device_bindings=[(SINK_DEVICE, address)])
        await self.check_records(owner, address)


class ReporterSettingsTests(unittest.IsolatedAsyncioTestCase):
    """Which Reporters may have settings of their own, and which must."""

    def node(self, **keywords):
        owner = BACnetNode.bip(INSTANCE, **LOOPBACK, **keywords)
        owner.server.add_analog_input(1, "AI 1")
        return owner

    async def assert_start_refused(self, owner, text):
        """`owner.start()` raises ValueError matching `text` and leaves the
        objects added: a second start finds the same fault."""
        server = getattr(owner, "server", owner)
        for _ in range(2):
            with self.assertRaisesRegex(ValueError, text):
                await owner.start()
        with self.assertRaisesRegex(ValueError, "duplicate"):
            server.add_analog_input(1, "AI 1")

    def test_the_settings_are_given_together(self):
        server = BACnetServer(1, **LOOPBACK)
        for given, missing in (
                ({"audit_level": "audit_all"}, "needs auditable_operations"),
                ({"auditable_operations": WRITE}, "needs audit_level"),
                ({"issue_confirmed_notifications": True},
                 "needs audit_level and auditable_operations"),
                ({"audit_level": "none", "issue_confirmed_notifications": True},
                 "needs auditable_operations")):
            with self.subTest(given=given), self.assertRaisesRegex(ValueError, missing):
                server.add_audit_reporter(1, "Reporter", **given)
        for settings, error in (({"audit_level": "default", "auditable_operations": 0}, ValueError),
                                ({"audit_level": "none", "auditable_operations": True}, TypeError),
                                ({"audit_level": "none", "auditable_operations": -1},
                                 OverflowError)):
            with self.subTest(settings=settings), self.assertRaises(error):
                server.add_audit_reporter(1, "Reporter", **settings)
        self.assertEqual(server._pending_registration_count(), 0)

    async def test_a_source_needs_its_level(self):
        missing = self.node(**SOURCE)
        await self.assert_start_refused(
            missing, "source_audit_reporter names Audit Reporter 1, which was not added")
        # The refused start gave the rest back, and the Reporter can follow.
        missing.server.add_audit_reporter(1, "Source", **SETTINGS)
        async with missing:
            pass
        plain = self.node(**SOURCE)
        plain.server.add_audit_reporter(1, "Source")
        await self.assert_start_refused(plain, "Audit Reporter 1, which was added without "
                                               "audit_level")
        # What an earlier run's Reporter had is not the new one's.
        missing.server.add_audit_reporter(1, "Source")
        missing.server.add_analog_input(1, "AI 1")
        await self.assert_start_refused(missing, "added without audit_level")

    async def test_settings_nothing_audits_by_are_refused(self):
        server = BACnetServer(1, **LOOPBACK)
        server.add_analog_input(1, "AI 1")
        server.add_audit_reporter(2, "Own", audit_level="none", auditable_operations=0)
        await self.assert_start_refused(server, "Audit Reporter 2 was added with audit_level")
        for keywords in ({}, SOURCE):
            with self.subTest(keywords=keywords):
                owner = self.node(**keywords)
                if keywords:
                    owner.server.add_audit_reporter(1, "Source", **SETTINGS)
                owner.server.add_audit_reporter(2, "Own", **SETTINGS)
                await self.assert_start_refused(
                    owner, "Audit Reporter 2 was added with audit_level")

    async def test_a_target_reporter_has_one_set_of_settings(self):
        target = {"instance": 1, "audit_level": "audit_all", "auditable_operations": WRITE,
                  "issue_confirmed_notifications": False}
        server = BACnetServer(1, **LOOPBACK)
        server.add_analog_input(1, "AI 1")
        server.add_audit_reporter(1, "Own", **SETTINGS)
        server.add_audit_reporter(2, "Target")
        server.configure_audit_recipient(RECIPIENT)
        for reporters in ([target], [{**target, "instance": 2}, target]):
            with self.assertRaisesRegex(ValueError, "Audit Reporter 1 has two sets of settings"):
                server.configure_audit_reporters(reporters)
        # A target Reporter configured for one run can't bring its own
        # settings to the next.
        server = BACnetServer(1, **LOOPBACK)
        server.add_audit_reporter(1, "Target")
        server.configure_audit_recipient(RECIPIENT)
        server.configure_audit_reporters([target])
        await server.start()
        await server.stop()
        with self.assertRaisesRegex(ValueError, "Audit Reporter 1 has two sets of settings"):
            server.add_audit_reporter(1, "Target", **SETTINGS)
        self.assertEqual(server._pending_registration_count(), 0)
        server.add_audit_reporter(1, "Target")
        await server.start()
        await server.stop()


if __name__ == "__main__":
    unittest.main()
