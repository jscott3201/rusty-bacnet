"""Stub parity for ``BACnetNode`` and the client and server it gives (#2617).

The installed stub's constructors list the runtime's keywords, of the same
kinds, in the same order; the constructors share every keyword but their
link's, and BACnet/SC's ``device_uuid`` is its link's; the server keywords are
``BACnetServer``'s non-link ones and the client keywords ``BACnetClient``'s;
the methods and properties are those the design note gives the node. The
builders on ``node.server`` and the routed calls on ``node.client`` are checked
here too, and the stub in the repository against the installed one.

Other tests take the helpers that read the stub from here.
"""

from __future__ import annotations

import ast
import inspect
import unittest
from pathlib import Path

import rusty_bacnet
from rusty_bacnet import BACnetClient, BACnetNode, BACnetServer

# The calls that take a RoutedTarget where they take an address (#2617, #2588).
ROUTED_CALLS = ("read_property", "read_property_multiple", "read_range", "read_log_page",
                "write_property", "atomic_read_file", "atomic_write_file",
                "subscribe_cov", "unsubscribe_cov", "subscribe_cov_property",
                "unsubscribe_cov_property", "subscribe_cov_property_multiple")


def installed_stub() -> ast.Module:
    stub_path = Path(rusty_bacnet.__file__).with_suffix(".pyi")
    return ast.parse(stub_path.read_text(encoding="utf-8"), filename=str(stub_path))


def stub_classes(tree: ast.Module) -> dict[str, ast.ClassDef]:
    return {node.name: node for node in tree.body if isinstance(node, ast.ClassDef)}


def stub_method(class_node: ast.ClassDef, name: str) -> ast.FunctionDef | ast.AsyncFunctionDef:
    for node in class_node.body:
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name == name:
            return node
    raise AssertionError(f"{class_node.name}.{name} missing from stub")


def stub_arg_kinds(
    method: ast.FunctionDef | ast.AsyncFunctionDef,
) -> list[tuple[str, inspect._ParameterKind]]:
    """Each stub parameter but ``self`` or ``cls`` with the kind its position gives it."""
    kinds = [
        * [(arg.arg, inspect.Parameter.POSITIONAL_ONLY) for arg in method.args.posonlyargs],
        * [(arg.arg, inspect.Parameter.POSITIONAL_OR_KEYWORD) for arg in method.args.args],
        * [(arg.arg, inspect.Parameter.KEYWORD_ONLY) for arg in method.args.kwonlyargs],
    ]
    return [(name, kind) for name, kind in kinds if name not in ("self", "cls")]


def runtime_arg_kinds(callable_: object) -> list[tuple[str, inspect._ParameterKind]]:
    """Each runtime parameter but ``self`` with its kind."""
    return [
        (name, parameter.kind)
        for name, parameter in inspect.signature(callable_).parameters.items()
        if name != "self"
    ]


LINKS = {
    "bip": ["interface", "port", "broadcast_address", "share_port_by_address",
            "share_wildcard_port", "bbmd", "foreign_device", "multicast"],
    "ipv6": ["interface", "port", "share_wildcard_port", "foreign_device"],
    "sc": ["hub", "vmac", "device_uuid", "ca_cert", "client_cert", "client_key",
           "heartbeat_interval_ms", "heartbeat_timeout_ms", "reconnect", "failover_hub",
           "connect_timeout_ms", "key_exchange", "peer_chain_limit", "hub_name_check",
           "hub_key_pins", "authentication", "npdu_per_origin_limit", "control_rate_limit",
           "operational_certificate_file", "issuer_certificate_files",
           "certificate_signing_request_file", "port_change_policy", "certificate_storage"],
    "mstp": ["serial_port", "mac", "baud", "max_master", "max_info_frames",
             "extended_frames", "echo", "echo_grace_ms", "transmit_latency_pad_ms",
             "usage_timeout_ms", "reply_timeout_ms"],
    "router": [],
}
# The positional arguments a constructor takes before device_instance: the
# router a node runs on is an object, not a setting of a link.
LEADING = {"router": ["router"]}
# What the link keywords default to where that isn't None; REQUIRED has none.
REQUIRED = inspect.Parameter.empty
LINK_DEFAULTS = {
    "sc": {"hub": REQUIRED, "vmac": REQUIRED, "device_uuid": REQUIRED, "ca_cert": REQUIRED,
           "client_cert": REQUIRED, "client_key": REQUIRED, "heartbeat_interval_ms": 30_000,
           "heartbeat_timeout_ms": 60_000, "key_exchange": "prefer-hybrid",
           "peer_chain_limit": 4, "hub_name_check": "required",
           "authentication": "any-supported"},
    "mstp": {"serial_port": REQUIRED, "mac": 1, "baud": 38_400, "max_master": 127,
             "max_info_frames": 1, "extended_frames": False, "echo": False},
}
# The local changes and reads an application makes on node.server.
SERVER_CALLS = ("read_property", "write_property_local", "set_present_value_local",
                "set_reliability_local", "set_physical_input_local", "set_polarity_local",
                "physical_output_local", "comm_state", "start", "stop")
