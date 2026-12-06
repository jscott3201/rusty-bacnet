"""Installed-extension observations use independent OpenSSL/hashlib oracles."""
import asyncio
import hashlib
import math
import ssl
import time

import openssl_fixture
from rusty_bacnet import (
    BACnetClient, BACnetServer, BipEndpoint, ScCertificateMetadata, ScEndpoint,
    ScPeerCertificate, ScPeerInfo, ScReconnect,
)
from sc_client_fixture import ClientScFixture, mtls


class ScPeerInfoTests(ClientScFixture):
    async def close_endpoint(self, endpoint):
        await asyncio.wait_for(endpoint.close(), 5)

    async def test_exact_der_metadata_frozen_values_and_no_extra_connection(self):
        hub, _ = await self.serving_hub()
        relay = await self.relay(await hub.url())
        client = self.client(relay.url)
        with self.assertRaisesRegex(RuntimeError, "not started"):
            await client.sc_peer_info()
        await client.__aenter__()
        await relay.next_connection()
        before = time.time()
        peer = await client.sc_peer_info()
        after = time.time()
        self.assertIsInstance(peer, ScPeerInfo)
        observed = peer.observed_at_unix
        self.assertIsInstance(observed, float)
        self.assertTrue(math.isfinite(observed))
        # CPython 3.12 on Windows reads the coarse system clock, while Rust
        # reads its precise counterpart. Allow one reported clock tick plus
        # rounding of the independently converted floating-point timestamps.
        clock_tolerance = time.get_clock_info("time").resolution + 2 * max(
            math.ulp(before), math.ulp(observed), math.ulp(after))
        self.assertLessEqual(before - clock_tolerance, observed)
        self.assertLessEqual(observed, after + clock_tolerance)
        self.assertEqual(peer.server_name, "localhost")
        self.assertEqual(peer.peer_address, relay.url.replace("wss://localhost:", "127.0.0.1:"))
        self.assertEqual(peer.handshake_kind, "full")
        self.assertEqual(peer.protocol_version, "TLSv1_3")
        self.assertTrue(peer.cipher_suite.startswith("TLS13_"))
        self.assertIsInstance(peer.certificates, tuple)
        self.assertEqual(len(peer.certificates), 1)  # root omitted by the fixture
        cert = peer.certificates[0]
        self.assertIsInstance(cert, ScPeerCertificate)
        der = ssl.PEM_cert_to_DER_cert((self.root / "hub.pem").read_text())
        self.assertEqual(cert.der, der)
        self.assertEqual(peer.leaf_sha256, hashlib.sha256(der).digest())
        self.assertIsNone(cert.inspection_error)
        metadata = cert.metadata
        self.assertIsInstance(metadata, ScCertificateMetadata)
        self.assertEqual(metadata.subject, "CN=hub")
        self.assertEqual(metadata.issuer, "CN=site")
        dates = openssl_fixture.run(
            self.root, "x509", "-in", "hub.pem", "-noout", "-dates").decode().splitlines()
        self.assertEqual(metadata.not_before_unix, ssl.cert_time_to_seconds(dates[0].split("=", 1)[1]))
        self.assertEqual(metadata.not_after_unix, ssl.cert_time_to_seconds(dates[1].split("=", 1)[1]))
        self.assertEqual(metadata.public_key_algorithm_oid, "1.2.840.10045.2.1")
        self.assertEqual(metadata.signature_algorithm_oid, "1.2.840.10045.4.3.2")
        self.assertFalse(metadata.text_truncated)
        for value, attribute, replacement in [
            (peer, "connection_id", 1), (peer, "certificates", ()),
            (cert, "der", b"changed"), (metadata, "subject", "changed"),
        ]:
            with self.assertRaises(AttributeError):
                setattr(value, attribute, replacement)
        for value in [peer, cert, metadata]:
            self.assertNotIn("CN=", repr(value))
            self.assertNotIn(der.hex(), repr(value))
        for _ in range(10):
            again = await client.sc_peer_info()
            self.assertEqual(again.connection_id, peer.connection_id)
            self.assertEqual(again.certificates[0].der, der)
        self.assertEqual(len(relay.connections), 1)
        await asyncio.wait_for(client.stop(), 5)
        with self.assertRaisesRegex(RuntimeError, "not started"):
            await client.sc_peer_info()
        # Retained data must not keep the active Hub registration/socket alive.
        async def retired():
            while (await hub.status())["client_count"] != 1:
                await asyncio.sleep(0.01)
        await asyncio.wait_for(retired(), 3)
        self.assertEqual(peer.certificates[0].der, der)
        self.assertEqual(metadata.subject, "CN=hub")

    async def test_rotation_disconnect_and_retained_history(self):
        first_hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, first_hub)
        await first_hub.start()
        relay = await self.relay(await first_hub.url())
        client = self.client(relay.url, reconnect=ScReconnect(
            initial_delay_ms=80, max_delay_ms=80, max_retries=10))
        await client.__aenter__()
        await relay.next_connection()
        old = await client.sc_peer_info()
        relay.pause()
        await relay.disconnect()
        await relay.next_connection()  # fresh TCP, held before TLS/SC admission
        self.assertIsNone(await client.sc_peer_info())
        replacement = self.hub(cert=self.path("server.pem"), key=self.path("server.key"))
        self.addAsyncCleanup(self.stop_hub, replacement)
        await replacement.start()
        relay.resume(await replacement.url())

        async def restored():
            while (peer := await client.sc_peer_info()) is None:
                await asyncio.sleep(0.01)
            return peer
        new = await asyncio.wait_for(restored(), 5)
        self.assertNotEqual(old.connection_id, new.connection_id)
        self.assertEqual(old.peer_address, new.peer_address)  # stable relay, rotated leaf
        self.assertNotEqual(old.leaf_sha256, new.leaf_sha256)
        der = ssl.PEM_cert_to_DER_cert((self.root / "server.pem").read_text())
        self.assertEqual(new.certificates[0].der, der)
        self.assertEqual(new.leaf_sha256, hashlib.sha256(der).digest())
        self.assertEqual(old.certificates[0].metadata.subject, "CN=hub")
        self.assertEqual(new.certificates[0].metadata.subject, "CN=server")
        await client.stop()

    async def test_cancelled_observation_and_concurrent_close_release_leases(self):
        hub, _ = await self.serving_hub()
        client = self.client(await hub.url())
        await client.__aenter__()
        retained = await client.sc_peer_info()
        observation = asyncio.ensure_future(client.sc_peer_info())
        observation.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await observation
        pending = [asyncio.ensure_future(client.sc_peer_info()) for _ in range(32)]
        close = asyncio.ensure_future(client.stop())
        results = await asyncio.wait_for(asyncio.gather(*pending, close, return_exceptions=True), 5)
        self.assertIsNone(results[-1])
        for value in results[:-1]:
            if isinstance(value, Exception):
                self.assertIsInstance(value, RuntimeError)
                self.assertTrue("closing" in str(value) or "not started" in str(value))
            else:
                self.assertEqual(value.connection_id, retained.connection_id)
        self.assertEqual(retained.certificates[0].metadata.subject, "CN=hub")

    async def test_started_non_sc_client_has_explicit_error(self):
        async with BACnetClient("127.0.0.1", 0) as client:
            with self.assertRaisesRegex(RuntimeError, "requires an SC client"):
                await client.sc_peer_info()

    async def test_a_server_and_an_endpoint_read_their_own_hub_connection(self):
        """#2889: what BACnetClient.sc_peer_info() reads, a BACnet/SC server,
        an endpoint and the endpoint's server read of their own link."""
        hub = self.hub()
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 5)
        relay = await self.relay(await hub.url())
        server = BACnetServer(
            3000, transport="sc", sc_hub=relay.url, sc_vmac=b"\x02\0\0\0\0\4",
            sc_device_uuid=mtls.SERVER_UUID, sc_ca_cert=self.path("site.pem"),
            sc_client_cert=self.path("server.pem"), sc_client_key=self.path("server.key"),
            sc_peer_chain_limit=3)
        self.addAsyncCleanup(self.stop_server, server)
        endpoint = ScEndpoint(
            device_instance=4105, sc_hub=relay.url, sc_vmac=b"\x02\0\0\0\0\5",
            sc_ca_cert=self.path("site.pem"), sc_client_cert=self.path("server.pem"),
            sc_client_key=self.path("server.key"), sc_device_uuid=b"\x5e" * 16,
            reconnect=ScReconnect(initial_delay_ms=80, max_delay_ms=80),
            sc_peer_chain_limit=5)
        self.addAsyncCleanup(self.close_endpoint, endpoint)
        for owner in (server, endpoint):
            with self.assertRaisesRegex(RuntimeError, "not started"):
                await owner.sc_peer_info()
        await asyncio.wait_for(server.start(), 5)
        await asyncio.wait_for(endpoint.start(), 10)
        seated = await endpoint.server()

        der = ssl.PEM_cert_to_DER_cert((self.root / "hub.pem").read_text())
        peers = {}
        limits = {"server": 3, "endpoint": 5, "seated": 5}
        for name, owner in (("server", server), ("endpoint", endpoint), ("seated", seated)):
            with self.subTest(owner=name):
                peer = peers[name] = await owner.sc_peer_info()
                self.assertIsInstance(peer, ScPeerInfo)
                self.assertEqual(peer.server_name, "localhost")
                self.assertEqual(peer.certificates[0].der, der)
                self.assertEqual(peer.leaf_sha256, hashlib.sha256(der).digest())
                self.assertEqual(peer.tls["side"], "dialled")
                self.assertEqual(peer.key_exchange_policy, "prefer-hybrid")
                # Each link's own limit, and the hub's P-256 handshake
                # signature on its first, full handshake (#2902, #2904).
                self.assertEqual(peer.tls["peer_chain_limit"], limits[name])
                self.assertEqual(peer.tls["handshake"], "full")
                self.assertEqual(peer.tls["peer_signature_scheme"], "ecdsa_secp256r1_sha256")
        # The endpoint reads the one hub connection its client reads too; the
        # standalone server has its own.
        client = await endpoint.client()
        self.assertEqual(peers["endpoint"].connection_id,
                         (await client.sc_peer_info()).connection_id)
        self.assertNotEqual(peers["server"].connection_id, peers["endpoint"].connection_id)

        # A lost link reads None, and the frozen results keep their data.
        relay.pause()
        await relay.disconnect()

        async def lost(owner):
            while await owner.sc_peer_info() is not None:
                await asyncio.sleep(0.01)
        for owner in (server, endpoint, seated):
            await asyncio.wait_for(lost(owner), 5)
        self.assertEqual(peers["server"].certificates[0].der, der)

        # After a reconnect the endpoint reads the new connection.
        relay.resume()

        async def restored():
            while (peer := await endpoint.sc_peer_info()) is None:
                await asyncio.sleep(0.01)
            return peer
        again = await asyncio.wait_for(restored(), 5)
        self.assertNotEqual(again.connection_id, peers["endpoint"].connection_id)
        self.assertEqual(again.certificates[0].der, der)
        # A resumed reconnect carries no handshake signature; either way the
        # session keeps the endpoint's limit.
        self.assertEqual(again.tls["peer_chain_limit"], 5)
        expected = {"resumed": "not-observed", "full": "ecdsa_secp256r1_sha256"}
        self.assertEqual(again.tls["peer_signature_scheme"], expected[again.tls["handshake"]])
        self.assertEqual(again.connection_id, (await client.sc_peer_info()).connection_id)

        await asyncio.wait_for(server.stop(), 5)
        await asyncio.wait_for(endpoint.close(), 5)
        for owner in (server, endpoint, seated):
            with self.assertRaises(RuntimeError):
                await owner.sc_peer_info()

    async def test_a_started_non_sc_server_has_an_explicit_error(self):
        server = BACnetServer(3001, interface="127.0.0.1", port=0)
        await asyncio.wait_for(server.start(), 5)
        self.addAsyncCleanup(self.stop_server, server)
        with self.assertRaisesRegex(RuntimeError, "requires an SC server"):
            await server.sc_peer_info()
        async with BipEndpoint(3002, interface="127.0.0.1", port=0,
                               broadcast_address="127.0.0.1") as endpoint:
            with self.assertRaisesRegex(RuntimeError, "requires an SC server"):
                await (await endpoint.server()).sc_peer_info()
