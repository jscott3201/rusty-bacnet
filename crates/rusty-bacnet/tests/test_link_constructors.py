"""`BACnetClient` and `BACnetServer` are made by their link's constructor (#2930).

Each class has one per link, `.bip`, `.ipv6`, `.sc` and `.mstp`, and the client
`.router` too. A link's keywords are the ones `BACnetNode`'s constructor for
that link takes, with its defaults; another link's keyword is Python's own
TypeError, so no setting is taken and then ignored. The class itself makes
nothing and names the constructors.
"""
import ast
import asyncio
import inspect
import tempfile
import unittest
import uuid
from pathlib import Path

from link_fixture import REQUIRED, on_link
from rusty_bacnet import (
    BACnetClient, BACnetNode, BACnetRouter, BACnetServer, BacnetTimeoutError,
    BacnetTransportError, BipRouterPort, ForeignDevice, ScReconnect,
)
from sc_client_fixture import ClientScFixture, mtls
from test_node_stub_parity import (
    LINK_DEFAULTS, LINKS, installed_stub, runtime_arg_kinds, stub_arg_kinds, stub_classes,
    stub_method,
)
from test_sc_hub_name_check import pin_of

NEEDS_VALUE = inspect.Parameter.empty
# A node's `.sc` keywords for its Network Port, which a server adds with
# add_sc_network_port() and a client has none of.
PORT_FILES = ("operational_certificate_file", "issuer_certificate_files",
              "certificate_signing_request_file")
PORT_CHANGES = ("port_change_policy", "certificate_storage")
NOT_TAKEN = {BACnetServer: PORT_FILES, BACnetClient: PORT_FILES + PORT_CHANGES}
# What each class takes before its keywords, and its links.
LEADING = {BACnetServer: (3000,), BACnetClient: ()}
CONSTRUCTORS = {BACnetServer: ("bip", "ipv6", "sc", "mstp"),
                BACnetClient: ("bip", "ipv6", "sc", "mstp", "router")}
# The names the link keywords had on the two classes, but the plain ones.
OLD_NAMES = ("transport", "ipv6_interface", "ipv6_device_instance",
             "sc_hub", "sc_vmac", "sc_device_uuid", "sc_ca_cert", "sc_client_cert",
             "sc_client_key", "sc_heartbeat_interval_ms", "sc_heartbeat_timeout_ms",
             "sc_failover_hub", "sc_connect_timeout_ms", "sc_key_exchange",
             "sc_peer_chain_limit", "sc_hub_name_check", "sc_hub_key_pins",
             "sc_authentication", "sc_npdu_per_origin_limit", "sc_control_rate_limit",
             "sc_port_change_policy", "sc_certificate_storage", "mstp_baud", "mstp_mac",
             "mstp_max_master", "mstp_max_info_frames", "mstp_extended_frames", "mstp_echo",
             "mstp_echo_grace_ms", "mstp_transmit_latency_pad_ms", "mstp_usage_timeout_ms",
             "mstp_reply_timeout_ms")


def link_keywords(cls, link):
    """The keywords of `link` that `cls` takes, in order."""
    return [name for name in LINKS[link] if name not in NOT_TAKEN[cls]]


def build(cls, link):
    """`cls`'s constructor for `link` with the least it takes."""
    if link == "router":
        port = BipRouterPort(1, interface="127.0.0.1", port=0)
        router = BACnetRouter([port], application=True)
        return lambda **keywords: cls.router(router, **keywords)
    return lambda **keywords: on_link(cls, link)(*LEADING[cls], **keywords)


def each():
    """Each class with each of its links."""
    return [(cls, link) for cls, links in CONSTRUCTORS.items() for link in links]


