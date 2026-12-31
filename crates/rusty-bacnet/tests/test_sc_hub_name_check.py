"""The BACnet/SC hub name check and hub key pins (#2855): the keywords, their
refusals, and what a hub dial does with them."""
import asyncio
import base64
import hashlib
import inspect
import unittest

from openssl_fixture import run, site_authority
from rusty_bacnet import (
    BACnetClient, BACnetNode, BACnetRouter, BACnetServer, BacnetError, BacnetTransportError, BipRouterPort,
    ScHub,
)
from sc_client_fixture import ClientScFixture, mtls

ENDPOINT_VMAC = b"\x02\0\0\0\0\x05"
PIN = "spki-sha256:" + "ab" * 32
OTHER_PIN = "spki-sha256:" + "cd" * 32
PIN_FORM = "a BACnet/SC key pin is spki-sha256: followed by 64 hex digits"
REQUIRED = "(this node's hub name check is required)"


def pin_of(path):
    """The pin of a certificate file's key, computed apart from the stack:
    openssl prints the key as a PEM SubjectPublicKeyInfo, whose DER is what
    the pin hashes."""
    public = run(None, "x509", "-in", path, "-noout", "-pubkey")
    body = b"".join(line for line in public.splitlines()
                    if line and not line.startswith(b"-----"))
    return "spki-sha256:" + hashlib.sha256(base64.b64decode(body)).hexdigest()