DEVICE = ["device_name", "vendor_id", "device_uuid", "network_number",
          "network_port_instance", "registered_network_port", "max_apdu",
          "segmentation_supported", "apdu_timeout_ms", "apdu_retries",
          "apdu_segment_timeout_ms", "min_request_interval_ms", "queue_capacity",
          "protocol_revision", "device_storage_path", "source_audit_reporter",
          "audit_recipient", "audit_device_bindings"]
CLIENT = ["write_policy", "resolve_scope", "accept_complex_ack_for_simple_services",
          "watch_lifetime_ms", "watch_poll_interval_ms", "watch_subscribe"]
# BACnetServer's keywords that pick its link or describe its Device.
SERVER_NOT_SHARED = {
    "device_instance", "device_name", "interface", "port", "broadcast_address",
    "transport", "ipv6_interface", "serial_port", "registered_network_port",
    "device_storage_path", "share_port_by_address", "share_wildcard_port",
    "segmentation_supported", "apdu_segment_timeout_ms", "bbmd", "foreign_device",
    "multicast", "protocol_revision", "reconnect",
}


def shared(parameters: list[str]) -> list[str]:
    """`parameters` past the link's keywords and `silent`."""
    return parameters[parameters.index("silent") + 1:]


class NodeStubParityTests(unittest.TestCase):
    def test_the_constructors_match_the_stub(self):
        classes = stub_classes(installed_stub())
        self.assertIn("NodeStatus", classes)
        for name, link in LINKS.items():
            with self.subTest(constructor=name):
                constructor = getattr(BACnetNode, name)
                runtime = list(inspect.signature(constructor).parameters)
                leading = [*LEADING.get(name, []), "device_instance"]
                self.assertEqual(runtime[:len(leading) + len(link) + 1],
                                 [*leading, *link, "silent"])
                method = stub_method(classes["BACnetNode"], name)
                self.assertTrue(any(isinstance(decorator, ast.Name) and decorator.id == "classmethod"
                                    for decorator in method.decorator_list))
                self.assertEqual(runtime_arg_kinds(constructor), stub_arg_kinds(method))
                # Every keyword past device_instance is keyword-only.
                kinds = dict(runtime_arg_kinds(constructor))
                for argument in leading:
                    self.assertEqual(kinds.pop(argument),
                                     inspect.Parameter.POSITIONAL_OR_KEYWORD)
                self.assertEqual(set(kinds.values()), {inspect.Parameter.KEYWORD_ONLY})

    def test_the_constructors_share_every_group_but_the_link(self):
        groups = {name: shared(list(inspect.signature(getattr(BACnetNode, name)).parameters))
                  for name in LINKS}
        bip = groups["bip"]
        self.assertEqual(groups["ipv6"], bip)
        self.assertEqual(groups["mstp"], bip)
        self.assertEqual(groups["router"], bip)
        self.assertEqual(groups["sc"], [name for name in bip if name != "device_uuid"])
        self.assertEqual(bip[:len(DEVICE)], DEVICE)
        self.assertEqual(bip[-len(CLIENT):], CLIENT)
        server = bip[len(DEVICE):-len(CLIENT)]
        expected = [name for name in inspect.signature(BACnetServer).parameters
                    if name not in SERVER_NOT_SHARED and not name.startswith(("sc_", "mstp_"))]
        self.assertEqual(sorted(server), sorted(expected))
        # The client keywords are BACnetClient's, with its defaults.
        client = inspect.signature(BACnetClient).parameters
        node = inspect.signature(BACnetNode.bip).parameters
        for keyword in CLIENT:
            with self.subTest(keyword=keyword):
                self.assertEqual(node[keyword].default, client[keyword].default)

    def test_the_shared_keywords_have_one_default(self):
        # A keyword whose default shows as ... is pinned by what it does.
        defaults = {name: inspect.signature(getattr(BACnetNode, name)).parameters
                    for name in LINKS}
        for keyword in shared(list(defaults["bip"])):
            for name in LINKS:
                if name == "sc" and keyword == "device_uuid":
                    continue
                with self.subTest(constructor=name, keyword=keyword):
                    self.assertEqual(repr(defaults[name][keyword].default),
                                     repr(defaults["bip"][keyword].default))
        self.assertIsNone(defaults["bip"]["max_apdu"].default)

    def test_the_link_keywords_defaults(self):
        for name, defaults in LINK_DEFAULTS.items():
            node = inspect.signature(getattr(BACnetNode, name)).parameters
            for keyword in LINKS[name]:
                with self.subTest(constructor=name, keyword=keyword):
                    self.assertEqual(node[keyword].default, defaults.get(keyword))

    def test_the_flat_classes_link_names_are_not_taken(self):
        for name in LINKS:
            parameters = inspect.signature(getattr(BACnetNode, name)).parameters
            for gone in ("segmentation", "read_work_limit", "sc_hub", "ipv6_interface",
                         "mstp_mac"):
                with self.subTest(constructor=name, keyword=gone):
                    self.assertNotIn(gone, parameters)

    def test_methods_and_properties_match_the_stub(self):
        node = stub_classes(installed_stub())["BACnetNode"]
        for name in ("start", "close", "local_address", "status", "broadcast_i_am"):
            with self.subTest(method=name):
                self.assertTrue(callable(getattr(BACnetNode, name)))
                method = stub_method(node, name)
                self.assertEqual(ast.unparse(method.returns.value), "Awaitable")
        for name in ("client", "server", "device_instance", "vendor_id", "protocol_revision"):
            with self.subTest(property=name):
                self.assertIsInstance(inspect.getattr_static(BACnetNode, name),
                                      type(inspect.getattr_static(BACnetNode, "client")))
                method = stub_method(node, name)
                self.assertTrue(any(isinstance(decorator, ast.Name) and decorator.id == "property"
                                    for decorator in method.decorator_list))
        self.assertEqual(ast.unparse(stub_method(node, "client").returns), "BACnetClient")
        self.assertEqual(ast.unparse(stub_method(node, "server").returns), "BACnetServer | None")

    def test_the_client_and_the_server_keep_their_own_calls(self):
        for owner, names in (
            (BACnetClient, ("read_bdt", "read_fdt", "frames", "i_am_arrivals",
                            "foreign_registration", "connection_events", "connection_status",
                            "sc_peer_info")),
            (BACnetServer, ("add_analog_input", "add_group", "add_audit_reporter",
                            "report_device_reset_local", "set_present_value_local",
                            "set_reliability_local", "set_physical_input_local",
                            "set_polarity_local", "physical_output_local")),
        ):
            for name in names:
                with self.subTest(owner=owner.__name__, name=name):
                    self.assertTrue(hasattr(owner, name))
                    self.assertFalse(hasattr(BACnetNode, name))

    def test_the_removed_classes_are_gone(self):
        # BACnetNode replaces them, with no alias (#3192).
        classes = stub_classes(installed_stub())
        for gone in ("BipEndpoint", "ScEndpoint", "MstpEndpoint", "EndpointStatus",
                     "EndpointClient", "EndpointServer", "EndpointCov"):
            with self.subTest(gone=gone):
                self.assertNotIn(gone, set(classes))
                self.assertFalse(hasattr(rusty_bacnet, gone))