class ConstructorTests(unittest.TestCase):
    def test_the_bare_class_makes_nothing_and_names_its_constructors(self):
        for cls, links in CONSTRUCTORS.items():
            for args, keywords in (((), {}), ((3000,), {}), ((3000, "Name"), {"port": 0}),
                                   ((), {"transport": "sc", "sc_hub": "wss://hub"})):
                with self.subTest(cls=cls.__name__, args=args, keywords=keywords):
                    with self.assertRaises(TypeError) as caught:
                        cls(*args, **keywords)
                    message = str(caught.exception)
                    self.assertTrue(message.startswith(
                        f"{cls.__name__} is made by its link's constructor: "), message)
                    for link in links:
                        self.assertIn(f"{cls.__name__}.{link}(...)", message)

    def test_each_constructor_takes_the_least_it_needs(self):
        for cls, link in each():
            with self.subTest(cls=cls.__name__, link=link):
                self.assertIsInstance(build(cls, link)(), cls)

    def test_a_links_keywords_and_defaults_are_the_nodes(self):
        for cls, link in each():
            node = inspect.signature(getattr(BACnetNode, link)).parameters
            own = inspect.signature(getattr(cls, link)).parameters
            for name in link_keywords(cls, link):
                with self.subTest(cls=cls.__name__, link=link, keyword=name):
                    self.assertEqual(own[name].kind, inspect.Parameter.KEYWORD_ONLY)
                    # A default the signature can't show is `...` on both.
                    self.assertEqual(repr(own[name].default), repr(node[name].default))
                    if link in LINK_DEFAULTS:
                        self.assertEqual(own[name].default, LINK_DEFAULTS[link].get(name))

    def test_the_other_keywords_are_every_constructors(self):
        for cls, links in CONSTRUCTORS.items():
            rest = {}
            for link in links:
                parameters = inspect.signature(getattr(cls, link)).parameters
                # The one keyword that is a client's own on one link: whose
                # VMAC it takes.
                own = {*link_keywords(cls, link), "router"}
                if cls is BACnetClient:
                    own.add("device_instance")
                rest[link] = [(name, repr(parameter.default))
                              for name, parameter in parameters.items() if name not in own]
            for link in links:
                with self.subTest(cls=cls.__name__, link=link):
                    self.assertEqual(rest[link], rest["bip"])

    def test_every_constructor_matches_the_stub(self):
        classes = stub_classes(installed_stub())
        for cls, link in each():
            with self.subTest(cls=cls.__name__, link=link):
                method = stub_method(classes[cls.__name__], link)
                self.assertEqual([ast.unparse(decorator) for decorator in method.decorator_list],
                                 ["classmethod"])
                self.assertEqual(runtime_arg_kinds(getattr(cls, link)), stub_arg_kinds(method))
                self.assertEqual(ast.unparse(method.returns), cls.__name__)

    def test_only_the_instance_and_the_router_are_positional(self):
        for cls, link in each():
            positional = [name for name, kind in runtime_arg_kinds(getattr(cls, link))
                          if kind is not inspect.Parameter.KEYWORD_ONLY]
            with self.subTest(cls=cls.__name__, link=link):
                self.assertEqual(positional, ["device_instance"] if cls is BACnetServer
                                 else ["router"] if link == "router" else [])
        with self.assertRaisesRegex(TypeError, "positional"):
            BACnetServer.bip(3000, "The device's name")
        with self.assertRaisesRegex(TypeError, "positional"):
            BACnetClient.bip("127.0.0.1")

    def test_another_links_keyword_is_a_type_error(self):
        """TLS and hardening settings among them: none is accepted where
        nothing would read it."""
        every = {name for names in LINKS.values() for name in names}
        for cls, link in each():
            taken = set(inspect.signature(getattr(cls, link)).parameters)
            foreign = (every | {"router"} | set(OLD_NAMES)) - set(link_keywords(cls, link))
            foreign.discard("router" if link == "router" else None)
            self.assertEqual(taken & foreign, set(), (cls, link))
            make = build(cls, link)
            for name in sorted(foreign):
                with self.subTest(cls=cls.__name__, link=link, keyword=name):
                    with self.assertRaisesRegex(
                            TypeError, f"unexpected keyword argument '{name}'"):
                        make(**{name: None})

    def test_a_link_names_what_it_needs(self):
        for cls, link in each():
            for name in REQUIRED.get(link, {}):
                given = {key: value for key, value in REQUIRED[link].items() if key != name}
                with self.subTest(cls=cls.__name__, link=link, keyword=name):
                    with self.assertRaisesRegex(
                            TypeError, f"missing 1 required keyword argument: '{name}'"):
                        getattr(cls, link)(*LEADING[cls], **given)

    def test_a_bad_address_is_refused_at_construction(self):
        """Without a start, and as a ValueError (#2930): the start raised a
        RuntimeError for each."""
        for cls in CONSTRUCTORS:
            with self.subTest(cls=cls.__name__):
                with self.assertRaisesRegex(ValueError, "^invalid broadcast_address"):
                    build(cls, "bip")(broadcast_address="10.0.0")
                with self.assertRaisesRegex(ValueError, "^invalid IPv6 interface"):
                    build(cls, "ipv6")(interface="::nowhere")

    def test_a_vmac_of_another_length_is_refused_at_construction(self):
        for cls in CONSTRUCTORS:
            with self.subTest(cls=cls.__name__):
                with self.assertRaisesRegex(RuntimeError, "^vmac must be exactly 6 bytes"):
                    build(cls, "sc")(vmac=b"\x02")
                with self.assertRaisesRegex(ValueError, "heartbeat"):
                    build(cls, "sc")(heartbeat_interval_ms=0)

    def test_a_clients_instance_is_the_b_ipv6_links_own(self):
        BACnetClient.ipv6(interface="::")
        BACnetClient.ipv6(interface="::", device_instance=4322,
                          foreign_device=ForeignDevice("::1"))
        for link in ("bip", "sc", "mstp", "router"):
            with self.subTest(link=link), self.assertRaisesRegex(
                    TypeError, "unexpected keyword argument 'device_instance'"):
                build(BACnetClient, link)(device_instance=4322)


