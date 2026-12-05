"""RB-14 Python hub lifecycle + static policy parity with Rust (RB-12/13).

Installed-native tests only: construction failure before bind, redacted
status, static allow/deny outcomes over real TLS, graceful/forceful close,
context-manager exit, repeated close, cancellation during async close, and
the vacuous no-callback registry (no Python callable can reach the native
registry lock).
"""
import asyncio
import ast
import inspect
import socket
import tempfile
import unittest
from pathlib import Path
from typing import Any

from rusty_bacnet import BacnetError, BacnetStateError, BACnetServer, ScHub

from openssl_fixture import site_authority

# Deterministic test provisioning only, not defaults for deployed devices.
HUB_UUID = bytes.fromhex("9a21f1641a15454d9ed7e3a2710d7001")
SERVER_UUID = bytes.fromhex("8e62ac46d7084226913776a32b619315")
HUB_VMAC = b"\x02\0\0\0\0\1"
SERVER_VMAC = b"\x00\x01\x02\x03\x04\x05"

STATUS_KEYS = {
    "listening",
    "max_clients",
    "max_handshakes",
    "max_handshakes_per_source",
    "client_count",
    "handshake_count",
    "admin_denied",
    "broadcast_sender_exhausted",
    "broadcast_global_exhausted",
    "outcomes",
    "key_exchange_policy",
    "key_exchange_policy_note",
    "key_exchange_fips_fallback",
    "authentication_policy",
    "authentication_policy_note",
    "hybrid_sessions",
    "classical_sessions",
}


OUTCOME_KEYS = {
    "authentication_refusals",
    "connect_timeouts",
    "control_rate_drops",
    "handshake_accept_drops",
    "heartbeat_retirements",
    "key_exchange_refusals",
    "peer_chain_refusals",
    "registered_capacity_rejections",
    "source_handshake_accept_drops",
    "tls_timeouts",
    "total_active_accept_drops",
    "unicast_no_target",
    "unicast_send_error",
    "unicast_send_timeout",
    "unicast_target_limit",
    "uuid_replacements",
    "vmac_collision_rejections",
    "websocket_timeouts",
    "websocket_upgrade_refusals",
}


def hub_kwargs(**overrides: Any) -> Any:
    args = {
        "listen": "127.0.0.1:0",
        "cert": "absent-cert.pem",
        "key": "absent-key.pem",
        "vmac": HUB_VMAC,
        "ca_cert": "absent-ca.pem",
        "device_uuid": HUB_UUID,
    }
    args.update(overrides)
    return args


