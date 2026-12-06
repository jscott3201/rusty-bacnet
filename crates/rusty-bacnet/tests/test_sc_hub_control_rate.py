"""The hub relay's per-client network-layer message limit (#2034).

``ScHub(control_rate_limit=(burst, per_second))`` takes the BACnet/SC
transports' limit and rules, and charges it per client certificate. Raw
stdlib TLS peers against the installed native hub show one certificate's
excess dropped and counted in ``status()["outcomes"]["control_rate_drops"]``
while its APDUs and another certificate's control messages still relay.
The Rust tests pin the timing and the sharing across connections.
"""
import asyncio
import inspect
import ssl

from rusty_bacnet import ScHub

import test_sc_hub_mtls as mtls

A_VMAC = b"\x02\0\0\0\0\x0a"
B_VMAC = b"\x02\0\0\0\0\x0b"
C_VMAC = b"\x02\0\0\0\0\x0c"
CONTROL = b"\x01\x80\x00"  # network-layer message type 0x00; message bit set
APDU = b"\x01\x00\x10\x08"  # Who-Is: message bit clear
HEARTBEAT = b"\x0a\0\xca\xfe"
HEARTBEAT_ACK = b"\x0b\0\xca\xfe"


class HubControlRateConfigTests(mtls.MtlsFixture):
    def make(self, **settings):
        return ScHub("127.0.0.1:0", "/not/a/cert", "/not/a/key", mtls.HUB_VMAC,
                     "/not/a/ca", device_uuid=mtls.HUB_UUID, **settings)

    def test_control_rate_limit_is_checked_before_io(self):
        parameter = inspect.signature(ScHub).parameters["control_rate_limit"]
        self.assertEqual(parameter.kind, inspect.Parameter.KEYWORD_ONLY)
        self.assertIsNone(parameter.default)
        for value in [None, (1, 1), (256, 32), (4096, 1 << 31)]:
            self.make(control_rate_limit=value)  # no credential file is read
        for value in [(0, 1), (1, 0), (4097, 1), (0, 0)]:
            with self.subTest(value=value), self.assertRaisesRegex(
                    ValueError, "control-message rate"):
                self.make(control_rate_limit=value)
        for value in [(-1, 1), (1, 1 << 40)]:
            with self.subTest(value=value), self.assertRaises(OverflowError):
                self.make(control_rate_limit=value)
        for value in [5, ("1", 1)]:
            with self.subTest(value=value), self.assertRaises(TypeError):
                self.make(control_rate_limit=value)
        for value in [(1,), (1, 2, 3)]:
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "length 2"):
                self.make(control_rate_limit=value)


class HubControlRateWireTests(mtls.MtlsFixture):
    async def open_peer(self, address, vmac, uuid, certificate):
        """A registered raw hub connector: TLS, WebSocket upgrade, Connect."""
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_3
        context.load_verify_locations(self.path("site.pem"))
        context.load_cert_chain(self.path(f"{certificate}.pem"), self.path(f"{certificate}.key"))
        reader, writer = await asyncio.wait_for(asyncio.open_connection(
            "127.0.0.1", int(address.rsplit(":", 1)[1]), ssl=context,
            server_hostname="localhost"), 3)
        self.addAsyncCleanup(self.close_raw, writer)
        writer.write(b"GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n"
                     b"Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
                     b"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
                     b"Sec-WebSocket-Protocol: hub.bsc.bacnet.org\r\n\r\n")
        await asyncio.wait_for(writer.drain(), 3)
        response = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 3)
        self.assertTrue(response.startswith(b"HTTP/1.1 101"), response)
        await self.send(writer, b"\x06\0\x22\x33" + vmac + uuid + b"\x05\xc4\x05\xc4")
        self.assertEqual((await self.binary(reader))[:4], b"\x07\0\x22\x33")
        return reader, writer

    async def send(self, writer, *payloads):
        mask = b"\x12\x34\x56\x78"
        for payload in payloads:
            self.assertLess(len(payload), 126)
            writer.write(bytes([0x82, 0x80 | len(payload)]) + mask +
                         bytes(value ^ mask[i % 4] for i, value in enumerate(payload)))
        await asyncio.wait_for(writer.drain(), 3)

    async def binary(self, reader):
        header = await asyncio.wait_for(reader.readexactly(2), 3)
        self.assertEqual(header[0], 0x82)
        self.assertLess(header[1], 126)  # short, unmasked hub frame
        return await asyncio.wait_for(reader.readexactly(header[1]), 3)

    async def relayed(self, peer):
        """The NPDU frames `peer` receives before the answer to its heartbeat,
        as (message id, origin VMAC, NPDU)."""
        reader, writer = peer
        await self.send(writer, HEARTBEAT)
        frames = []
        while (frame := await self.binary(reader)) != HEARTBEAT_ACK:
            self.assertEqual(frame[:2], b"\x01\x08", frame)  # NPDU with an origin
            frames.append((int.from_bytes(frame[2:4], "big"), frame[4:10], frame[10:]))
        return frames

    @staticmethod
    def npdu(message_id, dest, payload):
        return b"\x01\x04" + message_id.to_bytes(2, "big") + dest + payload

    async def test_one_clients_excess_is_dropped_and_counted_while_others_relay(self):
        hub = ScHub("127.0.0.1:0", self.path("hub.pem"), self.path("hub.key"), mtls.HUB_VMAC,
                    self.path("site.pem"), device_uuid=mtls.HUB_UUID,
                    control_rate_limit=(2, 1))
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        address = await hub.address()
        # The budget is per certificate: c presents another one than a.
        a = await self.open_peer(address, A_VMAC, b"\xaa" * 16, "client")
        b = await self.open_peer(address, B_VMAC, b"\xbb" * 16, "server")
        c = await self.open_peer(address, C_VMAC, b"\xcc" * 16, "server")

        # A burst of 2 refilling at 1 a second: of six sent in one write, 4
        # are over budget, 3 if a refill lands while they are read.
        await self.send(a[1], *(self.npdu(i, B_VMAC, CONTROL) for i in range(6)))
        await self.send(a[1], *(self.npdu(10 + i, B_VMAC, APDU) for i in range(4)))
        self.assertEqual(await self.relayed(a), [])
        frames = await self.relayed(b)
        control = [frame for frame in frames if frame[2] == CONTROL]
        self.assertIn(len(control), (2, 3), frames)
        self.assertEqual(control, [(i, A_VMAC, CONTROL) for i in range(len(control))])
        # APDUs are never charged.
        self.assertEqual([frame for frame in frames if frame[2] == APDU],
                         [(10 + i, A_VMAC, APDU) for i in range(4)])
        outcomes = (await hub.status())["outcomes"]
        self.assertEqual(outcomes["control_rate_drops"], 6 - len(control))
        self.assertEqual(outcomes["unicast_no_target"], 0)

        # Another certificate has its own budget.
        await self.send(c[1], *(self.npdu(20 + i, B_VMAC, CONTROL) for i in range(2)))
        self.assertEqual(await self.relayed(c), [])
        self.assertEqual(await self.relayed(b), [(20, C_VMAC, CONTROL), (21, C_VMAC, CONTROL)])
        self.assertEqual((await hub.status())["outcomes"]["control_rate_drops"],
                         6 - len(control))