class ServerStartTests(unittest.IsolatedAsyncioTestCase):
    async def test_a_file_or_port_that_cannot_be_opened_fails_the_awaited_start(self):
        """Not the call: start() returns, and awaiting it raises (#2930)."""
        missing = str(Path(tempfile.gettempdir()) / f"rusty-bacnet-{uuid.uuid4()}" / "missing")
        for server, error, message in (
                (BACnetServer.sc(1, hub="wss://localhost:1", vmac=b"\x02" * 6,
                                 device_uuid=b"\x01" * 16, ca_cert=missing,
                                 client_cert=missing, client_key=missing),
                 RuntimeError, "^TLS config error"),
                (BACnetServer.mstp(1, serial_port=missing),
                 BacnetTransportError, "Serial open failed")):
            with self.subTest(server=message):
                start = server.start()
                with self.assertRaisesRegex(error, message):
                    await asyncio.wait_for(start, 10)


class ScSettingsReachTheLinkTests(ClientScFixture):
    """What `.sc` takes decides the dial, on a client and on a server."""

    def device(self, cls, url, **overrides):
        settings = dict(hub=url, vmac=b"\x02\0\0\0\0\x04", device_uuid=mtls.SERVER_UUID,
                        ca_cert=self.path("site.pem"), client_cert=self.path("server.pem"),
                        client_key=self.path("server.key")) | overrides
        made = cls.sc(*LEADING[cls], **settings)
        self.addAsyncCleanup(self.stop_server, made)
        return made

    async def enter(self, made):
        start = made.start if isinstance(made, BACnetServer) else made.__aenter__
        await asyncio.wait_for(start(), 10)

    async def running_hub(self, **overrides):
        hub = self.hub(**overrides)
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 5)
        return hub

    async def test_each_tls_setting_shows_in_the_connection(self):
        hub = await self.running_hub()
        settings = dict(key_exchange="classical-only", peer_chain_limit=2,
                        hub_key_pins=[pin_of(self.path("hub.pem"))])
        names = ("key_exchange_policy", "key_exchange_kind", "peer_chain_limit",
                 "authentication_policy", "key_pin")
        for cls in CONSTRUCTORS:
            for given, shown in (
                    ({}, ("prefer-hybrid", "hybrid", 4, "any-supported", "none-set")),
                    (settings, ("classical-only", "classical", 2, "any-supported", "matched"))):
                with self.subTest(cls=cls.__name__, given=list(given)):
                    made = self.device(cls, await hub.url(), **given)
                    await self.enter(made)
                    tls = (await made.sc_peer_info()).tls
                    self.assertEqual(tuple(tls[name] for name in names), shown)
                    await self.stop_server(made)

    async def test_the_authentication_policy_decides_the_dial(self):
        # The hub's certificate is an ECDSA one, which the policy refuses.
        hub = await self.running_hub()
        for cls in CONSTRUCTORS:
            with self.subTest(cls=cls.__name__):
                made = self.device(cls, await hub.url(), key_exchange="hybrid-required",
                                   authentication="ml-dsa-required")
                with self.assertRaisesRegex(Exception, "ml-dsa-required"):
                    await self.enter(made)
        self.assertEqual(await hub.sessions(), [])

    async def test_a_server_takes_the_failover_hub(self):
        """The two keywords BACnetServer didn't have (#2930): the primary's
        address refuses the dial, so the server is on the failover hub."""
        gone = await self.running_hub()
        url = await gone.url()
        await self.stop_hub(gone)
        failover = await self.running_hub(vmac=b"\x02\0\0\0\0\x0b", device_uuid=b"\x0b" * 16)
        server = self.device(
            BACnetServer, url, failover_hub=await failover.url(), connect_timeout_ms=3_000,
            reconnect=ScReconnect(initial_delay_ms=50, max_delay_ms=50, max_retries=1))
        await self.enter(server)
        self.assertEqual([session["vmac"] for session in await failover.sessions()],
                         ["02:00:00:00:00:04"])

    async def test_a_server_gives_up_a_dial_at_its_timeout(self):
        async def silent(reader, writer):
            await reader.read()
            writer.close()
        listener = await asyncio.start_server(silent, "127.0.0.1", 0)
        self.addAsyncCleanup(self.close_listener, listener)
        port = listener.sockets[0].getsockname()[1]
        server = self.device(BACnetServer, f"wss://localhost:{port}", connect_timeout_ms=200)
        with self.assertRaisesRegex(BacnetTimeoutError, "timed out after 200ms"):
            await self.enter(server)

    async def close_listener(self, listener):
        listener.close()
        await asyncio.wait_for(listener.wait_closed(), 5)


if __name__ == "__main__":
    unittest.main()
