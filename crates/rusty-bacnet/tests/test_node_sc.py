"""``BACnetNode.sc`` (#2617) over real TLS: a node on one BACnet/SC hub
connection, through a hub of the test's own.

A BACnet/SC client on the same hub is the peer. The server is
``BACnetServer.bip()``'s: a peer's write is taken by default and denied under
``mutation_policy="read_only"``. The link dials at each start, so a start
that is cancelled, or that ``close()`` meets, while it waits for the hub
gives the objects back.
"""
import asyncio
import unittest

import rusty_bacnet as rb
from rusty_bacnet import BACnetNode, ObjectIdentifier, ObjectType, PropertyIdentifier
from sc_client_fixture import ClientScFixture, mtls

INSTANCE = 2618
DEVICE = ObjectIdentifier(ObjectType.DEVICE, INSTANCE)
AI1 = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
REPORTER = ObjectIdentifier(ObjectType.AUDIT_REPORTER, 1)
P = PropertyIdentifier
VMAC = b"\x02\0\0\0\0\x06"
VMAC_TEXT = "02:00:00:00:00:06"
PORT_1 = ObjectIdentifier(ObjectType.NETWORK_PORT, 1)


def offline(device_instance=1, **overrides):
    """A node never started: construction reads no file and dials nothing,
    so these paths pass."""
    settings = {"hub": "wss://localhost:1", "vmac": VMAC, "device_uuid": b"a" * 16,
                "ca_cert": "/no/ca", "client_cert": "/no/cert", "client_key": "/no/key"}
    settings.update(overrides)
    settings = {name: value for name, value in settings.items() if value is not ...}
    return BACnetNode.sc(device_instance, **settings)


