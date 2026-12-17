"""A BACnet/SC device at protocol revision 24 (#2852) over real TLS: peers
may change the certificates it runs on, when its policy lets them.

``BACnetNode.sc`` and ``BACnetServer(transport="sc")`` take the same policy
and storage under two names. Each test's device dials a relay, whose address
stays while the hub behind it changes. The site CA issued the device's
certificate and the first hub's; the foreign CA is the one a peer moves the
device to.
"""
import asyncio
import logging
import os
import sys
import unittest
import uuid

import rusty_bacnet as rb
from openssl_fixture import LEAF_EXTENSIONS, run
from rusty_bacnet import (
    BACnetNode, BACnetServer, ErrorCode, ObjectIdentifier, ObjectType, PropertyIdentifier,
    PropertyValue, ReinitializedState, ScPortChangeContext, ScReconnect,
)
from sc_client_fixture import ClientScFixture, mtls

P = PropertyIdentifier
VMAC = b"\x02\0\0\0\0\x06"
VMAC_TEXT = "02:00:00:00:00:06"
PEER = b"\x02\0\0\0\0\x09"
PORT = ObjectIdentifier(ObjectType.NETWORK_PORT, 1)
# The Files of the port's certificate rows, at their default instances.
OPERATIONAL, ISSUER_1, ISSUER_2, REQUEST = (
    ObjectIdentifier(ObjectType.FILE, instance) for instance in range(4194299, 4194303))
PASSWORD = "open sesame"
MOVED = "moved-device.example"
VALIDATE_CHANGES = 9
SECOND = ScReconnect(initial_delay_ms=1000, max_delay_ms=1000, max_retries=60)

# How each class spells the link's keywords.
NODE = {"policy": "port_change_policy", "storage": "certificate_storage"}
SERVER = {"policy": "sc_port_change_policy", "storage": "sc_certificate_storage"}


# A device that claims 24 starts only on storage that can make a save
# durable, which the certificate file can't be on Windows yet (#3078). The
# Rust tests run the same steps there on a store of their own.
needs_durable_storage = unittest.skipIf(
    sys.platform == "win32", "a start at 24 is refused on Windows (#3078)")


def accept(_request):
    return True


def allow(_context):
    return True


class Said(logging.Handler):
    """The messages of every record it gets."""

    def __init__(self):
        super().__init__()
        self.messages = []

    def emit(self, record):
        self.messages.append(record.getMessage())

    def ignoring(self):
        """The warnings of starts that passed over the configuration."""
        return [said for said in self.messages if "the configured ones are ignored" in said]


def offline_node(device_instance=1, **overrides):
    settings = {"hub": "wss://localhost:1", "vmac": VMAC, "device_uuid": b"a" * 16,
                "ca_cert": "/no/ca", "client_cert": "/no/cert", "client_key": "/no/key"}
    return BACnetNode.sc(device_instance, **(settings | overrides))


def offline_server(**overrides):
    settings = {"transport": "sc", "sc_hub": "wss://localhost:1", "sc_vmac": VMAC,
                "sc_device_uuid": b"a" * 16, "sc_ca_cert": "/no/ca",
                "sc_client_cert": "/no/cert", "sc_client_key": "/no/key"}
    return BACnetServer(1, **(settings | overrides))


