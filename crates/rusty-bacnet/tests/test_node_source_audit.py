"""A node's own writes reach its Audit recipient (#2617).

``node.server.add_audit_reporter`` gives the Reporter that
``source_audit_reporter`` names its Audit_Level and Auditable_Operations,
which nothing can set later. An added object can't be taken back, so the call
refuses that Reporter without them and any other with them, and a node with
one refuses target Audit. The same on MS/TP,
over a serial port a test injects, is in ``src/node/links/mstp_tests.rs``.
"""
import asyncio
import tempfile
import unittest
from pathlib import Path

import rusty_bacnet as rb
from rusty_bacnet import BACnetNode, BACnetServer, ObjectIdentifier, ObjectType
from sc_client_fixture import ClientScFixture, mtls
from test_bip_modes import accepted_registration
from test_router_application import bbmd_port, cleanup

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
TARGET = {"instance": 2, "audit_level": "audit_all", "auditable_operations": WRITE,
          "issue_confirmed_notifications": False}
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
        log holds the second and third runs' writes alone.

        A record goes out as the write's answer comes in, so the exchanges
        the node makes with the sink after the write, before it closes, let
        one that "none" should not have made reach the log."""
        for priority, level, expected in ((8, "none", []), (9, "audit_all", [9]),
                                          (10, "audit_all", [9, 10])):
            with self.subTest(priority=priority, level=level):
                owner.server.add_audit_reporter(
                    1, "Source", **{**SETTINGS, "audit_level": level})
                await asyncio.wait_for(owner.start(), 10)
                await owner.client.write_property(sink, AV1, rb.PropertyIdentifier.PRESENT_VALUE,
                                                  rb.PropertyValue.real(1.0), priority=priority)
                for _ in range(5):
                    await owner.client.read_property(sink, AV1, rb.PropertyIdentifier.PRESENT_VALUE)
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


class RouterRecordTests(RecordsMixin, unittest.IsolatedAsyncioTestCase):
    async def test_a_nodes_own_writes_are_recorded(self):
        """One run, as each start takes the router's port anew: the sink is
        bound by its network and address there, which the router resolves."""
        router = rb.BACnetRouter([bbmd_port(1), bbmd_port(5)], application=True)
        await router.start()
        self.addAsyncCleanup(cleanup, router.close)
        [_, port] = await router.ports()
        sink = BACnetServer(SINK, interface="127.0.0.1", port=0,
                            foreign_device=rb.ForeignDevice(port.address, ttl=60))
        await self.start_sink(sink)
        await accepted_registration(sink)
        address = await sink.local_address()
        target = rb.RoutedTarget(5, address)
        owner = BACnetNode.router(router, INSTANCE, **SOURCE,
                                  audit_device_bindings=[(SINK_DEVICE, target)])
        owner.server.add_audit_reporter(1, "Source", **SETTINGS)
        await asyncio.wait_for(owner.start(), 10)
        self.addAsyncCleanup(cleanup, owner.close)
        await owner.client.write_property(target, AV1, rb.PropertyIdentifier.PRESENT_VALUE,
                                          rb.PropertyValue.real(1.0), priority=9)
        async with rb.BACnetClient(interface="127.0.0.1", port=0) as reader:
            self.assertEqual(await self.priorities(reader, address, 1), [9])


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
    """Each mistake is refused by the call that makes it, with nothing
    changed: the corrected call on the same object then works."""

    def node(self, **keywords):
        owner = BACnetNode.bip(INSTANCE, **LOOPBACK, **keywords)
        owner.server.add_analog_input(1, "AI 1")
        return owner

    async def test_the_source_needs_its_settings(self):
        owner = self.node(**SOURCE)
        for given in ({}, {"audit_level": "audit_all"}, {"auditable_operations": WRITE},
                      {"issue_confirmed_notifications": True}):
            with self.subTest(given=given):
                with self.assertRaisesRegex(
                        ValueError, "Audit Reporter 1 is the node's source_audit_reporter: "
                                    "give it audit_level and auditable_operations"):
                    owner.server.add_audit_reporter(1, "Source", **given)
        for settings, error in (({"audit_level": "default", "auditable_operations": 0}, ValueError),
                                ({"audit_level": "none", "auditable_operations": True}, TypeError),
                                ({"audit_level": "none", "auditable_operations": -1},
                                 OverflowError)):
            with self.subTest(settings=settings), self.assertRaises(error):
                owner.server.add_audit_reporter(1, "Source", **settings)
        self.assertEqual(owner.server._pending_registration_count(), 1)
        # The start names a source not added yet; the same node then takes
        # it, and takes it again for the next run.
        with self.assertRaisesRegex(ValueError, "Audit Reporter 1, which was not added"):
            await owner.start()
        for level in ("none", "audit_all"):
            owner.server.add_audit_reporter(1, "Source", **{**SETTINGS, "audit_level": level})
            async with owner:
                pass

    async def test_no_other_reporter_takes_settings(self):
        for owner, whose in ((BACnetServer(1, **LOOPBACK), "this server has none"),
                             (self.node(), "this server has none"),
                             (self.node(**SOURCE), "this node's is Audit Reporter 1")):
            server = getattr(owner, "server", owner)
            before = server._pending_registration_count()
            for given in (SETTINGS, {"audit_level": "none"}, {"auditable_operations": 0},
                          {"issue_confirmed_notifications": True}):
                with self.subTest(whose=whose, given=given):
                    with self.assertRaisesRegex(
                            ValueError, f"{whose}: configure_audit_reporters sets a target"):
                        server.add_audit_reporter(2, "Target", **given)
            self.assertEqual(server._pending_registration_count(), before)
            server.add_audit_reporter(2, "Target")
            if owner is not server and "node" in whose:
                server.add_audit_reporter(1, "Source", **SETTINGS)
            else:
                server.configure_audit_recipient(RECIPIENT)
                server.configure_audit_reporters([TARGET])
            await owner.start()
            await (owner.stop() if owner is server else owner.close())

    async def test_a_node_with_a_source_refuses_target_audit(self):
        owner = self.node(**SOURCE)
        server = owner.server
        server.add_audit_reporter(1, "Source", **SETTINGS)
        server.add_audit_reporter(2, "Target")
        for reporters in ([TARGET], [{**TARGET, "instance": 1}]):
            with self.assertRaisesRegex(ValueError, "configure_audit_reporters is for target "
                                                    "Audit.*Audit Reporter 1"):
                server.configure_audit_reporters(reporters)
        with self.assertRaisesRegex(ValueError, "configure_audit_recipient is for target Audit"):
            server.configure_audit_recipient(RECIPIENT)
        # Nothing was configured, so the node starts, and starts again.
        async with owner:
            pass
        server.add_audit_reporter(1, "Source", **SETTINGS)
        async with owner:
            pass


if __name__ == "__main__":
    unittest.main()