class HubConstructorTests(unittest.TestCase):
    """Sync constructor validation: everything fails before bind, without I/O."""

    def test_removed_unicast_budget_keyword_is_rejected_before_io(self):
        with self.assertRaises(TypeError):
            ScHub(**hub_kwargs(unicast_send_budget_ms=25))

    def test_outcome_stub_matches_exact_runtime_shape_oracle(self):
        tree = ast.parse((Path(__file__).resolve().parents[1] / "rusty_bacnet.pyi").read_text())
        classes = {node.name: node for node in tree.body if isinstance(node, ast.ClassDef)}
        fields = {node.target.id: ast.unparse(node.annotation)
                  for node in classes["ScHubOutcomeCounts"].body if isinstance(node, ast.AnnAssign)}
        self.assertEqual(fields, dict.fromkeys(OUTCOME_KEYS, "int"))
        status_fields = {node.target.id: ast.unparse(node.annotation)
                         for node in classes["ScHubStatus"].body if isinstance(node, ast.AnnAssign)}
        self.assertEqual(set(status_fields), STATUS_KEYS)
        self.assertEqual(status_fields["outcomes"], "ScHubOutcomeCounts")

    def test_probe_and_broadcast_configuration_validates_without_io(self):
        with socket.socket() as occupied:
            occupied.bind(("127.0.0.1", 0))
            occupied.listen()
            ScHub(**hub_kwargs(
                listen=f"127.0.0.1:{occupied.getsockname()[1]}",
                probe_scan_interval_ms=25, probe_idle_age_ms=75,
                probe_ack_age_ms=40, probe_send_budget_ms=30, relay_send_budget_ms=25,
                broadcast_sender_burst=2, broadcast_sender_per_second=1,
                broadcast_global_burst=3, broadcast_global_per_second=1,
            ))

    def test_invalid_probe_unicast_and_rate_settings_fail_before_io(self):
        timing = ("probe_scan_interval_ms", "probe_idle_age_ms", "probe_ack_age_ms",
                  "probe_send_budget_ms", "probe_liveness_bound_ms", "relay_send_budget_ms")
        rates = ("broadcast_sender_burst", "broadcast_sender_per_second",
                 "broadcast_global_burst", "broadcast_global_per_second")
        for field in timing + rates:
            for value, error in ((0, ValueError), (-1, OverflowError),
                                 (0.5, TypeError), (2**64, OverflowError)):
                with self.subTest(field=field, value=value):
                    with self.assertRaises(error):
                        ScHub(**hub_kwargs(**{field: value}))
            with self.subTest(field=field, excessive=True):
                maximum = (2**63 - 1) if field in timing else (2**64 - 1) // 1_000_000_000
                with self.assertRaises(ValueError):
                    ScHub(**hub_kwargs(**{field: maximum + 1}))
        # The liveness bound is capped at one day (#2141).
        ScHub(**hub_kwargs(probe_liveness_bound_ms=86_400_000))
        with self.assertRaises(ValueError):
            ScHub(**hub_kwargs(probe_liveness_bound_ms=86_400_001))

    def test_deny_uuid_replacement_is_validated_without_io(self):
        with socket.socket() as occupied:
            occupied.bind(("127.0.0.1", 0))
            occupied.listen()
            # A valid static policy is accepted before opening credential files
            # or binding; it adds no Python callback under the native lock.
            ScHub(**hub_kwargs(
                listen=f"127.0.0.1:{occupied.getsockname()[1]}",
                admission_policy="deny_uuid_replacement",
            ))

    def test_invalid_bounds_policy_timeouts_raise_before_bind(self):
        with socket.socket() as occupied:
            occupied.bind(("127.0.0.1", 0))
            occupied.listen()
            port = occupied.getsockname()[1]
            cases = [
                (dict(max_clients=0), ValueError, "nonzero"),
                (dict(max_handshakes=0), ValueError, "nonzero"),
                (dict(max_handshakes_per_source=0), ValueError, "nonzero"),
                (dict(max_clients=2**64 - 1, max_handshakes=1), ValueError, "overflow"),
                (dict(admission_policy="deny_list"), ValueError, "allow_all.*deny_all"),
                (dict(admission_policy=""), ValueError, "allow_all.*deny_all"),
                (dict(graceful_disconnect_ack_ms=999), ValueError, "Disconnect-Ack"),
                (dict(graceful_ws_close_ms=999), ValueError, "WebSocket close"),
                (dict(graceful_overall_ms=2000), ValueError, "ack.*close"),
                (dict(graceful_overall_ms=301_000), ValueError, "overall"),
                (dict(handshake_tls_ms=0), ValueError, "TLS"),
                (dict(handshake_websocket_upgrade_ms=0), ValueError, "WebSocket upgrade"),
                (dict(handshake_connect_request_ms=1000), ValueError, "Connect-Request"),
                (dict(handshake_connect_request_ms=301_000), ValueError, "Connect-Request"),
            ]
            for kwargs, exc, message in cases:
                with self.subTest(kwargs=kwargs), self.assertRaisesRegex(exc, message):
                    ScHub(**hub_kwargs(listen=f"127.0.0.1:{port}", **kwargs))
            for kwargs in (dict(max_clients=-1), dict(max_handshakes=-1),
                           dict(max_handshakes_per_source=-1),
                           dict(graceful_overall_ms=-1)):
                with self.subTest(kwargs=kwargs), self.assertRaises(OverflowError):
                    ScHub(**hub_kwargs(listen=f"127.0.0.1:{port}", **kwargs))
            # No Python callable can become the registry-locked admin policy.
            with self.assertRaises(TypeError):
                ScHub(**hub_kwargs(admission_policy=lambda _: True))  # type: ignore[arg-type]
            with self.assertRaises(TypeError):
                ScHub(**hub_kwargs(admission_policy=None))  # type: ignore[arg-type]
            # A fully valid constructor still performs no I/O: occupied port
            # plus absent credential files must not raise.
            ScHub(**hub_kwargs(
                listen=f"127.0.0.1:{port}",
                admission_policy="deny_all",
                max_clients=1,
                max_handshakes=1,
                graceful_disconnect_ack_ms=1000,
                graceful_ws_close_ms=1000,
                graceful_overall_ms=2000,
                handshake_tls_ms=1000,
                handshake_websocket_upgrade_ms=1000,
                handshake_connect_request_ms=5000,
            ))
            # Positional layout is unchanged: still no sixth positional slot.
            with self.assertRaises(TypeError):
                ScHub("127.0.0.1:0", "a", "b", HUB_VMAC, "c", b"\1" * 16)  # type: ignore[call-arg]


