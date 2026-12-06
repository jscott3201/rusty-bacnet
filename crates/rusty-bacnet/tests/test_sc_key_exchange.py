"""The BACnet/SC key-exchange policy keyword and the negotiated TLS report (#2871)."""
import asyncio
import inspect
import unittest

from rusty_bacnet import (
    BACnetClient, BACnetRouter, BACnetServer, BacnetTransportError, BipRouterPort, ScEndpoint,
    ScHub, ScReconnect,
)
from sc_client_fixture import ClientScFixture, mtls

POLICIES = ("prefer-hybrid", "classical-only", "hybrid-required")
HYBRID = "X25519MLKEM768"
ENDPOINT_VMAC = b"\x02\0\0\0\0\x05"
NEVER_LOWER = "A failed handshake is never by itself a reason to lower the policy."
TLS_KEYS = {
    "side", "key_exchange_policy", "key_exchange_policy_note",
    "key_exchange_fips_fallback", "authentication_policy", "authentication_policy_note",
    "key_exchange_group",
    "key_exchange_kind", "tls_version", "cipher_suite", "handshake", "hello_retry", "leaf",
    "leaf_authentication", "presented", "presented_omitted", "peer_name", "key_pin",
    "peer_chain_limit", "peer_signature_scheme",
}


def colons(vmac):
    return ":".join(f"{octet:02x}" for octet in vmac)


class KeyExchangeKeywordTests(unittest.TestCase):
    """Construction reads no file and dials nothing."""
    # Each class, its keyword, its default, and settings for BACnet/SC. The
    # classes that also run other transports default to None, so a policy
    # given off BACnet/SC can be refused (KeyExchangeOffScTests).
    CASES = (
        (BACnetClient, "sc_key_exchange", None, dict(
            transport="sc", sc_hub="wss://localhost:1", sc_vmac=b"\x02\0\0\0\0\2",
            sc_device_uuid=b"a" * 16, sc_ca_cert="/no/ca", sc_client_cert="/no/cert",
            sc_client_key="/no/key")),
        (BACnetServer, "sc_key_exchange", None, dict(
            device_instance=1, transport="sc", sc_hub="wss://localhost:1",
            sc_vmac=b"\x02\0\0\0\0\4", sc_device_uuid=b"b" * 16, sc_ca_cert="/no/ca",
            sc_client_cert="/no/cert", sc_client_key="/no/key")),
        (ScEndpoint, "sc_key_exchange", "prefer-hybrid", dict(
            device_instance=1, sc_hub="wss://localhost:1", sc_vmac=ENDPOINT_VMAC,
            sc_ca_cert="/no/ca", sc_client_cert="/no/cert", sc_client_key="/no/key",
            sc_device_uuid=b"c" * 16)),
        (ScHub, "key_exchange", "prefer-hybrid", dict(
            listen="127.0.0.1:0", cert="/no/cert", key="/no/key", vmac=mtls.HUB_VMAC,
            ca_cert="/no/ca", device_uuid=mtls.HUB_UUID)),
    )

    def test_every_sc_class_takes_the_three_names_and_refuses_any_other(self):
        for cls, keyword, default, settings in self.CASES:
            with self.subTest(cls=cls.__name__):
                parameter = inspect.signature(cls).parameters[keyword]
                self.assertEqual(parameter.kind, inspect.Parameter.KEYWORD_ONLY)
                self.assertEqual(parameter.default, default)
                for policy in POLICIES:
                    cls(**settings, **{keyword: policy})
                for wrong in ("hybrid", "Prefer-Hybrid", "", "classical_only"):
                    with self.assertRaises(ValueError) as caught:
                        cls(**settings, **{keyword: wrong})
                    message = str(caught.exception)
                    self.assertTrue(message.startswith(f"{keyword} must be one of"), message)
                    for policy in POLICIES:
                        self.assertIn(f"'{policy}'", message)
                if default is None:
                    # None is the default policy on BACnet/SC; the dial
                    # tests read "prefer-hybrid" back from a default client.
                    cls(**settings, **{keyword: None})
                else:
                    with self.assertRaises(TypeError):
                        cls(**settings, **{keyword: None})


