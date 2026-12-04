"""A WebSocket upgrade the hub refuses is counted in its status (#2888).

Raw stdlib TLS peers against the installed native hub: a request for the
direct-connection subprotocol gets 400 and counts once in
``status()["outcomes"]["websocket_upgrade_refusals"]``; a valid upgrade does
not count. The Rust tests cover every refusal reason.
"""
import asyncio
import ssl

import test_sc_hub_mtls as mtls

REQUEST = (b"GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n"
           b"Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
           b"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
           b"Sec-WebSocket-Protocol: %s\r\n\r\n")


class HubUpgradeRefusalTests(mtls.MtlsFixture):
    async def upgrade(self, address, subprotocol):
        """Send an upgrade request offering `subprotocol`; return the answer's
        status line and headers. A refused peer then reads until the hub ends
        the connection, which it does after counting the refusal."""
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_3
        context.load_verify_locations(self.path("site.pem"))
        context.load_cert_chain(self.path("client.pem"), self.path("client.key"))
        reader, writer = await asyncio.wait_for(asyncio.open_connection(
            "127.0.0.1", int(address.rsplit(":", 1)[1]), ssl=context,
            server_hostname="localhost"), 3)
        try:
            writer.write(REQUEST % subprotocol)
            await asyncio.wait_for(writer.drain(), 3)
            answer = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 3)
            if not answer.startswith(b"HTTP/1.1 101"):
                try:
                    while await asyncio.wait_for(reader.read(1024), 3):
                        pass
                except (ConnectionResetError, ssl.SSLError):
                    pass  # the hub ends without TLS close_notify
            return answer
        finally:
            await self.close_raw(writer)

    async def refusals(self, hub):
        """The count once the hub has finished with every connection: a
        connection's slot is released after its outcome is counted, so the
        peer's own view of the socket closing is not enough."""
        deadline = asyncio.get_running_loop().time() + 5
        while (status := await hub.status())["handshake_count"] != 0:
            self.assertLess(asyncio.get_running_loop().time(), deadline,
                            "the hub kept a connection slot")
        return status["outcomes"]["websocket_upgrade_refusals"]

    async def test_a_refused_upgrade_is_counted_and_a_valid_one_is_not(self):
        hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 3)
        address = await hub.address()
        self.assertEqual(await self.refusals(hub), 0)

        answer = await self.upgrade(address, b"dc.bsc.bacnet.org")
        self.assertTrue(answer.startswith(b"HTTP/1.1 400"), answer)
        self.assertEqual(await self.refusals(hub), 1)

        answer = await self.upgrade(address, b"hub.bsc.bacnet.org")
        self.assertTrue(answer.startswith(b"HTTP/1.1 101"), answer)
        self.assertEqual(await self.refusals(hub), 1)