class KeywordTests(unittest.TestCase):
    """What the keywords refuse at construction, where nothing is read."""

    def test_a_policy_is_deny_all_or_a_callable(self):
        for build, names in ((offline_node, NODE), (offline_server, SERVER)):
            policy = names["policy"]
            for value, error in (("allow_all", ValueError), (True, TypeError), (3, TypeError)):
                with self.subTest(policy=policy, value=value):
                    with self.assertRaisesRegex(
                            error, f"^{policy} must be 'deny_all' or a callable"):
                        build(protocol_revision=24, **{policy: value})
            for value in (None, "deny_all", allow):
                build(protocol_revision=24, **{policy: value})

    def test_a_policy_nothing_would_ask_is_refused(self):
        for build, names in ((offline_node, NODE), (offline_server, SERVER)):
            policy = names["policy"]
            with self.subTest(policy=policy):
                for claim in ({}, {"protocol_revision": 23}):
                    for value in ("deny_all", allow):
                        with self.assertRaisesRegex(
                                ValueError, f"^{policy} needs protocol_revision=24"):
                            build(**claim, **{policy: value})
                for mutation in ("deny_all", "read_only"):
                    with self.assertRaisesRegex(ValueError, f"^{policy} would never be asked"):
                        build(protocol_revision=24, mutation_policy=mutation, **{policy: allow})
                    build(protocol_revision=24, mutation_policy=mutation, **{policy: "deny_all"})

    def test_the_keywords_belong_to_a_secure_connect_device(self):
        for names, value in ((SERVER["policy"], "deny_all"), (SERVER["policy"], allow),
                             (SERVER["storage"], "/no/storage"), ("reconnect", SECOND)):
            with self.subTest(keyword=names):
                with self.assertRaisesRegex(ValueError, f"{names}.*transport='sc'"):
                    BACnetServer(1, protocol_revision=24, **{names: value})
        for name, value in ((NODE["policy"], "deny_all"), (NODE["storage"], "/no/storage")):
            with self.subTest(silent=name):
                with self.assertRaisesRegex(ValueError, name):
                    offline_node(None, silent=True, **{name: value})
            with self.subTest(link=name), self.assertRaises(TypeError):
                BACnetNode.bip(1, interface="127.0.0.1", **{name: value})

    def test_a_second_port_is_refused_at_24_as_it_is_added(self):
        server = offline_server(protocol_revision=24)
        server.add_sc_network_port(1, "SC port")
        with self.assertRaisesRegex(ValueError, "has a BACnet/SC Network Port already"):
            server.add_sc_network_port(2, "Another")
        # A node has its port without a call.
        with self.assertRaisesRegex(ValueError, "has a BACnet/SC Network Port already"):
            offline_node(protocol_revision=24).server.add_sc_network_port(2, "Another")
        offline_node(protocol_revision=23).server.add_sc_network_port(2, "Another")