class HubTlsFixture(unittest.IsolatedAsyncioTestCase):
    """Minimal site CA + hub/server certificates via OpenSSL CLI."""

    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix="bacnet-hub-lifecycle-")
        cls.addClassCleanup(cls.temp.cleanup)
        cls.root = Path(cls.temp.name)

        site_authority().provide(cls.root, "hub", "server")

    def path(self, name):
        return str(self.root / name)

    def make_hub(self, **overrides: Any) -> ScHub:
        return ScHub(listen=overrides.get("listen", "127.0.0.1:0"),
                     cert=overrides.get("cert", self.path("hub.pem")),
                     key=overrides.get("key", self.path("hub.key")),
                     vmac=overrides.get("vmac", HUB_VMAC),
                     ca_cert=overrides.get("ca_cert", self.path("site.pem")),
                     device_uuid=overrides.get("device_uuid", HUB_UUID),
                     max_clients=overrides.get("max_clients", 256),
                     max_handshakes=overrides.get("max_handshakes", 256),
                     max_handshakes_per_source=overrides.get("max_handshakes_per_source", 8),
                     admission_policy=overrides.get("admission_policy", "allow_all"),
                     graceful_disconnect_ack_ms=overrides.get(
                         "graceful_disconnect_ack_ms", 5000),
                     graceful_ws_close_ms=overrides.get("graceful_ws_close_ms", 5000),
                     graceful_overall_ms=overrides.get("graceful_overall_ms", 15000),
                     handshake_tls_ms=overrides.get("handshake_tls_ms", 10000),
                     handshake_websocket_upgrade_ms=overrides.get(
                         "handshake_websocket_upgrade_ms", 10000),
                     handshake_connect_request_ms=overrides.get(
                         "handshake_connect_request_ms", 10000))

    def make_server(self, url):
        return BACnetServer(
            device_instance=1000, device_name="Lifecycle Device",
            transport="sc", sc_hub=url, sc_vmac=SERVER_VMAC,
            sc_device_uuid=SERVER_UUID, sc_ca_cert=self.path("site.pem"),
            sc_client_cert=self.path("server.pem"),
            sc_client_key=self.path("server.key"),
        )


