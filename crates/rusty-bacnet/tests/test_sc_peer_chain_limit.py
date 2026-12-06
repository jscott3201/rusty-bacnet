"""The BACnet/SC peer chain limit keyword and its refusals (#2891)."""
import asyncio
import inspect
import unittest
from pathlib import Path

from rusty_bacnet import (
    BACnetClient, BACnetRouter, BACnetServer, BacnetError, BacnetTransportError, BipRouterPort,
    ScEndpoint, ScHub, ScReconnect,
)
from sc_client_fixture import ClientScFixture, mtls

ENDPOINT_VMAC = b"\x02\0\0\0\0\x05"
RANGE = "peer chain limit must be from 1 to 16 certificates, got"


def over(presented, limit):
    return f"presented {presented} certificates, more than this end's limit of {limit}"


class PeerChainLimitKeywordTests(unittest.TestCase):
    """Construction reads no file and dials nothing."""
    # Each class, its keyword, its default, and settings for BACnet/SC. The
    # classes that also run other transports default to None, so a limit
    # given off BACnet/SC can be refused.
    CASES = (
        (BACnetClient, "sc_peer_chain_limit", None, dict(
            transport="sc", sc_hub="wss://localhost:1", sc_vmac=b"\x02\0\0\0\0\2",
            sc_device_uuid=b"a" * 16, sc_ca_cert="/no/ca", sc_client_cert="/no/cert",
            sc_client_key="/no/key")),
        (BACnetServer, "sc_peer_chain_limit", None, dict(
            device_instance=1, transport="sc", sc_hub="wss://localhost:1",
            sc_vmac=b"\x02\0\0\0\0\4", sc_device_uuid=b"b" * 16, sc_ca_cert="/no/ca",
            sc_client_cert="/no/cert", sc_client_key="/no/key")),
        (ScEndpoint, "sc_peer_chain_limit", 4, dict(
            device_instance=1, sc_hub="wss://localhost:1", sc_vmac=ENDPOINT_VMAC,
            sc_ca_cert="/no/ca", sc_client_cert="/no/cert", sc_client_key="/no/key",
            sc_device_uuid=b"c" * 16)),
        (ScHub, "peer_chain_limit", 4, dict(
            listen="127.0.0.1:0", cert="/no/cert", key="/no/key", vmac=mtls.HUB_VMAC,
            ca_cert="/no/ca", device_uuid=mtls.HUB_UUID)),
    )

    def test_every_sc_class_takes_one_to_sixteen_and_refuses_anything_else(self):
        for cls, keyword, default, settings in self.CASES:
            with self.subTest(cls=cls.__name__):
                parameter = inspect.signature(cls).parameters[keyword]
                self.assertEqual(parameter.kind, inspect.Parameter.KEYWORD_ONLY)
                self.assertEqual(parameter.default, default)
                for count in (1, 4, 16):
                    cls(**settings, **{keyword: count})
                # The transport's own range check, and its words.
                for count in (0, 17, 1 << 40):
                    with self.assertRaises(ValueError) as caught:
                        cls(**settings, **{keyword: count})
                    self.assertIn(f"{RANGE} {count}", str(caught.exception))
                with self.assertRaises(OverflowError):
                    cls(**settings, **{keyword: -1})
                with self.assertRaises(TypeError):
                    cls(**settings, **{keyword: "4"})
                if default is None:
                    cls(**settings, **{keyword: None})
                else:
                    with self.assertRaises(TypeError):
                        cls(**settings, **{keyword: None})

    def test_a_limit_on_another_transport_is_refused(self):
        """A limit given off BACnet/SC would do nothing, so any value is
        refused, the default's included; None, the default, is not."""
        port = BipRouterPort(1, interface="127.0.0.1", port=0)
        for cls, settings, application in (
                (BACnetClient, {}, "client"),
                (BACnetServer, {"device_instance": 1}, "client_and_server")):
            router = {"router": BACnetRouter([port], application=application)}
            for transport, extra in (("bip", {}), ("ipv6", {}), ("mstp", {}),
                                     ("router", router)):
                keywords = dict(settings, transport=transport, **extra)
                with self.subTest(cls=cls.__name__, transport=transport):
                    cls(**keywords, sc_peer_chain_limit=None)
                    for count in (1, 4, 16):
                        with self.assertRaises(ValueError) as caught:
                            cls(**keywords, sc_peer_chain_limit=count)
                        self.assertEqual(str(caught.exception),
                                         "sc_peer_chain_limit applies only to transport='sc'")
                    # A value out of range is refused for that first.
                    with self.assertRaisesRegex(ValueError, RANGE):
                        cls(**keywords, sc_peer_chain_limit=0)