class Claim24Tests(ClientScFixture):
    """Devices on a hub behind a relay."""

    async def asyncSetUp(self):
        self.storage = self.path(f"{self._testMethodName}.port")
        (self.root / "both.pem").write_bytes(self.pem("site.pem") + self.pem("foreign.pem"))
        self.first = await self.started_hub(ca_cert=self.path("both.pem"))
        self.link = await self.relay(await self.first.url())

    def pem(self, name):
        return (self.root / name).read_bytes()

    async def started_hub(self, **overrides):
        hub = self.hub(**overrides)
        self.addAsyncCleanup(self.stop_hub, hub)
        await asyncio.wait_for(hub.start(), 5)
        return hub

    async def peer(self, hub):
        """A client of the foreign CA, on `hub` itself."""
        client = self.client(await hub.url(), sc_vmac=PEER, apdu_timeout_ms=3000,
                             sc_ca_cert=self.path("both.pem"),
                             sc_client_cert=self.path("wrong.pem"),
                             sc_client_key=self.path("wrong.key"))
        await asyncio.wait_for(client.__aenter__(), 10)
        return client

    def given(self, names, **overrides):
        """What every device here is given for the claim, under `names`."""
        settings = {"protocol_revision": 24, "reconnect": SECOND, "on_reinitialize": accept,
                    "reinit_password": PASSWORD, names["storage"]: self.storage}
        settings = settings | overrides
        return {name: value for name, value in settings.items() if value is not ...}

    def node(self, **overrides):
        settings = {"hub": self.link.url, "vmac": VMAC, "device_uuid": mtls.SERVER_UUID,
                    "ca_cert": self.path("site.pem"), "client_cert": self.path("server.pem"),
                    "client_key": self.path("server.key")}
        owner = BACnetNode.sc(24, **(settings | self.given(NODE, **overrides)))
        self.addAsyncCleanup(self.close, owner)
        return owner

    def server(self, port=True, **overrides):
        settings = {"transport": "sc", "sc_hub": self.link.url, "sc_vmac": VMAC,
                    "sc_device_uuid": mtls.SERVER_UUID, "sc_ca_cert": self.path("site.pem"),
                    "sc_client_cert": self.path("server.pem"),
                    "sc_client_key": self.path("server.key")}
        owner = BACnetServer(24, **(settings | self.given(SERVER, **overrides)))
        self.addAsyncCleanup(self.close, owner)
        if port:
            owner.add_sc_network_port(1, "SC port")
        return owner

    async def close(self, owner):
        stop = owner.close if isinstance(owner, BACnetNode) else owner.stop
        await asyncio.wait_for(stop(), 10)

    async def eventually(self, what, check):
        async def poll():
            while not await check():
                await asyncio.sleep(0.02)
        try:
            await asyncio.wait_for(poll(), 15)
        except TimeoutError:
            self.fail(f"never: {what}")

    async def connected_from(self, hub):
        """Where the device's connection to `hub` comes from, or None."""
        return next((session["peer_address"] for session in await hub.sessions()
                     if session["vmac"] == VMAC_TEXT), None)

    async def holds(self, peer, file):
        read = await peer.atomic_read_file(VMAC_TEXT, file, "stream", 0, 4096)
        self.assertTrue(read["end_of_file"])
        return read["data"]

    async def put(self, peer, file, octets):
        await peer.atomic_write_file(VMAC_TEXT, file, "stream", 0, octets)

    async def empty(self, peer, file):
        await peer.write_property(VMAC_TEXT, file, P.FILE_SIZE, PropertyValue.unsigned(0))

    async def validate(self, peer):
        await peer.write_property(VMAC_TEXT, PORT, P.COMMAND,
                                  PropertyValue.enumerated(VALIDATE_CHANGES))

    async def activate(self, peer):
        await peer.reinitialize_device(VMAC_TEXT, ReinitializedState.ACTIVATE_CHANGES, PASSWORD)

    async def pending(self, peer):
        return (await peer.read_property(VMAC_TEXT, PORT, P.CHANGES_PENDING)).value

    def renewed(self, name, key="server.key", out="renewed.pem"):
        """The foreign CA's certificate, naming `name` too, for the device's
        own key or the one in `key`."""
        (self.root / "renewed.cnf").write_text(
            LEAF_EXTENSIONS.replace("DNS:localhost", f"DNS:localhost,DNS:{name}"))
        run(self.root, "req", "-new", "-key", key, "-subj", "/CN=renewed",
            "-out", "renewed.csr")
        run(self.root, "x509", "-req", "-in", "renewed.csr", "-CA", "foreign.pem",
            "-CAkey", "foreign.key", "-CAcreateserial", "-days", "1",
            "-extfile", "renewed.cnf", "-extensions", "leaf", "-out", out)
        return self.pem(out)

    def asks_for(self, request, name):
        """Whether `request`, a PEM signing request, asks for `name`, as
        openssl reads it: its signature checked, for the device's own key
        and UUID."""
        (self.root / "served.csr").write_bytes(request)
        shown = run(self.root, "req", "-in", "served.csr", "-noout", "-verify", "-text",
                    "-pubkey").decode().replace("\r\n", "\n")
        key = run(self.root, "pkey", "-in", "server.key", "-pubout").decode()
        self.assertIn(key.replace("\r\n", "\n").strip(), shown)
        self.assertIn(str(uuid.UUID(bytes=mtls.SERVER_UUID)), shown)
        return f"DNS:{name}" in shown

    async def moves_to_the_second_ca(self, build, names):
        """The whole path of a change, on the device `build` makes."""
        asked = []

        def policy(context):
            self.assertIsInstance(context, ScPortChangeContext)
            asked.append(context)
            return context.source_mac == PEER

        device = build(**{names["policy"]: policy})
        await asyncio.wait_for(device.start(), 10)
        peer = await self.peer(self.first)
        given = self.pem("server.pem")
        self.assertEqual(await self.holds(peer, OPERATIONAL), given)
        self.assertEqual(await self.holds(peer, ISSUER_2), b"")
        self.assertTrue(self.asks_for(await self.holds(peer, REQUEST), "localhost"))

        renewed = self.renewed(MOVED)
        await self.empty(peer, OPERATIONAL)
        await self.put(peer, OPERATIONAL, renewed)
        await self.put(peer, ISSUER_2, self.pem("foreign.pem"))
        self.assertTrue(await self.pending(peer))
        await self.validate(peer)
        verdict = await peer.read_property(VMAC_TEXT, PORT, P.COMMAND_VALIDATION_RESULT)
        self.assertEqual(verdict.value["result"],
                         (rb.ErrorClass.OBJECT, ErrorCode.SUCCESS), verdict)
        self.assertFalse(self.asks_for(await self.holds(peer, REQUEST), MOVED))

        before = await self.connected_from(self.first)
        await self.activate(peer)

        async def again():
            return await self.connected_from(self.first) not in (None, before)
        await self.eventually("the device connects again", again)
        self.assertEqual({context.kind for context in asked},
                         {"operational_certificate", "issuer_certificate_2", "command",
                          "activate"})
        activation = asked[-1]
        self.assertEqual(
            (activation.kind, activation.port, set(activation.pending), activation.command),
            ("activate", 1, {"operational_certificate", "issuer_certificate_2"}, None))
        self.assertEqual([context.command for context in asked if context.kind == "command"],
                         [VALIDATE_CHANGES])
        self.assertEqual((activation.provenance, activation.principal), ("relayed_origin", None))
        self.assertNotIn("BEGIN", repr(asked))

        # A hub the device refuses on what it was given, and that refuses
        # the device: a certificate of the foreign CA, whose clients alone
        # it takes.
        second = await self.second_hub()
        self.link.resume(await second.url())
        await self.link.disconnect()

        async def moved():
            return await self.connected_from(second) is not None
        await self.eventually("the device is on the second hub", moved)
        peer = await self.peer(second)
        self.assertEqual(await self.holds(peer, OPERATIONAL), renewed)
        self.assertFalse(await self.pending(peer))
        self.assertTrue(self.asks_for(await self.holds(peer, REQUEST), MOVED))

        # Another run of the program, given the files of the first. Its
        # start dials once, so it joins on what the storage holds.
        await self.close(device)

        async def left():
            return await self.connected_from(second) is None
        await self.eventually("the device left", left)
        device = build(**{names["policy"]: policy})
        await asyncio.wait_for(device.start(), 10)
        self.assertTrue(await moved())
        self.assertEqual(await self.holds(peer, OPERATIONAL), renewed)
        self.assertTrue(self.asks_for(await self.holds(peer, REQUEST), MOVED))
        with open(self.storage, "rb") as stored:
            self.assertNotIn(b"PRIVATE KEY", stored.read())

    @needs_durable_storage
    async def test_a_peer_moves_a_node_to_another_ca(self):
        await self.moves_to_the_second_ca(self.node, NODE)

    @needs_durable_storage
    async def test_a_peer_moves_a_server_to_another_ca(self):
        await self.moves_to_the_second_ca(self.server, SERVER)

    async def second_hub(self):
        """A hub with a certificate of the foreign CA, whose clients alone it
        takes."""
        return await self.started_hub(cert=self.path("wrong.pem"), key=self.path("wrong.key"),
                                      ca_cert=self.path("foreign.pem"))

    async def leaves(self, device, hub):
        await self.close(device)

        async def left():
            return await self.connected_from(hub) is None
        await self.eventually("the device left", left)

    async def the_configuration_runs_until_a_change(self, build, names, prefix=""):
        """A certificate, a CA and a key changed in the configuration run from
        the next start, though every start saves to the storage. Once a change
        is activated the set it made runs instead, and the start says so."""
        said = Said()
        log = logging.getLogger("rusty_bacnet")
        log.addHandler(said)
        self.addCleanup(log.removeHandler, said)

        def given(ca, cert, key="server.key"):
            files = {"ca_cert": ca, "client_cert": cert, "client_key": key}
            return {prefix + name: self.path(file) for name, file in files.items()}

        policy = {names["policy"]: allow}
        device = build(**policy)
        await asyncio.wait_for(device.start(), 10)
        self.assertTrue(os.path.exists(self.storage))
        await self.leaves(device, self.first)

        # The site CA is out of the configuration: its hub is refused.
        renewed = self.renewed("renewed.example")
        moved = given("foreign.pem", "renewed.pem")
        dials = len(self.link.connections)
        with self.assertRaises(rb.BacnetError):
            await asyncio.wait_for(build(**policy, **moved).start(), 15)
        self.assertGreater(len(self.link.connections), dials)
        self.assertIsNone(await self.connected_from(self.first))

        second = await self.second_hub()
        self.link.resume(await second.url())
        peer = await self.peer(second)
        run(self.root, "genpkey", "-algorithm", "EC", "-pkeyopt",
            "ec_paramgen_curve:P-256", "-out", "another.key")
        another = self.renewed("another.example", "another.key", "another.pem")
        new_key = given("foreign.pem", "another.pem", "another.key")
        for what, files, runs in (("the same key", moved, renewed),
                                  ("a new key", new_key, another),
                                  ("the first key again", moved, renewed)):
            with self.subTest(what):
                device = build(**policy, **files)
                await asyncio.wait_for(device.start(), 10)
                self.assertEqual(await self.holds(peer, OPERATIONAL), runs)
                self.assertEqual(await self.holds(peer, ISSUER_1), self.pem("foreign.pem"))
                self.assertEqual(await self.holds(peer, ISSUER_2), b"")
                await self.leaves(device, second)

        device = build(**policy, **moved)
        await asyncio.wait_for(device.start(), 10)
        activated = self.renewed("activated.example", out="activated.pem")
        await self.empty(peer, OPERATIONAL)
        await self.put(peer, OPERATIONAL, activated)
        before = await self.connected_from(second)
        await self.activate(peer)

        async def again():
            return await self.connected_from(second) not in (None, before)
        await self.eventually("the device connects again", again)
        await self.leaves(device, second)

        device = build(**policy, **moved)
        await asyncio.wait_for(device.start(), 10)
        self.assertEqual(await self.holds(peer, OPERATIONAL), activated)

        async def warned():
            return bool(said.ignoring())
        await self.eventually("the start says what it ignores", warned)
        self.assertEqual(len(said.ignoring()), 1, said.messages)
        await self.leaves(device, second)
        with self.assertRaisesRegex(rb.BacnetError, "BACnet/SC port 1: .*clear the port's"):
            await asyncio.wait_for(build(**policy, **new_key).start(), 10)

    @needs_durable_storage
    async def test_a_node_runs_its_configuration_until_a_change(self):
        await self.the_configuration_runs_until_a_change(self.node, NODE)

    @needs_durable_storage
    async def test_a_server_runs_its_configuration_until_a_change(self):
        await self.the_configuration_runs_until_a_change(self.server, SERVER, "sc_")

    @needs_durable_storage
    async def test_a_ca_a_peer_took_away_stays_refused(self):
        """The device goes on refusing it while it runs and after a restart,
        though the configuration still names it, and after a start whose
        port lends a hub, which runs what it is given."""
        self.renewed("localhost")
        policy = {"port_change_policy": allow, "ca_cert": self.path("both.pem"),
                  "client_cert": self.path("renewed.pem")}
        # On what it is given, the device joins the site CA's hub.
        device = self.node(**policy)
        await asyncio.wait_for(device.start(), 10)
        self.assertIsNotNone(await self.connected_from(self.first))
        await self.leaves(device, self.first)

        second = await self.second_hub()
        self.link.resume(await second.url())
        device = self.node(**policy)
        await asyncio.wait_for(device.start(), 10)
        peer = await self.peer(second)
        self.assertEqual(await self.holds(peer, ISSUER_1), self.pem("site.pem"))
        await self.empty(peer, ISSUER_1)
        before = await self.connected_from(second)
        await self.activate(peer)

        async def again():
            return await self.connected_from(second) not in (None, before)
        await self.eventually("the device connects again", again)

        async def joined_the_first():
            return await self.connected_from(self.first) is not None
        dials = len(self.link.connections)
        self.link.resume(await self.first.url())
        await self.link.disconnect()

        async def dialled_twice():
            self.assertFalse(await joined_the_first())
            return len(self.link.connections) >= dials + 2
        await self.eventually("two dials to the site CA's hub", dialled_twice)
        await self.close(device)
        self.assertFalse(await joined_the_first())

        async def refuses_the_first():
            self.link.resume(await self.first.url())
            dials = len(self.link.connections)
            with self.assertRaises(rb.BacnetError):
                await asyncio.wait_for(self.node(**policy).start(), 15)
            self.assertGreater(len(self.link.connections), dials)
            self.assertFalse(await joined_the_first())
        await refuses_the_first()

        with open(self.storage, "rb") as stored:
            changed = stored.read()
        self.link.resume(await second.url())
        lending = self.server(port=False, sc_port_change_policy=allow,
                              sc_ca_cert=policy["ca_cert"], sc_client_cert=policy["client_cert"])
        lending.add_sc_network_port(1, "SC port", hub=second)
        await asyncio.wait_for(lending.start(), 10)
        self.assertEqual(await self.holds(peer, ISSUER_1), self.pem("site.pem"))
        await self.leaves(lending, second)
        with open(self.storage, "rb") as stored:
            self.assertEqual(stored.read(), changed)
        await refuses_the_first()

    async def changes_nothing(self, device):
        """The same peer, who has the password, is refused every step."""
        await asyncio.wait_for(device.start(), 10)
        peer = await self.peer(self.first)
        kept = os.path.exists(self.storage) and self.pem(os.path.basename(self.storage))
        before = await self.connected_from(self.first)
        given = [await self.holds(peer, file)
                 for file in (OPERATIONAL, ISSUER_1, ISSUER_2, REQUEST)]
        self.assertEqual(given[:3], [self.pem("server.pem"), self.pem("site.pem"), b""])
        for what, write in (
                ("File_Size", lambda: self.empty(peer, OPERATIONAL)),
                ("certificate", lambda: self.put(peer, OPERATIONAL, self.pem("wrong.pem"))),
                ("issuer", lambda: self.put(peer, ISSUER_2, self.pem("foreign.pem"))),
                ("Command", lambda: self.validate(peer))):
            with self.subTest(what), self.assertRaises(rb.BacnetProtocolError) as denied:
                await write()
        self.assertFalse(await self.pending(peer))
        # Nothing waits, so the activation the password allows does nothing.
        await self.activate(peer)
        self.assertEqual([await self.holds(peer, file)
                          for file in (OPERATIONAL, ISSUER_1, ISSUER_2, REQUEST)], given)
        self.assertEqual(await self.connected_from(self.first), before)
        self.assertEqual(
            os.path.exists(self.storage) and self.pem(os.path.basename(self.storage)), kept)
        return denied.exception.error_code

    @needs_durable_storage
    async def test_without_a_policy_a_peer_changes_nothing(self):
        code = await self.changes_nothing(self.node())
        self.assertEqual(code, ErrorCode.SERVICE_REQUEST_DENIED.to_raw())

    @needs_durable_storage
    async def test_a_policy_that_fails_denies(self):
        """An exception, or an answer that is no bool, allows nothing."""
        answers = iter([ZeroDivisionError("the policy fails"), 1, "yes", None])
        reported = []
        hook, sys.unraisablehook = sys.unraisablehook, reported.append
        self.addCleanup(setattr, sys, "unraisablehook", hook)

        def failing(_context):
            answer = next(answers)
            if isinstance(answer, Exception):
                raise answer
            return answer

        await self.changes_nothing(self.node(port_change_policy=failing))
        self.assertEqual(next(answers, "asked each time"), "asked each time")
        self.assertTrue(reported)

    @needs_durable_storage
    async def test_a_port_that_lends_a_hub_serves_it_and_takes_no_certificate(self):
        """Whatever the policy says: the hub runs on certificates of its own."""
        asked = []
        server = self.server(port=False, sc_port_change_policy=lambda context: not asked.append(
            context))
        server.add_sc_network_port(1, "SC port", hub=self.first)
        await asyncio.wait_for(server.start(), 10)
        peer = await self.peer(self.first)
        enabled = await peer.read_property(VMAC_TEXT, PORT, P.SC_HUB_FUNCTION_ENABLE)
        self.assertEqual(enabled, PropertyValue.boolean(True))
        for file, octets in ((OPERATIONAL, self.pem("wrong.pem")),
                             (ISSUER_2, self.pem("foreign.pem"))):
            # The File doesn't say read-only: a rule of the device's refuses
            # the write, and the PICS names it.
            read_only = await peer.read_property(VMAC_TEXT, file, P.READ_ONLY)
            for what, write, code in (
                    ("data", lambda: self.put(peer, file, octets), ErrorCode.FILE_ACCESS_DENIED),
                    ("File_Size", lambda: self.empty(peer, file), ErrorCode.WRITE_ACCESS_DENIED)):
                with self.subTest(what, file=file):
                    self.assertEqual(read_only, PropertyValue.boolean(False))
                    with self.assertRaises(rb.BacnetProtocolError) as refused:
                        await write()
                    self.assertEqual(refused.exception.error_code, code.to_raw())
        self.assertEqual(asked, [])
        self.assertFalse(await self.pending(peer))
        self.assertEqual(await self.holds(peer, OPERATIONAL), self.pem("server.pem"))

    @needs_durable_storage
    async def test_a_server_says_that_changes_go_into_effect(self):
        """`sc_port_activation()`, on a server and through a node."""
        for build, idle in ((self.node, "the node is not running"),
                            (self.server, "server not started")):
            with self.subTest(build=build.__name__):
                device = build()
                server = device.server if isinstance(device, BACnetNode) else device
                with self.assertRaisesRegex(RuntimeError, idle):
                    await server.sc_port_activation()
                await asyncio.wait_for(device.start(), 10)
                self.assertEqual(
                    await server.sc_port_activation(),
                    {"activates": True, "state": "activates", "port": None, "error": None,
                     "storage_rollback_failures": 0})
                await self.leaves(device, self.first)
                with self.assertRaisesRegex(RuntimeError, idle):
                    await server.sc_port_activation()

    async def test_below_24_nothing_is_saved(self):
        """So the device starts on storage that could never keep a change."""
        device = self.server(protocol_revision=23)
        await asyncio.wait_for(device.start(), 10)
        self.assertEqual(
            await device.sc_port_activation(),
            {"activates": False, "state": "no_port_takes_changes", "port": None, "error": None,
             "storage_rollback_failures": 0})
        self.assertIsNotNone(await self.connected_from(self.first))
        self.assertFalse(os.path.exists(self.storage))

    @unittest.skipUnless(sys.platform == "win32", "the file can be made durable here")
    async def test_storage_that_can_never_keep_a_change_is_refused_before_any_connection(self):
        """On Windows the certificate file is such storage (#3078)."""
        for build in (self.node, self.server):
            with self.subTest(build=build.__name__):
                device = build()
                server = device.server if isinstance(device, BACnetNode) else device
                server.add_analog_input(1, "AI 1")
                with self.assertRaises(rb.BacnetError) as refused:
                    await asyncio.wait_for(device.start(), 10)
                said = str(refused.exception)
                for part in ("BACnet/SC port 1 can't claim protocol revision 24",
                             "can never make a save durable", "revision 23"):
                    self.assertIn(part, said)
                # The objects are still there for another try.
                with self.assertRaisesRegex(ValueError, "duplicate"):
                    server.add_analog_input(1, "AI 1")
        self.assertEqual(self.link.connections, [])
        self.assertFalse(os.path.exists(self.storage))

    @unittest.skipIf(sys.platform == "win32" or os.geteuid() == 0,
                     "a directory's mode doesn't stop the save")
    async def test_storage_that_refuses_a_save_leaves_the_port_read_only(self):
        """The server starts, says why, and the port takes no change."""
        directory = self.root / "unwritable"
        directory.mkdir()
        directory.chmod(0o500)
        self.addCleanup(directory.chmod, 0o700)
        server = self.server(sc_certificate_storage=str(directory / "port"),
                             sc_port_change_policy=allow)
        await asyncio.wait_for(server.start(), 10)
        said = await server.sc_port_activation()
        self.assertEqual((said["activates"], said["state"], said["port"]),
                         (False, "storage_refused", 1))
        self.assertIn("Permission denied", said["error"])
        peer = await self.peer(self.first)
        with self.assertRaises(rb.BacnetProtocolError):
            await self.put(peer, OPERATIONAL, self.renewed("localhost"))
        self.assertEqual(await self.holds(peer, OPERATIONAL), self.pem("server.pem"))

    async def test_each_missing_piece_is_refused_before_any_connection(self):
        (self.root / "chain.pem").write_bytes(self.pem("server.pem") + self.pem("site.pem"))
        (self.root / "three.pem").write_bytes(
            self.pem("both.pem") + self.pem("hub.pem"))
        cases = {
            "storage": ("storage", ...),
            "ReinitializeDevice handler": None,
            "does not reconnect": ("reconnect", ...),
            "whole": ("reconnect", ScReconnect(initial_delay_ms=1500, max_delay_ms=3000)),
            "intermediate": ("client_cert", self.path("chain.pem")),
            "CA certificates": ("ca_cert", self.path("three.pem")),
        }
        for build, names, prefix in ((self.node, NODE, ""), (self.server, SERVER, "sc_")):
            for text, case in cases.items():
                if case is None:
                    change = {"on_reinitialize": ..., "reinit_password": ...}
                else:
                    name, value = case
                    name = names.get(name, name if name == "reconnect" else prefix + name)
                    change = {name: value}
                with self.subTest(text, build=build.__name__):
                    device = build(**change)
                    server = device.server if isinstance(device, BACnetNode) else device
                    server.add_analog_input(1, "AI 1")
                    with self.assertRaises(rb.BacnetError) as refused:
                        await asyncio.wait_for(device.start(), 10)
                    self.assertIn("can't claim protocol revision 24", str(refused.exception))
                    self.assertIn(text, str(refused.exception))
                    with self.assertRaisesRegex(ValueError, "duplicate"):
                        server.add_analog_input(1, "AI 1")
        bare = self.server(port=False)
        with self.assertRaisesRegex(ValueError, "add_sc_network_port"):
            await asyncio.wait_for(bare.start(), 10)
        self.assertEqual(self.link.connections, [])
        self.assertFalse(os.path.exists(self.storage))

    async def test_storage_that_can_t_be_used_is_refused_before_any_connection(self):
        """A file that is no port's is not passed over for the configured
        certificates."""
        with open(self.storage, "wb") as file:
            file.write(b"not what a port stores")
        os.chmod(self.storage, 0o600)
        for build in (self.node, self.server):
            with self.subTest(build=build.__name__), self.assertRaises(rb.BacnetError) as refused:
                await asyncio.wait_for(build().start(), 10)
            self.assertIn("BACnet/SC port 1", str(refused.exception))
        self.assertEqual(self.link.connections, [])


if __name__ == "__main__":
    unittest.main()
