"""The BACnet/SC authentication policy keyword and what both ends report (#2872)."""
import asyncio
import inspect
import unittest

from rusty_bacnet import (
    BACnetClient, BACnetRouter, BACnetServer, BacnetTransportError, BipRouterPort, ScEndpoint,
    ScHub,
)
from openssl_fixture import LEAF_EXTENSIONS, OpenSslError, run
from sc_client_fixture import ClientScFixture, mtls

POLICIES = ("any-supported", "ml-dsa-required")
REQUIRED = "ml-dsa-required"
HYBRID_REQUIRED = "hybrid-required"
NEVER_LOWER = "A failed handshake is never by itself a reason to lower the policy."
ENDPOINT_VMAC = b"\x02\0\0\0\0\x05"


class AuthenticationKeywordTests(unittest.TestCase):
    """Construction reads no file and dials nothing."""
    # Each class, its keyword, the key-exchange keyword it is paired with,
    # its default, and settings for BACnet/SC.
    CASES = (
        (BACnetClient, "sc_authentication", "sc_key_exchange", None, dict(
            transport="sc", sc_hub="wss://localhost:1", sc_vmac=b"\x02\0\0\0\0\2",
            sc_device_uuid=b"a" * 16, sc_ca_cert="/no/ca", sc_client_cert="/no/cert",
            sc_client_key="/no/key")),
        (BACnetServer, "sc_authentication", "sc_key_exchange", None, dict(
            device_instance=1, transport="sc", sc_hub="wss://localhost:1",
            sc_vmac=b"\x02\0\0\0\0\4", sc_device_uuid=b"b" * 16, sc_ca_cert="/no/ca",
            sc_client_cert="/no/cert", sc_client_key="/no/key")),
        (ScEndpoint, "sc_authentication", "sc_key_exchange", "any-supported", dict(
            device_instance=1, sc_hub="wss://localhost:1", sc_vmac=ENDPOINT_VMAC,
            sc_ca_cert="/no/ca", sc_client_cert="/no/cert", sc_client_key="/no/key",
            sc_device_uuid=b"c" * 16)),
        (ScHub, "authentication", "key_exchange", "any-supported", dict(
            listen="127.0.0.1:0", cert="/no/cert", key="/no/key", vmac=mtls.HUB_VMAC,
            ca_cert="/no/ca", device_uuid=mtls.HUB_UUID)),
    )

    def test_every_sc_class_takes_the_two_names_and_refuses_any_other(self):
        for cls, keyword, key_exchange, default, settings in self.CASES:
            with self.subTest(cls=cls.__name__):
                parameter = inspect.signature(cls).parameters[keyword]
                self.assertEqual(parameter.kind, inspect.Parameter.KEYWORD_ONLY)
                self.assertEqual(parameter.default, default)
                cls(**settings, **{keyword: "any-supported"})
                cls(**settings, **{keyword: REQUIRED, key_exchange: HYBRID_REQUIRED})
                for wrong in ("ml-dsa", "ML-DSA-Required", "", "ml_dsa_required"):
                    with self.assertRaises(ValueError) as caught:
                        cls(**settings, **{keyword: wrong})
                    message = str(caught.exception)
                    self.assertTrue(message.startswith(f"{keyword} must be one of"), message)
                    for policy in POLICIES:
                        self.assertIn(f"'{policy}'", message)
                if default is None:
                    cls(**settings, **{keyword: None})
                else:
                    with self.assertRaises(TypeError):
                        cls(**settings, **{keyword: None})

    def test_ml_dsa_required_needs_hybrid_required(self):
        for cls, keyword, key_exchange, _, settings in self.CASES:
            for given, named in (({}, "prefer-hybrid"),
                                 ({key_exchange: "prefer-hybrid"}, "prefer-hybrid"),
                                 ({key_exchange: "classical-only"}, "classical-only")):
                with self.subTest(cls=cls.__name__, key_exchange=given):
                    with self.assertRaises(ValueError) as caught:
                        cls(**settings, **given, **{keyword: REQUIRED})
                    self.assertEqual(
                        str(caught.exception),
                        f"{keyword}='ml-dsa-required' needs {key_exchange}='hybrid-required', "
                        f"got {key_exchange}='{named}'")
                    # The default pairs with every key-exchange policy.
                    cls(**settings, **given, **{keyword: "any-supported"})