class KeyExchangeOffScTests(unittest.TestCase):
    """A policy given off BACnet/SC would do nothing, so any name is
    refused, the default's included, as the other SC-only keywords are;
    None, the default, is not. Every transport the classes take besides
    'sc' is covered: B/IP, B/IPv6, MS/TP and a router's application."""

    def test_a_policy_on_another_transport_is_refused(self):
        port = BipRouterPort(1, interface="127.0.0.1", port=0)
        for cls, settings, application in (
                (BACnetClient, {}, "client"),
                (BACnetServer, {"device_instance": 1}, "client_and_server")):
            router = {"router": BACnetRouter([port], application=application)}
            for transport, extra in (("bip", {}), ("ipv6", {}), ("mstp", {}),
                                     ("router", router)):
                keywords = dict(settings, transport=transport, **extra)
                with self.subTest(cls=cls.__name__, transport=transport):
                    cls(**keywords)
                    cls(**keywords, sc_key_exchange=None)
                    for policy in POLICIES:
                        with self.assertRaises(ValueError) as caught:
                            cls(**keywords, sc_key_exchange=policy)
                        self.assertEqual(str(caught.exception),
                                         "sc_key_exchange applies only to transport='sc'")
                    # A name that is none of the three is refused first.
                    with self.assertRaisesRegex(ValueError, "must be one of"):
                        cls(**keywords, sc_key_exchange="hybrid")