class NodeRoleStubParityTests(unittest.TestCase):
    """The calls on ``node.server`` and ``node.client``."""

    def test_the_point_builders_keywords(self):
        """The profile and Value keywords (#1867), the event algorithm's
        (#2410) and the stored reporting's, keyword-only."""
        value = ["present_value_access", "value_source_tracking", "audit_level",
                 "auditable_operations", "audit_priority_filter"]
        profile = ["tags", "profile_location", "profile_name"]
        delays = ["time_delay", "time_delay_normal"]
        analog = ["high_limit", "low_limit", "deadband", "limit_enable"] + delays
        binary = ["alarm_value"] + delays
        multistate = ["alarm_values"] + delays
        units = ["instance", "name", "units"]
        named = ["instance", "name"]
        states = ["instance", "name", "number_of_states"]
        builders = {
            "add_analog_input": ([*units, "present_value"], profile + analog),
            "add_analog_output": (units, ["present_value"] + profile + analog),
            "add_analog_value": (units, ["present_value"] + value + profile + analog),
            "add_binary_input": (named, ["present_value", "polarity"] + profile + binary),
            "add_binary_output": (named, ["present_value", "polarity"] + profile + delays),
            "add_binary_value": (named, ["present_value"] + value + profile + binary),
            "add_multistate_input": (states, ["present_value"] + profile + multistate),
            "add_multistate_output": (states, ["present_value"] + profile + delays),
            "add_multistate_value": (states,
                                     ["present_value"] + value[:2] + profile + multistate),
        }
        positional = inspect.Parameter.POSITIONAL_OR_KEYWORD
        keyword = inspect.Parameter.KEYWORD_ONLY
        stub = stub_classes(installed_stub())["BACnetServer"]
        for name, (leading, keywords) in builders.items():
            with self.subTest(builder=name):
                expected = ([(arg, positional) for arg in leading]
                            + [(arg, keyword) for arg in keywords]
                            + [("storage_path", keyword), ("clear_written_reporting", keyword)])
                self.assertEqual(runtime_arg_kinds(getattr(BACnetServer, name)), expected)
                self.assertEqual(stub_arg_kinds(stub_method(stub, name)), expected)

    def test_the_other_server_calls_match_the_stub(self):
        stub = stub_classes(installed_stub())["BACnetServer"]
        for name in ("add_group", "add_audit_reporter", *SERVER_CALLS):
            with self.subTest(method=name):
                self.assertEqual(runtime_arg_kinds(getattr(BACnetServer, name)),
                                 stub_arg_kinds(stub_method(stub, name)))
        # A source Audit Reporter's settings (#2348, #2357): the level and
        # the operations have no default that records, so leaving either out
        # shows as None on both sides and the call itself is refused.
        parameters = inspect.signature(BACnetServer.add_audit_reporter).parameters
        method = stub_method(stub, "add_audit_reporter")
        defaults = dict(zip((arg.arg for arg in method.args.kwonlyargs), method.args.kw_defaults))
        for name, default in (("audit_level", None), ("auditable_operations", None),
                              ("issue_confirmed_notifications", False)):
            with self.subTest(keyword=name):
                self.assertIs(parameters[name].kind, inspect.Parameter.KEYWORD_ONLY)
                self.assertIs(parameters[name].default, default)
                self.assertEqual(ast.unparse(defaults[name]), repr(default))

    def test_the_routed_calls_take_an_address_or_a_routed_target(self):
        stub = stub_classes(installed_stub())["BACnetClient"]
        for name in ROUTED_CALLS:
            with self.subTest(method=name):
                method = stub_method(stub, name)
                self.assertEqual(ast.unparse(method.args.args[1].annotation), "str | RoutedTarget")
                self.assertEqual(runtime_arg_kinds(getattr(BACnetClient, name)),
                                 stub_arg_kinds(method))

    def test_the_repositorys_stub_is_the_installed_one(self):
        # `maturin develop` installs the repository's; a release carries its
        # own copy.
        repository = Path(__file__).parent.parent / "rusty_bacnet.pyi"
        if not repository.is_file():
            self.skipTest("no stub beside the tests")
        installed = Path(rusty_bacnet.__file__).with_suffix(".pyi")
        for symbol in ("class BACnetNode", "class NodeStatus", "class RoutedTarget"):
            with self.subTest(symbol=symbol):
                self.assertIn(symbol, repository.read_text(encoding="utf-8"))
                self.assertIn(symbol, installed.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