class ScNodeKeywordTests(unittest.TestCase):
    def test_the_links_own_keywords_are_required(self):
        for missing in ("hub", "vmac", "device_uuid", "ca_cert", "client_cert", "client_key"):
            for node in ({}, {"device_instance": None, "silent": True}):
                with self.subTest(missing=missing, node=node):
                    with self.assertRaisesRegex(TypeError, f"required keyword.*'{missing}'"):
                        offline(**node, **{missing: ...})

    def test_another_links_keyword_or_a_prefixed_one_is_a_type_error(self):
        for keyword in ({"sc_hub": "wss://hub"}, {"sc_vmac": VMAC}, {"sc_device_uuid": b"a" * 16},
                        {"sc_failover_hub": "wss://hub"}, {"sc_npdu_per_origin_limit": 1},
                        {"interface": "127.0.0.1"}, {"port": 0}, {"bbmd": None},
                        {"serial_port": "/dev/null"}, {"mac": 3}):
            with self.subTest(keyword=keyword):
                with self.assertRaisesRegex(TypeError, "unexpected keyword"):
                    offline(**keyword)

    def test_the_link_identity_is_taken_as_bytes_or_a_bytearray(self):
        for kind in (bytes, bytearray):
            for node in ({}, {"device_instance": None, "silent": True}):
                with self.subTest(kind=kind, node=node):
                    vmac, uuid = kind(VMAC), kind(b"a" * 16)
                    link = offline(**node, vmac=vmac, device_uuid=uuid)
                    self.assertIn("vmac=" + VMAC.hex(":"), repr(link))
                    # Copied: a bytearray changed later changes nothing.
                    if kind is bytearray:
                        vmac[0] ^= 0xFF
                        self.assertIn("vmac=" + VMAC.hex(":"), repr(link))
        # The other links' Device keyword too.
        for make in (lambda uuid: rb.BACnetNode.bip(1, port=0, device_uuid=uuid),
                     lambda uuid: rb.BACnetNode.mstp(1, serial_port="/no/port", device_uuid=uuid)):
            make(bytearray(b"a" * 16))
            with self.assertRaisesRegex(ValueError, "16 bytes"):
                make(bytearray(b"a"))

    def test_an_error_names_the_keyword_as_it_was_written(self):
        reconnect = rb.ScReconnect()
        for keywords, error, text in (
                ({"vmac": b"\x02"}, RuntimeError, "^vmac must be exactly 6"),
                ({"vmac": bytes(6)}, ValueError, "^vmac must not be UNKNOWN"),
                ({"device_uuid": b"a"}, ValueError, "^device_uuid must be exactly 16"),
                ({"device_uuid": bytes(16)}, ValueError, "^device_uuid must not be all zero"),
                ({"ca_cert": ""}, ValueError, "ca_cert"),
                ({"heartbeat_interval_ms": 1}, ValueError, "^heartbeat_interval_ms"),
                ({"heartbeat_timeout_ms": 30000}, ValueError, "^heartbeat_timeout_ms"),
                ({"failover_hub": "wss://hub"}, ValueError, "^failover_hub requires reconnect"),
                ({"connect_timeout_ms": 0}, ValueError, "^connect_timeout_ms"),
                ({"key_exchange": "none"}, ValueError, "^key_exchange"),
                ({"hub_name_check": "none"}, ValueError, "^hub_name_check"),
                ({"hub_key_pins": ["x"]}, ValueError, "^hub_key_pins"),
                ({"authentication": "none"}, ValueError, "^authentication"),
                ({"authentication": "ml-dsa-required"}, ValueError, "key_exchange"),
                ({"peer_chain_limit": 0}, ValueError, "chain"),
                ({"npdu_per_origin_limit": 0}, ValueError, "per-origin limit"),
                ({"control_rate_limit": (0, 1)}, ValueError, "")):
            for silent in (False, True):
                node = {"device_instance": None, "silent": True} if silent else {}
                with self.subTest(keywords=keywords, silent=silent):
                    with self.assertRaisesRegex(error, text) as raised:
                        offline(**node, **keywords)
                    self.assertNotIn("sc_", str(raised.exception))
        offline(failover_hub="wss://hub", reconnect=reconnect, connect_timeout_ms=500,
                npdu_per_origin_limit=1, control_rate_limit=(1, 1))

    def test_a_silent_node_has_no_device_to_describe(self):
        owner = offline(None, silent=True)
        self.assertIsNone(owner.server)
        self.assertIsNone(owner.device_instance)
        for keyword, value in (("operational_certificate_file", 4194299),
                               ("issuer_certificate_files", (4194300, 4194301)),
                               ("certificate_signing_request_file", 4194302)):
            with self.subTest(keyword=keyword):
                with self.assertRaisesRegex(ValueError, f"{keyword} describes the node's Device"):
                    offline(None, silent=True, **{keyword: value})
                offline(**{keyword: value})
        with self.assertRaisesRegex(ValueError, "File instance 10 is named for two"):
            offline(operational_certificate_file=10, issuer_certificate_files=(10, 11))

    def test_what_a_device_on_secure_connect_can_claim(self):
        # What 24 needs at the start is test_sc_port_claim24.py's.
        for claim in (22, 23, 24):
            self.assertEqual(offline(protocol_revision=claim).protocol_revision, claim)
        with self.assertRaisesRegex(ValueError, "protocol revision 25"):
            offline(protocol_revision=25)
        with self.assertRaisesRegex(ValueError, "registered_network_port needs a B/IP"):
            offline(registered_network_port=1)

    def test_a_binding_is_a_vmac_and_never_the_nodes_own(self):
        source = {"source_audit_reporter": REPORTER, "mutation_policy": "read_only"}
        device = {"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 9)}
        bound = device["object_identifier"]
        offline(**source, audit_recipient=device,
                audit_device_bindings=[(bound, "02:00:00:00:00:0b")])
        for address in ("127.0.0.1:47808", "3"):
            with self.subTest(address=address), self.assertRaises(ValueError):
                offline(**source, audit_recipient=device,
                        audit_device_bindings=[(bound, address)])
        with self.assertRaises(ValueError):
            offline(**source, audit_recipient={"kind": "address", "network_number": 0,
                                               "mac_address": VMAC})


class ScNodeTests(ClientScFixture):
    def node(self, url, device_instance=INSTANCE, **overrides):
        settings = {"hub": url, "vmac": VMAC, "device_uuid": mtls.SERVER_UUID,
                    "ca_cert": self.path("site.pem"), "client_cert": self.path("server.pem"),
                    "client_key": self.path("server.key"), "apdu_timeout_ms": 3000}
        settings.update(overrides)
        owner = BACnetNode.sc(device_instance, **settings)
        self.addAsyncCleanup(self.close_node, owner)
        return owner

    async def close_node(self, owner):
        await asyncio.wait_for(owner.close(), 10)

    async def started_hub(self, **overrides):
        hub = self.hub(**overrides)
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 5)
        return await hub.url()

    async def peer(self, url, **overrides):
        client = self.client(url, apdu_timeout_ms=3000, **overrides)
        await asyncio.wait_for(client.__aenter__(), 10)
        return client

    def assert_holds_ai1(self, owner):
        with self.assertRaisesRegex(ValueError, "duplicate"):
            owner.server.add_analog_input(1, "AI 1")

    async def test_a_peers_write_is_taken_by_default_and_denied_read_only(self):
        url = await self.started_hub()
        peer = await self.peer(url)
        for policy, taken in (({}, True), ({"mutation_policy": "read_only"}, False)):
            owner = self.node(url, **policy)
            # The objects are added again for the second run.
            for run in (1, 2):
                with self.subTest(policy=policy, run=run):
                    owner.server.add_analog_input(1, "AI 1", present_value=float(run))
                    await asyncio.wait_for(owner.start(), 10)
                    self.assertEqual(await owner.local_address(), VMAC_TEXT)
                    self.assertEqual(await peer.read_property(VMAC_TEXT, AI1, P.PRESENT_VALUE),
                                     rb.PropertyValue.real(float(run)))
                    write = peer.write_property(VMAC_TEXT, AI1, P.OUT_OF_SERVICE,
                                                rb.PropertyValue.boolean(True))
                    if taken:
                        await write
                    else:
                        with self.assertRaises(rb.BacnetProtocolError) as denied:
                            await write
                        self.assertEqual(denied.exception.error_code,
                                         rb.ErrorCode.SERVICE_REQUEST_DENIED.to_raw())
                    self.assertEqual(await owner.server.read_property(AI1, P.OUT_OF_SERVICE),
                                     rb.PropertyValue.boolean(taken))
                    await asyncio.wait_for(owner.close(), 10)

    async def test_the_device_has_the_links_uuid_and_network_port(self):
        url = await self.started_hub()
        owner = self.node(url, network_number=7)
        # A second BACnet/SC port of the program's, with this node's VMAC.
        owner.server.add_sc_network_port(2, "Second port", network_number=8)
        await asyncio.wait_for(owner.start(), 10)
        status = await owner.status()
        self.assertEqual((status["transport"], status["local_address"], status["max_apdu"]),
                         ("sc", VMAC_TEXT, 1476))
        uuid = await owner.server.read_property(DEVICE, P.DEVICE_UUID)
        self.assertEqual(uuid.value, mtls.SERVER_UUID)
        # network_port_instance defaults to 1, as on every link.
        for port, number in ((PORT_1, 7), (ObjectIdentifier(ObjectType.NETWORK_PORT, 2), 8)):
            with self.subTest(port=port):
                self.assertEqual((await owner.server.read_property(port, P.NETWORK_NUMBER)).value,
                                 number)
                self.assertEqual((await owner.server.read_property(port, P.MAC_ADDRESS)).value,
                                 VMAC)

    async def test_a_silent_node_reads_and_serves_nothing(self):
        url = await self.started_hub()
        device = self.node(url)
        device.server.add_analog_input(1, "AI 1", present_value=3.0)
        await asyncio.wait_for(device.start(), 10)
        quiet = self.node(url, None, silent=True, vmac=b"\x02\0\0\0\0\x07",
                          device_uuid=mtls.CLIENT_UUID, client_cert=self.path("client.pem"),
                          client_key=self.path("client.key"))
        self.assertIsNone(quiet.server)
        await asyncio.wait_for(quiet.start(), 10)
        self.assertEqual(await quiet.client.read_property(VMAC_TEXT, AI1, P.PRESENT_VALUE),
                         rb.PropertyValue.real(3.0))
        self.assertEqual(await quiet.local_address(), "02:00:00:00:00:07")
        with self.assertRaises(rb.BacnetError):
            await quiet.broadcast_i_am()

    async def test_the_first_subscriber_sees_the_first_connect_of_each_run(self):
        owner = self.node(await self.started_hub())
        client = owner.client
        for run in (1, 2):
            with self.subTest(run=run):
                await asyncio.wait_for(owner.start(), 10)
                # Long after the connect: a call over the link has answered.
                await owner.broadcast_i_am()
                self.assertEqual((await client.connection_status()).state, "connected")
                events = await client.connection_events()
                first = await asyncio.wait_for(events.__anext__(), 10)
                self.assertEqual((first.kind, first.hub, first.hub_vmac),
                                 ("connected", "primary", mtls.HUB_VMAC))
                await asyncio.wait_for(owner.close(), 10)
                with self.assertRaises(StopAsyncIteration):
                    while True:
                        await asyncio.wait_for(events.__anext__(), 10)

    async def test_events_nobody_took_stay_with_their_run(self):
        # Each run reaches another hub, so a connect says whose it is.
        relay = await self.relay(await self.started_hub())
        owner = self.node(relay.url)
        await asyncio.wait_for(owner.start(), 10)
        await asyncio.wait_for(owner.close(), 10)
        second = b"\x02\0\0\0\0\x0b"
        relay.resume(await self.started_hub(vmac=second))
        await asyncio.wait_for(owner.start(), 10)
        events = await owner.client.connection_events()
        await asyncio.wait_for(owner.close(), 10)
        connects = [event.hub_vmac async for event in events if event.kind == "connected"]
        self.assertEqual(connects, [second])

    async def test_a_start_stopped_during_the_dial_gives_the_objects_back(self):
        relay = await self.relay(await self.started_hub())
        owner = self.node(relay.url)
        owner.server.add_analog_input(1, "AI 1", present_value=3.0)
        for how in ("cancelled", "closed"):
            with self.subTest(how=how):
                relay.pause()
                start = asyncio.ensure_future(owner.start())
                # The hub's connection is accepted and goes no further.
                await relay.next_connection()
                if how == "cancelled":
                    start.cancel()
                    with self.assertRaises(asyncio.CancelledError):
                        await start
                await asyncio.wait_for(owner.close(), 10)
                if how == "closed":
                    with self.assertRaisesRegex(RuntimeError,
                                                "^node startup cancelled by close$"):
                        await start
                self.assert_holds_ai1(owner)
                relay.resume()
        await asyncio.wait_for(owner.start(), 10)
        self.assertEqual(await owner.server.read_property(AI1, P.PRESENT_VALUE),
                         rb.PropertyValue.real(3.0))

    async def test_a_close_after_the_open_lets_the_start_return(self):
        # The link is open once the hub reads the Connect-Request: the node
        # is starting, and waits for the hub's answer.
        asked, answer = asyncio.Event(), asyncio.Event()

        async def hub(reader, writer, connect):
            asked.set()
            await answer.wait()
            await self.accept_sc(writer, connect)
            await asyncio.Event().wait()

        owner = self.node(await self.raw_peer(hub))
        owner.server.add_analog_input(1, "AI 1")
        start = asyncio.ensure_future(owner.start())
        await asyncio.wait_for(asked.wait(), 10)
        close = asyncio.ensure_future(owner.close())
        answer.set()
        self.assertIsNone(await asyncio.wait_for(start, 10))
        await asyncio.wait_for(close, 10)
        with self.assertRaisesRegex(RuntimeError, "node not started"):
            await owner.local_address()
        # The run's objects went with it.
        owner.server.add_analog_input(1, "AI 1")

    async def test_a_link_that_does_not_open_gives_the_objects_back(self):
        url = await self.started_hub()
        for overrides, error in (({"ca_cert": self.path("absent.pem")}, "TLS config error"),
                                 ({"hub": "wss://localhost:1"}, "")):
            with self.subTest(overrides=list(overrides)):
                owner = self.node(url, **overrides)
                owner.server.add_analog_input(1, "AI 1")
                with self.assertRaisesRegex((rb.BacnetError, RuntimeError), error):
                    await asyncio.wait_for(owner.start(), 15)
                self.assert_holds_ai1(owner)

    async def test_the_servers_configuration_is_checked_before_a_tls_file_is_read(self):
        owner = self.node("wss://localhost:1", ca_cert=self.path("absent.pem"),
                          reinit_password="secret")
        with self.assertRaisesRegex(rb.BacnetError, "reinit_password needs on_reinitialize"):
            await owner.start()

    async def test_a_start_refused_for_its_configuration_dials_no_hub(self):
        sink = ObjectIdentifier(ObjectType.DEVICE, 2619)
        source = {"mutation_policy": "read_only", "source_audit_reporter": REPORTER,
                  "audit_recipient": {"kind": "device", "object_identifier": sink},
                  "audit_device_bindings": [(sink, "02:00:00:00:00:08")]}
        relay = await self.relay(await self.started_hub())

        async def refused(owner, error, text):
            owner.server.add_analog_input(1, "AI 1")
            with self.assertRaisesRegex(error, text):
                await asyncio.wait_for(owner.start(), 10)
            self.assertEqual(relay.connections, [])
            self.assert_holds_ai1(owner)

        await refused(self.node(relay.url, reinit_password="secret"),
                      rb.BacnetError, "reinit_password needs on_reinitialize")
        owner = self.node(relay.url, **source)
        await refused(owner, ValueError, "Audit Reporter 1, which was not added")
        # The same node, its Reporter added, dials and starts.
        owner.server.add_audit_reporter(1, "Source", audit_level="audit_all",
                                        auditable_operations=1)
        await asyncio.wait_for(owner.start(), 10)
        self.assertEqual(len(relay.connections), 1)
        self.assertIsNone(await owner.server.report_device_reset_local())

    async def test_the_control_rate_limit_reaches_the_link(self):
        # One origin's What-Is-Network-Number messages, through the hub, then
        # a heartbeat whose answer shows the link has taken them. The default
        # takes them all. The limit takes one a second, so it drops some
        # unless the link is as many seconds over reading what one write sent.
        count = 30
        done = asyncio.Event()

        async def hub(reader, writer, connect):
            await self.accept_sc(writer, connect)
            frames = [b"\x01\x08" + (index + 10).to_bytes(2, "big") +
                      b"\x02\0\0\0\0\x04" + b"\x01\x80\x12" for index in range(count)]
            frames.append(b"\x0a\0\x44\x55")
            writer.write(b"".join(bytes([0x82, len(frame)]) + frame for frame in frames))
            await asyncio.wait_for(writer.drain(), 10)
            while (await self.frame(reader, True))[1] != b"\x0b\0\x44\x55":
                pass
            done.set()
            await asyncio.Event().wait()

        url = await self.raw_peer(hub)
        for limit, dropped in ((None, False), ((1, 1), True)):
            with self.subTest(limit=limit):
                done.clear()
                owner = self.node(url, control_rate_limit=limit)
                await asyncio.wait_for(owner.start(), 10)
                await asyncio.wait_for(done.wait(), 10)
                drops = (await owner.client.sc_npdu_drop_counts())["control_rate_drops"]
                self.assertEqual(drops > 0, dropped, drops)
                await self.close_node(owner)


if __name__ == "__main__":
    unittest.main()