class KeyExchangeTests(ClientScFixture):
    def sc_hub(self, **overrides):
        settings = dict(listen="127.0.0.1:0", cert=self.path("hub.pem"),
                        key=self.path("hub.key"), vmac=mtls.HUB_VMAC,
                        ca_cert=self.path("site.pem"), device_uuid=mtls.HUB_UUID)
        settings.update(overrides)
        hub = ScHub(**settings)
        self.addAsyncCleanup(self.stop_hub, hub)
        return hub

    async def close_endpoint(self, endpoint):
        await asyncio.wait_for(endpoint.close(), 5)

    async def test_the_default_negotiates_a_hybrid_and_both_ends_report_it(self):
        hub = self.sc_hub()
        with self.assertRaisesRegex(RuntimeError, "not started"):
            await hub.sessions()
        await asyncio.wait_for(hub.start(), 5)
        self.assertEqual(await hub.sessions(), [])
        client = self.client(await hub.url())
        await asyncio.wait_for(client.__aenter__(), 5)

        peer = await client.sc_peer_info()
        # The TLS library's spellings stay as they were.
        self.assertEqual(peer.protocol_version, "TLSv1_3")
        self.assertTrue(peer.cipher_suite.startswith("TLS13_"))
        self.assertEqual(peer.key_exchange_group, HYBRID)
        self.assertEqual(peer.key_exchange_kind, "hybrid")
        self.assertEqual(peer.key_exchange_policy, "prefer-hybrid")
        self.assertIn(peer.hello_retry, (False, True))
        tls = peer.tls
        self.assertIs(type(tls), dict)
        self.assertEqual(set(tls), TLS_KEYS)
        self.assertEqual(tls["side"], "dialled")
        self.assertEqual(tls["key_exchange_policy"], "prefer-hybrid")
        self.assertIsNone(tls["key_exchange_policy_note"])
        self.assertIs(tls["key_exchange_fips_fallback"], False)
        # The authentication policy the dial ran under (#2872).
        self.assertEqual(peer.authentication_policy, "any-supported")
        self.assertEqual(tls["authentication_policy"], "any-supported")
        self.assertIsNone(tls["authentication_policy_note"])
        self.assertEqual(tls["key_exchange_group"], HYBRID)
        self.assertEqual(tls["key_exchange_kind"], "hybrid")
        self.assertEqual(tls["tls_version"], "TLS 1.3")
        self.assertTrue(tls["cipher_suite"].startswith("TLS_"), tls)
        self.assertEqual(tls["handshake"], "full")
        self.assertEqual(tls["leaf"], {"public_key": "ECDSA P-256",
                                       "signature": "ecdsa-with-SHA256"})
        self.assertEqual(tls["leaf_authentication"], "leaf-classical")
        self.assertEqual((tls["presented"], tls["presented_omitted"]), ([], 0))
        self.assertEqual((tls["peer_name"], tls["key_pin"]), ("matched", "none-set"))
        # The limit the dial was made under and the hub's handshake
        # signature, by its IANA name (#2902, #2904).
        self.assertEqual(tls["peer_chain_limit"], 4)
        self.assertEqual(tls["peer_signature_scheme"], "ecdsa_secp256r1_sha256")

        status = await hub.status()
        self.assertEqual(status["key_exchange_policy"], "prefer-hybrid")
        self.assertIsNone(status["key_exchange_policy_note"])
        self.assertIs(status["key_exchange_fips_fallback"], False)
        self.assertEqual((status["hybrid_sessions"], status["classical_sessions"]), (1, 0))
        self.assertEqual(status["outcomes"]["key_exchange_refusals"], 0)
        sessions = await hub.sessions()
        self.assertEqual(len(sessions), 1)
        session = sessions[0]
        self.assertEqual(set(session), {"vmac", "device_uuid", "peer_address", "tls"})
        self.assertEqual(session["vmac"], "02:00:00:00:00:02")
        self.assertEqual(session["device_uuid"], mtls.CLIENT_UUID.hex())
        self.assertTrue(session["peer_address"].startswith("127.0.0.1:"))
        self.assertEqual(set(session["tls"]), TLS_KEYS)
        self.assertEqual(session["tls"]["side"], "accepted")
        self.assertEqual(session["tls"]["peer_name"], "not-checked")
        self.assertEqual(session["tls"]["key_exchange_group"], HYBRID)
        self.assertEqual(session["tls"]["cipher_suite"], tls["cipher_suite"])
        self.assertEqual(session["tls"]["peer_chain_limit"], 4)
        self.assertEqual(session["tls"]["peer_signature_scheme"], "ecdsa_secp256r1_sha256")

    async def test_each_class_hands_its_policy_to_the_transport(self):
        # The hub sees what every dialler's policy led to: a classical-only
        # client, server and endpoint each end on a classical group.
        hub = self.sc_hub()
        await asyncio.wait_for(hub.start(), 5)
        url = await hub.url()
        client = self.client(url, sc_key_exchange="classical-only")
        await asyncio.wait_for(client.__aenter__(), 5)
        server = BACnetServer(
            3000, transport="sc", sc_hub=url, sc_vmac=b"\x02\0\0\0\0\4",
            sc_device_uuid=mtls.SERVER_UUID, sc_ca_cert=self.path("site.pem"),
            sc_client_cert=self.path("server.pem"), sc_client_key=self.path("server.key"),
            sc_key_exchange="classical-only")
        self.addAsyncCleanup(self.stop_server, server)
        await asyncio.wait_for(server.start(), 5)
        endpoint = ScEndpoint(
            device_instance=4105, sc_hub=url, sc_vmac=ENDPOINT_VMAC,
            sc_ca_cert=self.path("site.pem"), sc_client_cert=self.path("server.pem"),
            sc_client_key=self.path("server.key"), sc_device_uuid=b"\x5e" * 16,
            sc_key_exchange="classical-only")
        self.addAsyncCleanup(self.close_endpoint, endpoint)
        await asyncio.wait_for(endpoint.start(), 10)

        peer = await client.sc_peer_info()
        self.assertEqual(peer.key_exchange_policy, "classical-only")
        self.assertEqual(peer.key_exchange_kind, "classical")
        self.assertNotEqual(peer.key_exchange_group, HYBRID)
        self.assertIn("not the default", peer.tls["key_exchange_policy_note"])
        sessions = await hub.sessions()
        self.assertEqual([session["vmac"] for session in sessions],
                         [colons(b"\x02\0\0\0\0\2"), colons(b"\x02\0\0\0\0\4"),
                          colons(ENDPOINT_VMAC)])
        for session in sessions:
            with self.subTest(vmac=session["vmac"]):
                self.assertEqual(session["tls"]["key_exchange_kind"], "classical")
                # The hub's own policy, not the dialler's.
                self.assertEqual(session["tls"]["key_exchange_policy"], "prefer-hybrid")
        status = await hub.status()
        self.assertEqual((status["hybrid_sessions"], status["classical_sessions"]), (0, 3))

    async def test_the_hub_keyword_reaches_the_listener(self):
        hub = self.sc_hub(key_exchange="classical-only")
        await asyncio.wait_for(hub.start(), 5)
        status = await hub.status()
        self.assertEqual(status["key_exchange_policy"], "classical-only")
        self.assertIn("not the default", status["key_exchange_policy_note"])
        client = self.client(await hub.url())
        await asyncio.wait_for(client.__aenter__(), 5)
        peer = await client.sc_peer_info()
        self.assertEqual(peer.key_exchange_policy, "prefer-hybrid")
        self.assertEqual(peer.key_exchange_kind, "classical")
        self.assertEqual((await hub.sessions())[0]["tls"]["key_exchange_policy"],
                         "classical-only")

    def assert_refusal(self, failure):
        self.assertIs(type(failure), dict)
        self.assertEqual(set(failure), {"kind", "policy", "negotiated", "detail", "hint"})
        self.assertIn(failure["kind"], ("refused-offer", "outside-policy"))
        self.assertEqual(failure["policy"], "hybrid-required")
        hint = failure["hint"]
        self.assertTrue(hint.startswith("Key-exchange policy hybrid-required: "), hint)
        self.assertIn("A station on the network path can cause the same failure", hint)
        self.assertTrue(hint.endswith(NEVER_LOWER), hint)
        for lower in ("classical-only", "prefer-hybrid", "sc_key_exchange"):
            self.assertNotIn(lower, hint)

    async def test_a_refused_dial_raises_with_the_typed_cause_and_the_hint(self):
        hub = self.sc_hub(key_exchange="classical-only")
        await asyncio.wait_for(hub.start(), 5)
        client = self.client(await hub.url(), sc_key_exchange="hybrid-required")
        with self.assertRaises(BacnetTransportError) as caught:
            await asyncio.wait_for(client.__aenter__(), 5)
        error = caught.exception
        self.assert_refusal(error.sc_key_exchange_failure)
        self.assertTrue(str(error).endswith(error.sc_key_exchange_failure["hint"]), str(error))
        self.assertIsNone(error.sc_peer_chain_refusal)
        self.assertEqual(await hub.sessions(), [])

        # Any other failed dial has no such cause.
        other = self.client(await hub.url(), sc_ca_cert=self.path("foreign.pem"),
                            sc_vmac=b"\x02\0\0\0\0\7")
        with self.assertRaises(BacnetTransportError) as caught:
            await asyncio.wait_for(other.__aenter__(), 5)
        self.assertIsNone(caught.exception.sc_key_exchange_failure)
        self.assertNotIn(NEVER_LOWER, str(caught.exception))

    async def test_a_refused_reconnect_reads_the_cause_from_its_event(self):
        first = self.sc_hub()
        await asyncio.wait_for(first.start(), 5)
        relay = await self.relay(await first.url())
        client = self.client(relay.url, sc_key_exchange="hybrid-required",
                             reconnect=ScReconnect(initial_delay_ms=20, max_delay_ms=20))
        await asyncio.wait_for(client.__aenter__(), 5)
        events = await client.connection_events()
        connected = await asyncio.wait_for(events.__anext__(), 10)
        self.assertEqual(connected.kind, "connected")
        self.assertIsNone(connected.key_exchange_failure)

        classical = self.sc_hub(key_exchange="classical-only", vmac=b"\x02\0\0\0\0\x0b",
                                device_uuid=b"\x0b" * 16)
        await asyncio.wait_for(classical.start(), 5)
        relay.resume(await classical.url())
        await relay.disconnect()

        async def refused():
            async for event in events:
                if event.key_exchange_failure is not None:
                    return event
        event = await asyncio.wait_for(refused(), 30)
        self.assertEqual((event.kind, event.cause), ("connect_failed", "tls"))
        self.assert_refusal(event.key_exchange_failure)
        await asyncio.wait_for(client.stop(), 10)


if __name__ == "__main__":
    unittest.main()