class HubNameCheckKeywordTests(unittest.TestCase):
    """Construction reads no file and dials nothing."""
    # Each constructor, what its two keywords start with, the name check's
    # default, and the rest of its arguments.
    CASES = (
        (BACnetClient, "sc_", None, dict(
            transport="sc", sc_hub="wss://localhost:1", sc_vmac=b"\x02\0\0\0\0\2",
            sc_device_uuid=b"a" * 16, sc_ca_cert="/no/ca", sc_client_cert="/no/cert",
            sc_client_key="/no/key")),
        (BACnetServer, "sc_", None, dict(
            device_instance=1, transport="sc", sc_hub="wss://localhost:1",
            sc_vmac=b"\x02\0\0\0\0\4", sc_device_uuid=b"b" * 16, sc_ca_cert="/no/ca",
            sc_client_cert="/no/cert", sc_client_key="/no/key")),
        (BACnetNode.sc, "", "required", dict(
            device_instance=1, hub="wss://localhost:1", vmac=ENDPOINT_VMAC,
            ca_cert="/no/ca", client_cert="/no/cert", client_key="/no/key",
            device_uuid=b"c" * 16)),
    )

    def test_each_node_class_takes_the_two_names_and_refuses_anything_else(self):
        for cls, prefix, default, settings in self.CASES:
            with self.subTest(cls=cls.__name__):
                parameters = inspect.signature(cls).parameters
                for keyword, expected in ((prefix + "hub_name_check", default),
                                          (prefix + "hub_key_pins", None)):
                    self.assertEqual(parameters[keyword].kind, inspect.Parameter.KEYWORD_ONLY)
                    self.assertEqual(parameters[keyword].default, expected)
                for name in ("required", "off"):
                    cls(**settings, **{prefix + "hub_name_check": name})
                for name in ("Off", "OFF", "none", "", "on"):
                    with self.assertRaises(ValueError) as caught:
                        cls(**settings, **{prefix + "hub_name_check": name})
                    self.assertEqual(
                        str(caught.exception),
                        f"{prefix}hub_name_check must be 'required' or 'off', got \"{name}\"")

    def test_pins_parse_up_to_eight_never_twice(self):
        eight = [f"spki-sha256:{index:064x}" for index in range(8)]
        for cls, prefix, _, settings in self.CASES:
            with self.subTest(cls=cls.__name__):
                upper = "spki-sha256:" + "AB" * 32
                for pins in ([], [PIN], (PIN, OTHER_PIN), eight, [upper]):
                    cls(**settings, **{prefix + "hub_key_pins": pins})
                cls(**settings, **{prefix + "hub_name_check": "off",
                                   prefix + "hub_key_pins": [PIN]})
                for bad in ("sha256:" + "ab" * 32, PIN[:-1], PIN + "0", "SPKI-SHA256:" + "ab" * 32,
                            PIN[:-1] + "g"):
                    with self.assertRaises(ValueError) as caught:
                        cls(**settings, **{prefix + "hub_key_pins": [PIN, bad]})
                    self.assertEqual(str(caught.exception),
                                     f"{prefix}hub_key_pins[1]: {PIN_FORM}, got \"{bad}\"")
                with self.assertRaises(ValueError) as caught:
                    cls(**settings, **{prefix + "hub_key_pins": eight + [PIN]})
                self.assertIn("at most 8 hub key pins", str(caught.exception))
                with self.assertRaises(ValueError) as caught:
                    cls(**settings, **{prefix + "hub_key_pins": [PIN, OTHER_PIN, PIN]})
                self.assertEqual(str(caught.exception),
                                 f"{prefix}hub_key_pins: the BACnet/SC hub key pin {PIN} is given "
                                 "twice")
                # One string is not a list of pins.
                with self.assertRaises(TypeError):
                    cls(**settings, **{prefix + "hub_key_pins": PIN})

    def test_a_setting_on_another_transport_is_refused(self):
        """Either keyword given off BACnet/SC would do nothing, so any value
        is refused, the default's included; None, the default, is not."""
        port = BipRouterPort(1, interface="127.0.0.1", port=0)
        links = [("bip", {}), ("ipv6", {}), ("mstp", {})]
        router = {"router": BACnetRouter([port], application=True)}
        for cls, settings, transports in (
                (BACnetClient, {}, [*links, ("router", router)]),
                (BACnetServer, {"device_instance": 1}, links)):
            for transport, extra in transports:
                keywords = dict(settings, transport=transport, **extra)
                with self.subTest(cls=cls.__name__, transport=transport):
                    cls(**keywords, sc_hub_name_check=None, sc_hub_key_pins=None)
                    for keyword, value in (("sc_hub_name_check", "required"),
                                           ("sc_hub_name_check", "off"),
                                           ("sc_hub_key_pins", []),
                                           ("sc_hub_key_pins", [PIN])):
                        with self.assertRaises(ValueError) as caught:
                            cls(**keywords, **{keyword: value})
                        self.assertEqual(str(caught.exception),
                                         f"{keyword} applies only to transport='sc'")

    def test_a_hub_takes_neither(self):
        """A hub dials no hub: it has no name check to turn off."""
        parameters = inspect.signature(ScHub).parameters
        for keyword in ("sc_hub_name_check", "sc_hub_key_pins", "hub_name_check",
                        "hub_key_pins"):
            self.assertNotIn(keyword, parameters)