class HubLifecycleTests(HubTlsFixture):
    async def test_pre_start_state_and_idempotent_stop(self):
        hub = self.make_hub()
        self.assertIsNone(await hub.address())
        self.assertIsNone(await hub.url())
        with self.assertRaisesRegex(RuntimeError, "not started"):
            await hub.status()
        with self.assertRaisesRegex(RuntimeError, "not started"):
            await hub.shutdown_gracefully()
        await asyncio.wait_for(hub.stop(), 5)

    async def test_status_snapshot_is_redacted_counts_and_labels(self):
        hub = self.make_hub(max_clients=7, max_handshakes=9, max_handshakes_per_source=3)
        await asyncio.wait_for(hub.start(), 10)
        try:
            status = await hub.status()
            self.assertEqual(set(status), STATUS_KEYS)
            self.assertIs(status["listening"], True)
            self.assertEqual(status["max_clients"], 7)
            self.assertEqual(status["max_handshakes"], 9)
            self.assertEqual(status["max_handshakes_per_source"], 3)
            for key in STATUS_KEYS - {"listening", "outcomes", "key_exchange_policy",
                                      "key_exchange_policy_note",
                                      "key_exchange_fips_fallback",
                                      "authentication_policy",
                                      "authentication_policy_note"}:
                self.assertIsInstance(status[key], int)
            self.assertEqual(status["authentication_policy"], "any-supported")
            self.assertIsNone(status["authentication_policy_note"])
            self.assertEqual(status["key_exchange_policy"], "prefer-hybrid")
            self.assertIsNone(status["key_exchange_policy_note"])
            self.assertIs(status["key_exchange_fips_fallback"], False)
            self.assertEqual(status["client_count"], 0)
            self.assertEqual(status["handshake_count"], 0)
            self.assertEqual(status["admin_denied"], 0)
            self.assertEqual(status["outcomes"], dict.fromkeys(OUTCOME_KEYS, 0))
            # Redacted by construction: no key/cert/VMAC/UUID material.
            # The values are searched without the policy's own fields,
            # whose names hold the word "key" (#2871) and whose values are
            # checked above.
            policy_fields = {"key_exchange_policy", "key_exchange_policy_note",
                             "key_exchange_fips_fallback"}
            rest = {key: value for key, value in status.items() if key not in policy_fields}
            rest["outcomes"] = {key: value for key, value in status["outcomes"].items()
                                if key != "key_exchange_refusals"}
            self.assertEqual(status["outcomes"]["key_exchange_refusals"], 0)
            blob = repr(rest).lower()
            for token in ("key", "cert", "pem", HUB_UUID.hex(), repr(HUB_VMAC).lower(), "begin"):
                self.assertNotIn(token, blob)
        finally:
            await asyncio.wait_for(hub.stop(), 5)

    async def test_one_source_over_its_handshake_share_is_dropped_at_accept(self):
        # #2914: a connection that never sends a ClientHello holds one of its
        # source's pending slots. With two handshake slots the share applies
        # from the first pending one (half of two), so the next from the same
        # address is dropped at accept and counted apart from the hub-wide
        # handshake cap.
        hub = self.make_hub(max_handshakes=2, max_handshakes_per_source=1)
        await asyncio.wait_for(hub.start(), 10)
        try:
            host, port = (await hub.address()).rsplit(":", 1)
            _, idle = await asyncio.wait_for(asyncio.open_connection(host, int(port)), 5)
            try:
                for _ in range(200):
                    if (await hub.status())["handshake_count"] == 1:
                        break
                    await asyncio.sleep(0.02)
                else:
                    self.fail("the idle connection was never counted")
                reader, writer = await asyncio.wait_for(
                    asyncio.open_connection(host, int(port)), 5)
                try:
                    try:
                        dropped = await asyncio.wait_for(reader.read(1), 5)
                    except ConnectionResetError:
                        dropped = b""
                    self.assertEqual(dropped, b"")
                finally:
                    writer.close()
                status = await hub.status()
                self.assertEqual(status["max_handshakes_per_source"], 1)
                self.assertEqual(status["handshake_count"], 1)
                self.assertEqual(status["outcomes"]["source_handshake_accept_drops"], 1)
                self.assertEqual(status["outcomes"]["handshake_accept_drops"], 0)
            finally:
                idle.close()
        finally:
            await asyncio.wait_for(hub.stop(), 5)

    async def test_static_allow_and_deny_policy_outcomes(self):
        for policy, admitted in (("allow_all", True), ("deny_all", False)):
            with self.subTest(policy=policy):
                hub = self.make_hub(admission_policy=policy)
                await asyncio.wait_for(hub.start(), 10)
                try:
                    server = self.make_server(await hub.url())
                    if admitted:
                        await asyncio.wait_for(server.start(), 15)
                    else:
                        with self.assertRaises(BacnetError):
                            await asyncio.wait_for(server.start(), 15)
                    status = await hub.status()
                    self.assertEqual(status["client_count"], 1 if admitted else 0)
                    self.assertEqual(status["admin_denied"], 0 if admitted else 1)
                    if admitted:
                        await asyncio.wait_for(server.stop(), 5)
                finally:
                    await asyncio.wait_for(hub.stop(), 5)

    async def test_graceful_no_peers_then_use_after_close(self):
        hub = self.make_hub()
        await asyncio.wait_for(hub.start(), 10)
        self.assertEqual(await asyncio.wait_for(hub.shutdown_gracefully(), 20), "graceful")
        for call in (hub.status, hub.shutdown_gracefully):
            with self.assertRaisesRegex(RuntimeError, "not started") as caught:
                await call()
            # The hub starts again after its stop (#2819).
            self.assertIsInstance(caught.exception, BacnetStateError)
            self.assertEqual(caught.exception.state, "not_running")
        # stop() stays a safe no-op after a graceful run.
        await asyncio.wait_for(hub.stop(), 5)

    async def test_repeated_forceful_close_is_idempotent(self):
        hub = self.make_hub()
        self.assertIsNone(await asyncio.wait_for(hub.start(), 10))
        self.assertIsNone(await asyncio.wait_for(hub.__aexit__(None, None, None), 5))
        self.assertIsNone(await asyncio.wait_for(hub.stop(), 5))
        self.assertIsNone(await asyncio.wait_for(hub.stop(), 5))
        with self.assertRaisesRegex(RuntimeError, "not started") as caught:
            await hub.status()
        self.assertIsInstance(caught.exception, BacnetStateError)
        self.assertEqual(caught.exception.state, "not_running")
        # And it does start again.
        await asyncio.wait_for(hub.start(), 10)
        try:
            self.assertTrue((await hub.status())["listening"])
        finally:
            await asyncio.wait_for(hub.stop(), 5)

    async def test_context_manager_exit_and_double_exit(self):
        async with self.make_hub() as hub:
            self.assertIsNotNone(await hub.address())
            self.assertTrue((await hub.status())["listening"])
            await asyncio.wait_for(hub.stop(), 5)
        # Explicit stop inside the body plus exit: still a safe no-op.
        await asyncio.wait_for(hub.stop(), 5)
        with self.assertRaisesRegex(RuntimeError, "not started"):
            await hub.status()

    async def test_cancellation_during_async_close(self):
        hub = self.make_hub()
        await asyncio.wait_for(hub.start(), 10)
        # The native close is spawned when the method is called; its result
        # reaches this Future only once the loop runs a callback. Cancelling
        # before yielding therefore always lands while the close is in flight,
        # whereas yielding first let a fast close finish and flaked in CI (#918).
        graceful = asyncio.ensure_future(hub.shutdown_gracefully())
        self.assertTrue(graceful.cancel())
        with self.assertRaises(asyncio.CancelledError):
            await graceful
        # Shutdown ownership stays native: a later forceful close is safe.
        await asyncio.wait_for(hub.stop(), 5)

        hub = self.make_hub()
        await asyncio.wait_for(hub.start(), 10)
        stopping = asyncio.ensure_future(hub.stop())
        self.assertTrue(stopping.cancel())
        with self.assertRaises(asyncio.CancelledError):
            await stopping
        await asyncio.wait_for(hub.stop(), 5)

    async def test_no_callback_registry_after_teardown(self):
        # Vacuous by design: no Python callback can be installed, so shutdown
        # races with active callbacks reduce to close-idempotence (proven
        # above). Assert the registry surface does not exist.
        hub = self.make_hub()
        names = [name for name in dir(hub)
                 if "callback" in name.lower() or name.startswith("on_")]
        self.assertEqual(names, [])
        params = inspect.signature(ScHub).parameters
        self.assertEqual(params["admission_policy"].default, "allow_all")
        await asyncio.wait_for(hub.start(), 10)
        await asyncio.wait_for(hub.stop(), 5)
        self.assertEqual(
            [name for name in dir(hub)
             if "callback" in name.lower() or name.startswith("on_")], [])