class AuthenticationOffScTests(unittest.TestCase):
    """A policy given off BACnet/SC would do nothing, so either name is
    refused, the default's included; None, the default, is not."""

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
                    cls(**keywords, sc_authentication=None)
                    with self.assertRaises(ValueError) as caught:
                        cls(**keywords, sc_authentication="any-supported")
                    self.assertEqual(str(caught.exception),
                                     "sc_authentication applies only to transport='sc'")
                    # Never accepted: the pairing or the transport refuses it.
                    with self.assertRaises(ValueError):
                        cls(**keywords, sc_authentication=REQUIRED)
                    with self.assertRaisesRegex(ValueError, "must be one of"):
                        cls(**keywords, sc_authentication="ml-dsa")


class MlDsaAuthenticationTests(ClientScFixture):
    """A live ML-DSA-65 site: its own CA, a hub and a node certificate, made
    with the `openssl` CLI, which signs ML-DSA from 3.5 on. Skipped where
    the installed one does not."""

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        try:
            run(cls.root, "req", "-x509", "-newkey", "mldsa65", "-nodes", "-days", "2",
                "-subj", "/CN=mldsa-site", "-keyout", "mldsa-site.key",
                "-out", "mldsa-site.pem",
                "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign")
        except OpenSslError as error:
            raise unittest.SkipTest(
                f"this openssl makes no ML-DSA-65 key: {str(error).splitlines()[0]}")
        (cls.root / "mldsa-leaf.cnf").write_text(LEAF_EXTENSIONS)
        for name in ("mldsa-hub", "mldsa-node"):
            run(cls.root, "req", "-newkey", "mldsa65", "-nodes", "-subj", f"/CN={name}",
                "-keyout", f"{name}.key", "-out", f"{name}.csr")
            run(cls.root, "x509", "-req", "-in", f"{name}.csr", "-CA", "mldsa-site.pem",
                "-CAkey", "mldsa-site.key", "-CAcreateserial", "-days", "1",
                "-extfile", "mldsa-leaf.cnf", "-extensions", "leaf", "-out", f"{name}.pem")

    def ml_dsa_hub(self, **overrides):
        settings = dict(listen="127.0.0.1:0", cert=self.path("mldsa-hub.pem"),
                        key=self.path("mldsa-hub.key"), vmac=mtls.HUB_VMAC,
                        ca_cert=self.path("mldsa-site.pem"), device_uuid=mtls.HUB_UUID,
                        key_exchange=HYBRID_REQUIRED, authentication=REQUIRED)
        settings.update(overrides)
        hub = ScHub(**settings)
        self.addAsyncCleanup(self.stop_hub, hub)
        return hub

    def ml_dsa_client(self, url, **overrides):
        settings = dict(sc_ca_cert=self.path("mldsa-site.pem"),
                        sc_client_cert=self.path("mldsa-node.pem"),
                        sc_client_key=self.path("mldsa-node.key"),
                        sc_key_exchange=HYBRID_REQUIRED, sc_authentication=REQUIRED)
        settings.update(overrides)
        return self.client(url, **settings)

    async def test_an_ml_dsa_node_connects_to_an_ml_dsa_hub_and_both_report_the_policy(self):
        hub = self.ml_dsa_hub()
        await asyncio.wait_for(hub.start(), 5)
        status = await hub.status()
        self.assertEqual(status["authentication_policy"], REQUIRED)
        self.assertIn("not the default", status["authentication_policy_note"])
        self.assertEqual(status["key_exchange_policy"], HYBRID_REQUIRED)

        client = self.ml_dsa_client(await hub.url())
        await asyncio.wait_for(client.__aenter__(), 10)
        peer = await client.sc_peer_info()
        self.assertEqual(peer.authentication_policy, REQUIRED)
        self.assertEqual(peer.key_exchange_policy, HYBRID_REQUIRED)
        self.assertEqual(peer.key_exchange_kind, "hybrid")
        tls = peer.tls
        self.assertEqual(tls["authentication_policy"], REQUIRED)
        self.assertIn("not the default", tls["authentication_policy_note"])
        self.assertEqual(tls["peer_signature_scheme"], "mldsa65")
        self.assertEqual(tls["leaf"], {"public_key": "ML-DSA-65", "signature": "ML-DSA-65"})

        sessions = await hub.sessions()
        self.assertEqual(len(sessions), 1)
        self.assertEqual(sessions[0]["tls"]["authentication_policy"], REQUIRED)
        self.assertEqual(sessions[0]["tls"]["peer_signature_scheme"], "mldsa65")
        self.assertEqual((await hub.status())["outcomes"]["authentication_refusals"], 0)

    async def test_the_default_reports_any_supported_without_a_note(self):
        hub = self.ml_dsa_hub(key_exchange="prefer-hybrid", authentication="any-supported")
        await asyncio.wait_for(hub.start(), 5)
        status = await hub.status()
        self.assertEqual(status["authentication_policy"], "any-supported")
        self.assertIsNone(status["authentication_policy_note"])
        client = self.ml_dsa_client(await hub.url(), sc_key_exchange=None,
                                    sc_authentication=None)
        await asyncio.wait_for(client.__aenter__(), 10)
        peer = await client.sc_peer_info()
        self.assertEqual(peer.authentication_policy, "any-supported")
        self.assertIsNone(peer.tls["authentication_policy_note"])
        self.assertEqual(peer.tls["peer_signature_scheme"], "mldsa65")

    async def test_classical_files_under_the_policy_are_refused_before_any_dial(self):
        # The site's ECDSA files: the configuration is refused when it is
        # built, by the file that is outside the policy.
        hub = self.ml_dsa_hub(cert=self.path("hub.pem"), key=self.path("hub.key"),
                              ca_cert=self.path("site.pem"))
        with self.assertRaises(Exception) as caught:
            await asyncio.wait_for(hub.start(), 5)
        self.assertIn(REQUIRED, str(caught.exception))

        ml_dsa = self.ml_dsa_hub()
        await asyncio.wait_for(ml_dsa.start(), 5)
        client = self.ml_dsa_client(await ml_dsa.url(), sc_ca_cert=self.path("site.pem"),
                                    sc_client_cert=self.path("client.pem"),
                                    sc_client_key=self.path("client.key"))
        with self.assertRaises(Exception) as caught:
            await asyncio.wait_for(client.__aenter__(), 5)
        self.assertIn(REQUIRED, str(caught.exception))
        self.assertEqual(await ml_dsa.sessions(), [])

    async def test_a_classical_hub_is_refused_with_the_hint(self):
        # An ECDSA hub cannot answer an offer of ML-DSA schemes alone.
        hub = ScHub(listen="127.0.0.1:0", cert=self.path("hub.pem"), key=self.path("hub.key"),
                    vmac=mtls.HUB_VMAC, ca_cert=self.path("site.pem"),
                    device_uuid=mtls.HUB_UUID)
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 5)
        client = self.ml_dsa_client(await hub.url())
        with self.assertRaises(BacnetTransportError) as caught:
            await asyncio.wait_for(client.__aenter__(), 10)
        message = str(caught.exception)
        self.assertIn("Authentication policy ml-dsa-required, with key-exchange policy "
                      "hybrid-required: ", message)
        self.assertIn("ML-DSA-65 or ML-DSA-87", message)
        self.assertTrue(message.endswith(NEVER_LOWER), message)
        self.assertNotIn("any-supported", message)
        self.assertIsNone(caught.exception.sc_key_exchange_failure)
        self.assertEqual(await hub.sessions(), [])

    async def test_a_classical_node_is_refused_and_counted_by_the_hub(self):
        hub = self.ml_dsa_hub()
        await asyncio.wait_for(hub.start(), 5)
        # Default policies and ECDSA files, trusting the hub's ML-DSA CA.
        client = self.client(await hub.url(), sc_ca_cert=self.path("mldsa-site.pem"))
        with self.assertRaises(BacnetTransportError):
            await asyncio.wait_for(client.__aenter__(), 10)
        self.assertEqual(await hub.sessions(), [])
        status = await hub.status()
        self.assertGreaterEqual(status["outcomes"]["authentication_refusals"], 1)


if __name__ == "__main__":
    unittest.main()