class PeerChainLimitTests(ClientScFixture):
    def chain(self, name, extra):
        """A copy of `name`'s certificate file with `extra` certificates after
        the leaf: others from the session, none of which a verifier needs, so
        a chain within the limit still verifies."""
        others = [other for other in ("foreign", "wrong", "expired", "future", "server",
                                      "hub", "client") if other != name][:extra]
        self.assertEqual(len(others), extra)
        path = self.root / f"{name}-and-{extra}-more.pem"
        path.write_text("".join(Path(self.path(f"{part}.pem")).read_text()
                                for part in (name, *others)))
        return str(path)

    def sc_hub(self, **overrides):
        settings = dict(listen="127.0.0.1:0", cert=self.path("hub.pem"),
                        key=self.path("hub.key"), vmac=mtls.HUB_VMAC,
                        ca_cert=self.path("site.pem"), device_uuid=mtls.HUB_UUID)
        settings.update(overrides)
        hub = ScHub(**settings)
        self.addAsyncCleanup(self.stop_hub, hub)
        return hub

    async def refusals(self, hub, expected):
        """The hub counts a refusal after the client has read its alert."""
        for _ in range(500):
            if (await hub.status())["outcomes"]["peer_chain_refusals"] == expected:
                return
            await asyncio.sleep(0.01)
        self.fail(f"the hub never counted {expected} refusals")

    async def close_endpoint(self, endpoint):
        await asyncio.wait_for(endpoint.close(), 5)

    def assert_refusal(self, error, presented, limit):
        """The typed refusal a dial raises with (#2889)."""
        self.assertIsInstance(error, BacnetTransportError)
        refusal = error.sc_peer_chain_refusal
        self.assertIs(type(refusal), dict)
        self.assertEqual(refusal, {"presented": presented, "limit": limit})

    async def test_the_hub_takes_a_chain_of_its_limit_and_counts_a_longer_one(self):
        hub = self.sc_hub()
        await asyncio.wait_for(hub.start(), 5)
        url = await hub.url()
        within = self.client(url, sc_client_cert=self.chain("client", 3))
        await asyncio.wait_for(within.__aenter__(), 5)

        longer = self.client(url, sc_client_cert=self.chain("client", 4),
                             sc_vmac=b"\x02\0\0\0\0\7", sc_device_uuid=b"\x07" * 16)
        with self.assertRaises(BacnetTransportError) as caught:
            await asyncio.wait_for(longer.__aenter__(), 5)
        # Only the refusing end learns the count: this node reads an alert.
        self.assertIsNone(caught.exception.sc_peer_chain_refusal)
        await self.refusals(hub, 1)
        outcomes = (await hub.status())["outcomes"]
        self.assertEqual(outcomes["key_exchange_refusals"], 0)
        sessions = await hub.sessions()
        self.assertEqual(len(sessions), 1)
        # The hub's session keeps the limit it accepted the chain under (#2902).
        self.assertEqual(sessions[0]["tls"]["peer_chain_limit"], 4)

        # A higher limit takes the same chain.
        roomy = self.sc_hub(peer_chain_limit=5, vmac=b"\x02\0\0\0\0\x0b",
                            device_uuid=b"\x0b" * 16)
        await asyncio.wait_for(roomy.start(), 5)
        taken = self.client(await roomy.url(), sc_client_cert=self.chain("client", 4),
                            sc_vmac=b"\x02\0\0\0\0\x08", sc_device_uuid=b"\x08" * 16)
        await asyncio.wait_for(taken.__aenter__(), 5)
        self.assertEqual((await roomy.status())["outcomes"]["peer_chain_refusals"], 0)
        sessions = await roomy.sessions()
        self.assertEqual(len(sessions), 1)
        self.assertEqual(sessions[0]["tls"]["peer_chain_limit"], 5)
        self.assertEqual(sessions[0]["tls"]["peer_signature_scheme"], "ecdsa_secp256r1_sha256")

    async def test_each_class_refuses_a_hub_chain_over_its_own_limit(self):
        # The hub presents itself and one more certificate: two.
        hub = self.sc_hub(cert=self.chain("hub", 1))
        await asyncio.wait_for(hub.start(), 5)
        url = await hub.url()
        client = self.client(url, sc_peer_chain_limit=1)
        with self.assertRaises(BacnetTransportError) as caught:
            await asyncio.wait_for(client.__aenter__(), 5)
        self.assertIn(over(2, 1), str(caught.exception))
        # The typed refusal (#2889), and not a key-exchange refusal.
        self.assert_refusal(caught.exception, 2, 1)
        self.assertIsNone(caught.exception.sc_key_exchange_failure)

        server = BACnetServer(
            3000, transport="sc", sc_hub=url, sc_vmac=b"\x02\0\0\0\0\4",
            sc_device_uuid=mtls.SERVER_UUID, sc_ca_cert=self.path("site.pem"),
            sc_client_cert=self.path("server.pem"), sc_client_key=self.path("server.key"),
            sc_peer_chain_limit=1)
        self.addAsyncCleanup(self.stop_server, server)
        with self.assertRaises(BacnetError) as caught:
            await asyncio.wait_for(server.start(), 5)
        self.assertIn(over(2, 1), str(caught.exception))
        self.assert_refusal(caught.exception, 2, 1)

        endpoint = ScEndpoint(
            device_instance=4105, sc_hub=url, sc_vmac=ENDPOINT_VMAC,
            sc_ca_cert=self.path("site.pem"), sc_client_cert=self.path("server.pem"),
            sc_client_key=self.path("server.key"), sc_device_uuid=b"\x5e" * 16,
            sc_peer_chain_limit=1)
        self.addAsyncCleanup(self.close_endpoint, endpoint)
        with self.assertRaises(BacnetError) as caught:
            await asyncio.wait_for(endpoint.start(), 10)
        self.assertIn(over(2, 1), str(caught.exception))
        self.assert_refusal(caught.exception, 2, 1)

        # The default takes it, and the hub refused nothing.
        default = self.client(url, sc_vmac=b"\x02\0\0\0\0\x09", sc_device_uuid=b"\x09" * 16)
        await asyncio.wait_for(default.__aenter__(), 5)
        self.assertEqual((await hub.status())["outcomes"]["peer_chain_refusals"], 0)

    async def test_a_refused_reconnect_reads_the_refusal_from_its_event(self):
        first = self.sc_hub()
        await asyncio.wait_for(first.start(), 5)
        relay = await self.relay(await first.url())
        client = self.client(relay.url, sc_peer_chain_limit=1,
                             reconnect=ScReconnect(initial_delay_ms=20, max_delay_ms=20))
        await asyncio.wait_for(client.__aenter__(), 5)
        events = await client.connection_events()
        connected = await asyncio.wait_for(events.__anext__(), 10)
        self.assertEqual(connected.kind, "connected")
        self.assertIsNone(connected.peer_chain_refusal)

        # The next hub presents itself and two more certificates.
        longer = self.sc_hub(cert=self.chain("hub", 2), vmac=b"\x02\0\0\0\0\x0b",
                             device_uuid=b"\x0b" * 16)
        await asyncio.wait_for(longer.start(), 5)
        relay.resume(await longer.url())
        await relay.disconnect()

        async def first_tls_failure():
            async for event in events:
                if (event.kind, event.cause) == ("connect_failed", "tls"):
                    return event
        event = await asyncio.wait_for(first_tls_failure(), 10)
        self.assertEqual(event.peer_chain_refusal, {"presented": 3, "limit": 1})
        self.assertIsNone(event.key_exchange_failure)
        await asyncio.wait_for(client.stop(), 10)


if __name__ == "__main__":
    unittest.main()