class HubNameCheckTests(ClientScFixture):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        site_authority().provide(cls.root, "elsewhere")

    async def elsewhere_hub(self):
        """A hub whose certificate names only hub.elsewhere.example, dialled
        at 127.0.0.1: everything passes but the name."""
        hub = self.hub(cert=self.path("elsewhere.pem"), key=self.path("elsewhere.key"))
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 5)
        return hub

    async def close_endpoint(self, endpoint):
        await asyncio.wait_for(endpoint.close(), 5)

    async def test_the_default_refuses_a_hub_that_does_not_carry_the_dialled_name(self):
        hub = await self.elsewhere_hub()
        client = self.client(await hub.url())
        with self.assertRaises(BacnetTransportError) as caught:
            await asyncio.wait_for(client.__aenter__(), 5)
        self.assertIn(REQUIRED, str(caught.exception))

    async def test_with_the_check_off_each_class_connects_and_reports_it(self):
        hub = await self.elsewhere_hub()
        url = await hub.url()
        client = self.client(url, sc_hub_name_check="off")
        await asyncio.wait_for(client.__aenter__(), 5)
        tls = (await client.sc_peer_info()).tls
        self.assertEqual((tls["peer_name"], tls["key_pin"]), ("not-matched", "none-set"))

        server = BACnetServer(
            3000, transport="sc", sc_hub=url, sc_vmac=b"\x02\0\0\0\0\4",
            sc_device_uuid=mtls.SERVER_UUID, sc_ca_cert=self.path("site.pem"),
            sc_client_cert=self.path("server.pem"), sc_client_key=self.path("server.key"),
            sc_hub_name_check="off")
        self.addAsyncCleanup(self.stop_server, server)
        await asyncio.wait_for(server.start(), 5)
        endpoint = BACnetNode.sc(
            device_instance=4105, hub=url, vmac=ENDPOINT_VMAC,
            ca_cert=self.path("site.pem"), client_cert=self.path("server.pem"),
            client_key=self.path("server.key"), device_uuid=b"\x5e" * 16,
            hub_name_check="off")
        self.addAsyncCleanup(self.close_endpoint, endpoint)
        await asyncio.wait_for(endpoint.start(), 10)
        self.assertEqual(len(await hub.sessions()), 3)

    async def test_a_pin_is_checked_beside_the_name_and_never_instead_of_the_chain(self):
        hub = await self.elsewhere_hub()
        url = await hub.url()
        own = pin_of(self.path("elsewhere.pem"))
        # Pinned to the hub's own key: taken with the check off.
        pinned = self.client(url, sc_hub_name_check="off", sc_hub_key_pins=[OTHER_PIN, own])
        await asyncio.wait_for(pinned.__aenter__(), 5)
        tls = (await pinned.sc_peer_info()).tls
        self.assertEqual((tls["peer_name"], tls["key_pin"]), ("not-matched", "matched"))

        # A pin that is not the hub's: refused, naming the key presented,
        # which is what openssl computes from the certificate file.
        missed = self.client(url, sc_hub_name_check="off", sc_hub_key_pins=[OTHER_PIN],
                             sc_vmac=b"\x02\0\0\0\0\7", sc_device_uuid=b"\x07" * 16)
        with self.assertRaises(BacnetTransportError) as caught:
            await asyncio.wait_for(missed.__aenter__(), 5)
        self.assertIn(f"its key ({own}) matches none of this node's 1 hub key pins",
                      str(caught.exception))

        # A pin does not stand in for the name: with the check on, the
        # pinned hub is still refused for its name.
        named = self.client(url, sc_hub_key_pins=[own], sc_vmac=b"\x02\0\0\0\0\x08",
                            sc_device_uuid=b"\x08" * 16)
        with self.assertRaises(BacnetTransportError) as caught:
            await asyncio.wait_for(named.__aenter__(), 5)
        self.assertIn(REQUIRED, str(caught.exception))

        # Nor for the chain: a hub the site CA did not issue is refused
        # with the check off and its own key pinned.
        foreign = self.hub(cert=self.path("wrong.pem"), key=self.path("wrong.key"),
                           vmac=b"\x02\0\0\0\0\x0a", device_uuid=b"\x0a" * 16)
        self.addAsyncCleanup(self.stop_hub, foreign)
        await asyncio.wait_for(foreign.start(), 5)
        stranger = self.client(await foreign.url(), sc_hub_name_check="off",
                               sc_hub_key_pins=[pin_of(self.path("wrong.pem"))],
                               sc_vmac=b"\x02\0\0\0\0\x09", sc_device_uuid=b"\x09" * 16)
        with self.assertRaises(BacnetError) as caught:
            await asyncio.wait_for(stranger.__aenter__(), 5)
        self.assertNotIn("hub key pins", str(caught.exception))


if __name__ == "__main__":
    unittest.main()
