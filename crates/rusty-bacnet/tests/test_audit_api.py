"""Installed-artifact tests for Python Audit clients, receivers, forwarding and Reporters."""

from __future__ import annotations

import ast
import asyncio
import inspect
import socket
import tempfile
import unittest
from collections.abc import Awaitable
from pathlib import Path
from types import MappingProxyType
from typing import TYPE_CHECKING, Any, Callable, Literal, cast

import rusty_bacnet
from rusty_bacnet import (
    AuditOperation,
    BACnetClient,
    BACnetServer,
    BACnetTimeStamp,
    BacnetProtocolError,
    ErrorClass,
    ErrorCode,
    ObjectIdentifier,
    ObjectType,
    PropertyIdentifier,
    PropertyValue,
)

if TYPE_CHECKING:
    from rusty_bacnet import AuditLogQueryRequestInput, AuditNotificationInput


ADDRESS = "127.0.0.1:47808"
STANDARD_OPERATIONS = (
    "READ",
    "WRITE",
    "CREATE",
    "DELETE",
    "LIFE_SAFETY",
    "ACKNOWLEDGE_ALARM",
    "DEVICE_DISABLE_COMM",
    "DEVICE_ENABLE_COMM",
    "DEVICE_RESET",
    "DEVICE_BACKUP",
    "DEVICE_RESTORE",
    "SUBSCRIPTION",
    "NOTIFICATION",
    "AUDITING_FAILURE",
    "NETWORK_CHANGES",
    "GENERAL",
)


def installed_stub() -> ast.Module:
    stub_path = Path(rusty_bacnet.__file__).with_suffix(".pyi")
    return ast.parse(stub_path.read_text(encoding="utf-8"), filename=str(stub_path))


def stub_classes(tree: ast.Module) -> dict[str, ast.ClassDef]:
    return {
        node.name: node for node in tree.body if isinstance(node, ast.ClassDef)
    }


def stub_method(class_node: ast.ClassDef, name: str) -> ast.FunctionDef:
    return next(
        node
        for node in class_node.body
        if isinstance(node, ast.FunctionDef) and node.name == name
    )


def annotation_text(annotation: ast.expr | None) -> str:
    assert annotation is not None
    return ast.unparse(annotation)


def typed_dict_keys(class_node: ast.ClassDef) -> set[str]:
    return {
        node.target.id
        for node in class_node.body
        if isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name)
    }


def device_recipient(instance: int) -> dict[str, Any]:
    return {
        "kind": "device",
        "object_identifier": ObjectIdentifier(ObjectType.DEVICE, instance),
    }


def address_recipient() -> dict[str, Any]:
    return {"kind": "address", "network_number": 65_535, "mac_address": b"\x01"}


def minimal_notification(operation: AuditOperation | None = None) -> dict[str, Any]:
    return {
        "source_device": device_recipient(1),
        "operation": operation or AuditOperation.READ,
        "target_device": device_recipient(2),
    }


def notification_request(notification: Any | None = None) -> dict[str, Any]:
    return {
        "notifications": [
            minimal_notification() if notification is None else notification
        ]
    }


def target_query() -> dict[str, Any]:
    return {
        "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 1),
        "query_parameters": {
            "kind": "by_target",
            "target_device_identifier": ObjectIdentifier(ObjectType.DEVICE, 2),
            # Corrected contract (RB-02/RB-20): 0 = all, 1 = successes-only,
            # 2 = failures-only. The pre-RB-02 Boolean is rejected (TypeError).
            "successful_actions_only": 1,
        },
        "requested_count": 10,
    }


def audit_snapshot(storage: str) -> dict[str, bytes]:
    """Compare both existing persistence slots without interpreting their schema."""
    return {
        suffix: path.read_bytes()
        for suffix in (".slot0", ".slot1")
        if (path := Path(storage + suffix)).exists()
    }


async def bounded_reporter_test(exercise: Awaitable[None]) -> None:
    # Includes startup, client calls and joined shutdown, not only delivery polling.
    async with asyncio.timeout(15):
        await exercise


class AuditContractArtifactTests(unittest.TestCase):
    def test_enum_wrapper_constants_and_proprietary_boundaries(self) -> None:
        self.assertIs(rusty_bacnet.AuditOperation, AuditOperation)
        for raw, name in enumerate(STANDARD_OPERATIONS):
            with self.subTest(operation=name):
                value = getattr(AuditOperation, name)
                self.assertEqual(value.to_raw(), raw)
                self.assertEqual(value, AuditOperation.from_raw(raw))
                self.assertEqual(hash(value), raw)
        for raw in (32, 63):
            self.assertEqual(AuditOperation.from_raw(raw).to_raw(), raw)
        self.assertEqual(AuditOperation.from_raw(16).to_raw(), 16)
        self.assertEqual(AuditOperation.from_raw(64).to_raw(), 64)

    def test_runtime_stub_and_packaging_expose_exact_additive_contracts(self) -> None:
        module_path = Path(rusty_bacnet.__file__)
        self.assertTrue(module_path.with_suffix(".pyi").is_file())
        self.assertTrue(module_path.with_name("py.typed").is_file())

        tree = installed_stub()
        classes = stub_classes(tree)
        expected_typed_dicts = {
            "AuditRecipientDevice": {"kind", "object_identifier"},
            "AuditRecipientAddress": {"kind", "network_number", "mac_address"},
            "AuditPropertyReference": {
                "property_identifier",
                "property_array_index",
            },
            "AuditNotificationInput": {
                "source_timestamp",
                "target_timestamp",
                "source_device",
                "source_object",
                "operation",
                "source_comment",
                "target_comment",
                "invoke_id",
                "source_user_id",
                "source_user_role",
                "target_device",
                "target_object",
                "target_property",
                "target_priority",
                "target_value",
                "current_value",
                "result",
            },
            "AuditNotificationRequestInput": {"notifications"},
            "AuditLogQueryByTargetInput": {
                "kind",
                "target_device_identifier",
                "target_device_address",
                "target_object_identifier",
                "target_property_identifier",
                "target_array_index",
                "target_priority",
                "operations",
                "successful_actions_only",
            },
            "AuditLogQueryBySourceInput": {
                "kind",
                "source_device_identifier",
                "source_device_address",
                "source_object_identifier",
                "operations",
                "successful_actions_only",
            },
            "AuditLogQueryRequestInput": {
                "audit_log",
                "query_parameters",
                "start_at_sequence_number",
                "requested_count",
            },
            "AuditPropertyReferenceResult": {
                "property_identifier",
                "property_array_index",
            },
            "AuditNotification": {
                "source_timestamp",
                "target_timestamp",
                "source_device",
                "source_object",
                "operation",
                "source_comment",
                "target_comment",
                "invoke_id",
                "source_user_id",
                "source_user_role",
                "target_device",
                "target_object",
                "target_property",
                "target_priority",
                "target_value",
                "current_value",
                "result",
            },
            "AuditLogStatusDatum": {"kind", "log_status"},
            "AuditNotificationDatum": {"kind", "audit_notification"},
            "AuditTimeChangeDatum": {"kind", "time_change"},
            "AuditLogRecord": {"timestamp", "datum"},
            "AuditLogRecordResult": {"sequence_number", "record"},
            "AuditLogQueryAck": {"audit_log", "records", "no_more_items"},
        }
        for name, keys in expected_typed_dicts.items():
            with self.subTest(typed_dict=name):
                self.assertIn(name, classes)
                self.assertEqual(typed_dict_keys(classes[name]), keys)
                self.assertFalse(
                    hasattr(rusty_bacnet, name),
                    "TypedDict contracts must not create nominal runtime classes",
                )

        client = classes["BACnetClient"]
        typed_methods = {
            "confirmed_audit_notification_typed": (
                "AuditNotificationRequestInput",
                "None",
            ),
            "unconfirmed_audit_notification_typed": (
                "AuditNotificationRequestInput",
                "None",
            ),
            "audit_log_query_typed": ("AuditLogQueryRequestInput", "AuditLogQueryAck"),
        }
        for name, (request_type, return_type) in typed_methods.items():
            with self.subTest(method=name):
                runtime_parameters = list(
                    inspect.signature(getattr(BACnetClient, name)).parameters.values()
                )
                self.assertEqual(
                    [parameter.name for parameter in runtime_parameters],
                    ["self", "address", "request"],
                )
                self.assertTrue(
                    all(
                        parameter.default is inspect.Parameter.empty
                        for parameter in runtime_parameters
                    )
                )
                method = stub_method(client, name)
                arguments = [*method.args.posonlyargs, *method.args.args]
                self.assertEqual(
                    [argument.arg for argument in arguments],
                    ["self", "address", "request"],
                )
                self.assertEqual(annotation_text(arguments[1].annotation), "str")
                self.assertEqual(annotation_text(arguments[2].annotation), request_type)
                self.assertEqual(annotation_text(method.returns), f"Awaitable[{return_type}]")

        name = "configure_audit_notification_sink"
        parameters = list(inspect.signature(getattr(BACnetServer, name)).parameters.values())
        self.assertEqual([p.name for p in parameters], ["self", "instance", "policy"])
        self.assertEqual(parameters[-1].kind, inspect.Parameter.KEYWORD_ONLY)
        self.assertIs(parameters[-1].default, inspect.Parameter.empty)
        method = next(
            node for node in classes["BACnetServer"].body
            if isinstance(node, ast.FunctionDef) and node.name == name
        )
        self.assertEqual(annotation_text(method.args.args[1].annotation), "int")
        self.assertEqual([arg.arg for arg in method.args.kwonlyargs], ["policy"])
        self.assertEqual(
            annotation_text(method.args.kwonlyargs[0].annotation),
            "Literal['deny_all', 'allow_all']",
        )
        self.assertEqual(annotation_text(method.returns), "None")

        for name, positional, keyword_only in (
            ("add_device_binding", {"device_instance": "int", "address": "str"}, {}),
            ("add_audit_reporter", {"instance": "int", "name": "str"}, {
                "audit_level": "Literal['none', 'audit_config', 'audit_all'] | None",
                "auditable_operations": "int | None", "issue_confirmed_notifications": "bool",
            }),
            ("configure_audit_recipient", {"recipient": "AuditRecipientInput"}, {
                "audit_level": "Literal['default', 'none', 'audit_config', 'audit_all'] | None",
                "auditable_operations": "int | None",
            }),
            ("configure_audit_log_parent", {"instance": "int"}, {
                "parent_device_instance": "int", "parent_audit_log_instance": "int",
            }),
            ("configure_audit_reporters", {"reporters": "list[AuditReporterConfiguration]"}, {}),
        ):
            with self.subTest(server_method=name):
                parameters = list(inspect.signature(getattr(BACnetServer, name)).parameters.values())
                self.assertEqual([p.name for p in parameters], ["self", *positional, *keyword_only])
                optional = {
                    "monitored_objects": None, "audit_priority_filter": None,
                    "audit_level": None, "auditable_operations": None,
                    "issue_confirmed_notifications": False,
                }
                for parameter in parameters[1:]:
                    self.assertIs(parameter.default,
                                  optional.get(parameter.name, inspect.Parameter.empty))
                    self.assertEqual(parameter.kind, inspect.Parameter.KEYWORD_ONLY
                                     if parameter.name in keyword_only
                                     else inspect.Parameter.POSITIONAL_OR_KEYWORD)
                method = next(
                    node for node in classes["BACnetServer"].body
                    if isinstance(node, ast.FunctionDef) and node.name == name
                )
                self.assertEqual(
                    {a.arg: annotation_text(a.annotation) for a in method.args.args[1:]}, positional,
                )
                self.assertEqual(
                    {a.arg: annotation_text(a.annotation) for a in method.args.kwonlyargs}, keyword_only,
                )
                self.assertEqual(annotation_text(method.returns), "None")
                self.assertEqual(method.args.defaults, [])
                for argument, default in zip(method.args.kwonlyargs, method.args.kw_defaults):
                    if argument.arg in optional:
                        self.assertIsInstance(default, ast.Constant)
                        self.assertIs(ast.literal_eval(cast(ast.Constant, default)),
                                      optional[argument.arg])
                    else:
                        self.assertIsNone(default)

        raw_methods = {
            "confirmed_audit_notification": "None",
            "unconfirmed_audit_notification": "None",
            "audit_log_query": "bytes",
        }
        for name, return_type in raw_methods.items():
            with self.subTest(raw=name):
                self.assertEqual(
                    list(inspect.signature(getattr(BACnetClient, name)).parameters),
                    ["self", "address", "service_data"],
                )
                method = stub_method(client, name)
                arguments = [*method.args.posonlyargs, *method.args.args]
                self.assertEqual(
                    [argument.arg for argument in arguments],
                    ["self", "address", "service_data"],
                )
                self.assertEqual(annotation_text(arguments[2].annotation), "bytes")
                self.assertEqual(annotation_text(method.returns), f"Awaitable[{return_type}]")

    def test_notification_validation_uses_documented_exception_classes(self) -> None:
        client = BACnetClient.bip()
        method: Callable[[str, Any], Any] = client.confirmed_audit_notification_typed

        type_errors: list[Any] = [
            [],
            {"notifications": ()},
            {"notifications": [1]},
            notification_request(
                {
                    **minimal_notification(),
                    "operation": 0,
                }
            ),
            notification_request(
                {
                    **minimal_notification(),
                    "invoke_id": True,
                }
            ),
            notification_request(
                {
                    **minimal_notification(),
                    "target_value": bytearray(b"\x00"),
                }
            ),
            notification_request(
                {
                    **minimal_notification(),
                    "result": [ErrorClass.PROPERTY, ErrorCode.OTHER],
                }
            ),
        ]
        for request in type_errors:
            with self.subTest(type_error=request), self.assertRaises(TypeError):
                _unused = method(ADDRESS, request)

        value_errors: list[Any] = [
            {},
            {"notifications": []},
            {"notifications": [minimal_notification()], "extra": 1},
            notification_request({"operation": AuditOperation.READ}),
            notification_request(
                {
                    **minimal_notification(),
                    "source_device": {
                        "kind": "DEVICE",
                        "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 1),
                    },
                }
            ),
        ]
        for raw in (16, 31, 64, 2**32 - 1):
            value_errors.append(notification_request(minimal_notification(AuditOperation.from_raw(raw))))
        for key, invalid in (("target_priority", 0), ("target_priority", 17)):
            value_errors.append(
                notification_request({**minimal_notification(), key: invalid})
            )
        # Outside the field's integer type overflows (#1360).
        overflow_errors: list[Any] = [
            notification_request({**minimal_notification(), key: invalid})
            for key, invalid in (
                ("invoke_id", -1),
                ("invoke_id", 256),
                ("source_user_id", 65_536),
                ("source_user_role", 256),
                ("target_priority", 256),
            )
        ]
        overflow_errors.append(
            notification_request(
                {
                    **minimal_notification(),
                    "source_device": {
                        "kind": "address",
                        "network_number": 65_536,
                        "mac_address": b"",
                    },
                }
            )
        )
        overflow_errors.append(
            notification_request(
                {
                    **minimal_notification(),
                    "target_property": {
                        "property_identifier": PropertyIdentifier.PRESENT_VALUE,
                        "property_array_index": 2**64,
                    },
                }
            )
        )
        value_errors.append({"notifications": [minimal_notification()] * 10_001})
        for request in value_errors:
            with self.subTest(value_error=request), self.assertRaises(ValueError):
                _unused = method(ADDRESS, request)
        for request in overflow_errors:
            with self.subTest(overflow_error=request), self.assertRaises(OverflowError):
                _unused = method(ADDRESS, request)

    def test_query_validation_accepts_both_choices_and_rejects_invalid_values(self) -> None:
        client = BACnetClient.bip()
        method: Callable[[str, Any], Any] = client.audit_log_query_typed

        type_errors = [
            [],
            {**target_query(), "requested_count": True},
            {
                **target_query(),
                "query_parameters": {
                    **target_query()["query_parameters"],
                    "successful_actions_only": True,
                },
            },
            {
                **target_query(),
                "query_parameters": {
                    **target_query()["query_parameters"],
                    "successful_actions_only": False,
                },
            },
            {
                **target_query(),
                "query_parameters": {
                    **target_query()["query_parameters"],
                    "operations": True,
                },
            },
            {
                **target_query(),
                "start_at_sequence_number": True,
            },
        ]
        for request in type_errors:
            with self.subTest(type_error=request), self.assertRaises(TypeError):
                _unused = method(ADDRESS, request)

        # The deprecated Boolean meaning stays a TypeError with guidance toward
        # the integer contract (1 for True, 0 for False).
        legacy_bool: Any = {
            **target_query(),
            "query_parameters": {
                **target_query()["query_parameters"],
                "successful_actions_only": True,
            },
        }
        with self.assertRaisesRegex(TypeError, "deprecated Boolean"):
            _unused = method(ADDRESS, legacy_bool)

        value_errors = [
            {},
            {**target_query(), "extra": 1},
            {**target_query(), "query_parameters": {"kind": "by_target"}},
            {
                **target_query(),
                "query_parameters": {
                    **target_query()["query_parameters"],
                    "kind": "target",
                },
            },
        ]
        def parameters(**fields: Any) -> Any:
            return {
                **target_query(),
                "query_parameters": {**target_query()["query_parameters"], **fields},
            }

        value_errors.append(parameters(successful_actions_only=3))
        value_errors += [parameters(operations=operations) for operations in (1 << 16, 1 << 31)]
        for request in value_errors:
            with self.subTest(value_error=request), self.assertRaises(ValueError):
                _unused = method(ADDRESS, request)
        # Outside the field's integer type overflows (#1360). Corrected
        # Unsigned64 cursor (RB-20): u32-range values are valid; only the u64
        # domain edges are refused.
        overflow_errors = [
            {**target_query(), "requested_count": -1},
            {**target_query(), "requested_count": 65_536},
            {**target_query(), "start_at_sequence_number": -1},
            {**target_query(), "start_at_sequence_number": 2**64},
            parameters(successful_actions_only=-1),
            parameters(successful_actions_only=2**32),
            parameters(operations=-1),
            parameters(operations=2**64),
        ]
        for request in overflow_errors:
            with self.subTest(overflow_error=request), self.assertRaises(OverflowError):
                _unused = method(ADDRESS, request)

        async def accepted_before_lifecycle_check() -> None:
            by_source = {
                "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 1),
                "query_parameters": {
                    "kind": "by_source",
                    "source_device_identifier": ObjectIdentifier(ObjectType.DEVICE, 1),
                    "source_device_address": MappingProxyType(address_recipient()),
                    "source_object_identifier": None,
                    "operations": (1 << 0) | (1 << 15) | (1 << 32) | (1 << 63),
                    "successful_actions_only": 0,
                },
                "start_at_sequence_number": None,
                "requested_count": 65_535,
            }
            typed_query = cast(Callable[[str, Any], Any], client.audit_log_query_typed)
            with self.assertRaisesRegex(RuntimeError, "client not started"):
                await typed_query(ADDRESS, MappingProxyType(by_source))

        asyncio.run(accepted_before_lifecycle_check())

    def test_live_server_typed_and_raw_paths_preserve_fail_closed_behavior(self) -> None:
        asyncio.run(self._exercise_live_server())

    def test_explicit_deny_preserves_fail_closed_behavior(self) -> None:
        asyncio.run(self._exercise_live_server("deny_all"))

    def test_receiver_configuration_validation_preserves_registrations(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            server = BACnetServer.bip(device_instance=503_513, interface="127.0.0.1", port=0)
            configure = cast(Callable[..., None], server.configure_audit_notification_sink)
            pending = getattr(server, "_pending_registration_count")
            with self.assertRaisesRegex(ValueError, "no pending Audit Log"):
                configure(1, policy="allow_all")
            server.add_analog_value(1, "Not an Audit Log")
            with self.assertRaisesRegex(ValueError, "no pending Audit Log"):
                configure(1, policy="allow_all")
            server.add_audit_log(1, "Sink", str(Path(directory) / "sink"))
            configure(1, policy="deny_all")
            for instance in (2**22, True, 1.0, "1", None):
                with self.subTest(instance=instance), self.assertRaises(ValueError):
                    configure(instance, policy="allow_all")
            for instance in (-1, 2**100):  # outside unsigned32 (#1360)
                with self.subTest(instance=instance), self.assertRaises(OverflowError):
                    configure(instance, policy="allow_all")
            for policy in ("", "ALLOW_ALL", "allow", None, True, lambda _: True):
                with self.subTest(policy=policy), self.assertRaises(ValueError):
                    configure(1, policy=policy)
            self.assertEqual(pending(), 2)

            # Registration after selection cannot replace the sink: a repeat
            # of its identifier is refused at the call (#2748).
            with self.assertRaisesRegex(ValueError, "duplicate object identifier"):
                server.add_audit_log(1, "Duplicate", str(Path(directory) / "duplicate"))
            self.assertEqual(pending(), 2)

            # Select a different log.
            server.add_audit_log(2, "Repaired", str(Path(directory) / "repaired"))
            configure(2, policy="allow_all")

            async def retry() -> None:
                await server.start()
                try:
                    value = await server.read_property(
                        ObjectIdentifier(ObjectType.ANALOG_VALUE, 1),
                        PropertyIdentifier.OBJECT_NAME,
                    )
                    self.assertEqual(value.value, "Not an Audit Log")
                finally:
                    await server.stop()

            asyncio.run(retry())

    def test_static_receiver_commits_confirmed_and_unconfirmed_batches(self) -> None:
        asyncio.run(self._exercise_static_receiver())

    def test_direct_binding_address_and_identity_validation(self) -> None:
        server = BACnetServer.bip(device_instance=8)
        add = cast(Callable[..., None], server.add_device_binding)
        for device, address in enumerate((
            "127.0.0.1:47808", "7f:00:00:01:ba:c0",
        )):
            with self.subTest(address=address):
                self.assertIsNone(add(device, address))
                with self.assertRaisesRegex(ValueError, "duplicate configured Device"):
                    add(device, "127.0.0.1:47809")
        add(2**22 - 1, ADDRESS)
        for value in (2**22, True, 1.0, "1", None):
            with self.subTest(instance=value), self.assertRaises(ValueError):
                add(value, ADDRESS)
        for value in (-1, 2**100):  # outside unsigned32 (#1360)
            with self.subTest(instance=value), self.assertRaises(OverflowError):
                add(value, ADDRESS)
        for address in ("", "not-an-address", "127.0.0.1", "127.0.0.1:65536",
                        "[::1:47808", "[invalid]:47808", "01:zz:03:04:05:06",
                        "mstp:255", "255", "mstp:-1", "mstp:256"):
            with self.subTest(invalid_address=address), self.assertRaises(ValueError):
                add(99, address)
        for address in (None, b"127.0.0.1:47808", 7):
            with self.subTest(address_type=address), self.assertRaises(TypeError):
                add(99, address)
        # Failed calls must not reserve the Device identifier.
        add(99, ADDRESS)

    def test_device_recipient_provision_retry_copy_and_hold(self) -> None:
        async def exercise() -> None:
            server = BACnetServer.bip(device_instance=8, interface="127.0.0.1", port=0)
            server.add_audit_reporter(1, "Selected")
            server.configure_audit_reporters([{"instance": 1, 'audit_level': "none", 'auditable_operations': 0, 'issue_confirmed_notifications': False}])
            with self.assertRaisesRegex(ValueError, "configure_audit_recipient"):
                await server.start()
            self.assertEqual(getattr(server, "_pending_registration_count")(), 1)
            recipient: dict[str, Any] = {"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 9)}
            server.configure_audit_recipient(cast(Any, recipient))
            recipient["object_identifier"] = ObjectIdentifier(ObjectType.DEVICE, 10)
            for invalid in (
                {"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 2**22 - 1)},
                {"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.ANALOG_VALUE, 9)},
                {"kind": "address", "network_number": 65535, "mac_address": b""},
                {"kind": "address", "network_number": 0, "mac_address": bytes.fromhex("ffffffffbac0")},
                {"kind": "address", "network_number": 0, "mac_address": bytes.fromhex("7f0000010000")},
            ):
                with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                    server.configure_audit_recipient(cast(Any, invalid))
            starting = server.start()
            with self.assertRaises(RuntimeError):
                server.configure_audit_recipient(cast(Any, recipient))
            await starting
            try:
                value = await server.read_property(ObjectIdentifier(ObjectType.DEVICE, 8),
                                                   PropertyIdentifier.AUDIT_NOTIFICATION_RECIPIENT)
                # The recipient reads back in the form it was configured in (#1345).
                self.assertEqual(value.tag, "recipient")
                self.assertEqual(value.value, {"kind": "device",
                                               "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 9)})
            finally:
                await server.stop()
            # The recipient is the server's, not the run's (#2617): a stopped
            # server takes another for its next start.
            server.configure_audit_recipient(cast(Any, recipient))
        asyncio.run(bounded_reporter_test(exercise()))

    def test_device_recipient_address_is_copied_and_exposed_through_any_transport(self) -> None:
        async def exercise() -> None:
            server = BACnetServer.bip(device_instance=8, interface="127.0.0.1", port=0)
            recipient: dict[str, Any] = {"kind": "address", "network_number": 0,
                                         "mac_address": bytes.fromhex("7f000001bac0")}
            server.configure_audit_recipient(cast(Any, recipient))
            recipient["mac_address"] = bytes.fromhex("7f000001bac1")
            server.add_audit_reporter(1, "Selected")
            server.configure_audit_reporters([{"instance": 1, 'audit_level': "none", 'auditable_operations': 0, 'issue_confirmed_notifications': False}])
            await server.start()
            try:
                value = await server.read_property(ObjectIdentifier(ObjectType.DEVICE, 8),
                                                   PropertyIdentifier.AUDIT_NOTIFICATION_RECIPIENT)
                self.assertEqual(value.value, {"kind": "address", "network_number": 0,
                                               "mac_address": bytes.fromhex("7f000001bac0")})
            finally:
                await server.stop()
        asyncio.run(bounded_reporter_test(exercise()))

    def test_device_recipient_address_on_the_server_network_number_receives_records(self) -> None:
        # An address naming the server's own network number is local once the
        # server knows that number; a registered port publishes it at startup.
        async def exercise() -> None:
            with tempfile.TemporaryDirectory() as directory:
                parent = BACnetServer.bip(device_instance=9, interface="127.0.0.1", port=0,
                                          broadcast_address="127.0.0.1")
                parent.add_audit_log(7, "Receiver", str(Path(directory) / "parent"), buffer_size=10)
                parent.configure_audit_notification_sink(7, policy="allow_all")
                await parent.start()
                try:
                    parent_address = await parent.local_address()
                    ip, port = parent_address.split(":")
                    logger = socket.inet_aton(ip) + int(port).to_bytes(2, "big")
                    # The default broadcast address: an Address at the
                    # broadcast IP is refused, and the logger is on loopback.
                    child = BACnetServer.bip(device_instance=8, interface="127.0.0.1", port=0,
                                             registered_network_port=2)
                    child.add_bip_network_port(2, "Port", ip_address="127.0.0.1", udp_port=0,
                                               network_number=7)
                    child.add_audit_reporter(0, "Selected")
                    child.add_analog_value(1, "Writable")
                    with self.assertRaises(ValueError):
                        child.configure_audit_recipient(cast(Any, {
                            "kind": "address", "network_number": 65535, "mac_address": logger}))
                    child.configure_audit_recipient(
                        {"kind": "address", "network_number": 7, "mac_address": logger})
                    child.configure_audit_reporters([{"instance": 0, "audit_level": "audit_all",
                                                      "auditable_operations": 2,
                                                      "issue_confirmed_notifications": False}])
                    await child.start()
                    try:
                        reporter = ObjectIdentifier(ObjectType.AUDIT_REPORTER, 0)
                        self.assertEqual(
                            (await child.read_property(reporter, PropertyIdentifier.RELIABILITY)).value, 0)
                        query = cast("AuditLogQueryRequestInput", {
                            "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 7),
                            "query_parameters": {"kind": "by_target", "target_device_identifier":
                                ObjectIdentifier(ObjectType.DEVICE, 8), "successful_actions_only": 0},
                            "requested_count": 10,
                        })
                        async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                                    broadcast_address="127.0.0.1", apdu_timeout_ms=2_000) as client:
                            await client.write_property(await child.local_address(),
                                                        ObjectIdentifier(ObjectType.ANALOG_VALUE, 1),
                                                        PropertyIdentifier.PRESENT_VALUE,
                                                        PropertyValue.real(42.5))
                            async with asyncio.timeout(5):
                                while True:
                                    records = (await client.audit_log_query_typed(parent_address, query))["records"]
                                    if records:
                                        break
                                    await asyncio.sleep(0.01)
                            self.assertEqual(len(records), 1)
                    finally:
                        await child.stop()
                finally:
                    await parent.stop()
        asyncio.run(bounded_reporter_test(exercise()))

    def test_reporter_strict_validation_is_atomic_and_set_is_replaceable(self) -> None:
        async def exercise() -> None:
            server = BACnetServer.bip(device_instance=8, interface="127.0.0.1", port=0)
            server.configure_audit_recipient({"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 9)})
            configure = cast(Callable[..., None], server.configure_audit_reporters)
            settings = dict(audit_level="audit_all",
                            auditable_operations=2, issue_confirmed_notifications=False)
            with self.assertRaisesRegex(ValueError, "no pending Audit Reporter"):
                configure([{"instance": 1, **settings}])
            server.add_analog_value(1, "Not a Reporter")
            with self.assertRaisesRegex(ValueError, "no pending Audit Reporter"):
                configure([{"instance": 1, **settings}])
            server.add_audit_reporter(1, "Selected")
            server.add_audit_reporter(2, "Inert")
            with self.assertRaisesRegex(TypeError, r"monitored_objects\[1\]"):
                configure([{"instance": 2, **settings, 'monitored_objects': [ObjectType.ANALOG_VALUE, True]}])
            with self.assertRaisesRegex(OverflowError, "audit_priority_filter"):
                configure([{"instance": 2, **settings, 'audit_priority_filter': 65536}])
            configure([{"instance": 1, **settings}])
            # All allowed u64 positions survive, including bit 63, without narrowing.
            valid_mask = 0xffff_ffff_0000_ffff
            configure([{"instance": 1, 'audit_level': "none", 'auditable_operations': 0, 'issue_confirmed_notifications': False}])
            configure([{"instance": 2, **settings}])  # A valid list replaces the selected set.
            configure([{"instance": 1, 'audit_level': "audit_config", 'auditable_operations': valid_mask, 'issue_confirmed_notifications': True}])

            for field in ("instance",):
                for invalid in (2**22 - 1, 2**22, True, False, 1.0, "1", None):
                    with self.subTest(field=field, invalid=invalid), self.assertRaises(ValueError):
                        configure([{**{**settings, "instance": 1, field: invalid}}])
                # Outside unsigned32 overflows (#1360).
                for invalid in (-1, 2**100):
                    with self.subTest(field=field, invalid=invalid), self.assertRaises(OverflowError):
                        configure([{**{**settings, "instance": 1, field: invalid}}])
            cases = {
                "audit_level": [(ValueError, v) for v in ("", "NONE", "default", "audit_all ", "4")]
                    + [(TypeError, v) for v in (None, 1, True, b"audit_all")],
                "auditable_operations": [(OverflowError, v) for v in (-1, 2**64, 2**100)]
                    + [(ValueError, v) for v in (1 << 16, 1 << 31, 2**64 - 1)]
                    + [(TypeError, v) for v in (True, False, 2.0, "2", None)],
                "issue_confirmed_notifications": [(TypeError, v) for v in (0, 1, "true", None, [], object())],
                "monitored_objects": [(TypeError, v) for v in (
                    (), {}, MappingProxyType({}), b"", "", iter([]), ObjectType.ANALOG_VALUE,
                    type("ListSubclass", (list,), {})(),
                    *([None, item] for item in (True, False, 1, 1.0, "1", b"1", {}, [],
                                               PropertyIdentifier.PRESENT_VALUE, object())),
                )],
                "audit_priority_filter": [(OverflowError, v) for v in (-1, 65536, 2**100)]
                    + [(TypeError, v) for v in (True, False, 1.0, "128", b"128", [], {})],
            }
            for field, invalids in cases.items():
                for error, invalid in invalids:
                    with self.subTest(field=field, invalid=invalid), self.assertRaises(error):
                        configure([{"instance": 1, **{**settings, field: invalid}}])
            with self.assertRaisesRegex(ValueError, "remote Device"):
                server.configure_audit_recipient({"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 8)})
            with self.assertRaises(ValueError):
                configure([{"instance": 1, **settings, 'recipient_device_instance': 9}])
            with self.assertRaisesRegex(ValueError, "duplicate"):
                configure([{"instance": 2, **settings}, {"instance": 2, **settings}])
            with self.assertRaisesRegex(ValueError, "no pending Audit Reporter"):
                configure([{"instance": 99, **settings}])
            with self.assertRaises(TypeError):
                configure(1, 9, "audit_all", 2, False)
            for field in settings:
                with self.subTest(missing=field), self.assertRaises(ValueError):
                    configure([{"instance": 1, **{k: v for k, v in settings.items() if k != field}}])
            self.assertEqual(getattr(server, "_pending_registration_count")(), 3)
            await server.start()
            try:
                for instance, level, mask, confirmed in (
                    (1, 2, PropertyValue.bit_string(0, bytes.fromhex("ffff0000ffffffff")), True),
                    (2, 1, PropertyValue.bit_string(6, b"\x40"), False),
                ):
                    oid = ObjectIdentifier(ObjectType.AUDIT_REPORTER, instance)
                    self.assertEqual((await server.read_property(oid, PropertyIdentifier.AUDIT_LEVEL)).value, level)
                    self.assertEqual(await server.read_property(oid, PropertyIdentifier.AUDITABLE_OPERATIONS), mask)
                    self.assertIs((await server.read_property(oid, PropertyIdentifier.ISSUE_CONFIRMED_NOTIFICATIONS)).value, confirmed)
                    self.assertEqual(await server.read_property(oid, PropertyIdentifier.AUDIT_PRIORITY_FILTER),
                                     PropertyValue.bit_string(0, b"\xff\xff"))
                    with self.assertRaises(BacnetProtocolError) as raised:
                        await server.read_property(oid, PropertyIdentifier.MONITORED_OBJECTS)
                    self.assertEqual(raised.exception.error_code, ErrorCode.UNKNOWN_PROPERTY.to_raw())
            finally:
                await server.stop()
        asyncio.run(bounded_reporter_test(exercise()))

    def test_reporter_selector_properties_and_replacement(self) -> None:
        target = ObjectIdentifier(ObjectType.ANALOG_VALUE, 1)
        selectors = [None, target, ObjectType.ANALOG_VALUE, ObjectType.from_raw(512),
                     ObjectType.from_raw(2**32 - 1), target]
        settings = dict(audit_level="audit_all",
                        auditable_operations=2, issue_confirmed_notifications=True)

        async def exercise(options: dict[str, Any], expected: list[Any] | None,
                           priority_bytes: bytes) -> None:
            server = BACnetServer.bip(device_instance=8, interface="127.0.0.1", port=0)
            server.add_audit_reporter(1, "Selected")
            server.configure_audit_recipient({"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 9)})
            configure = cast(Callable[..., None], server.configure_audit_reporters)
            # Every case replaces a non-default configuration, including removal
            # by explicit None and omission. Inputs are copied, not retained.
            configure([{"instance": 1, **settings, 'monitored_objects': [target], 'audit_priority_filter': 0}])
            configure([{"instance": 1, **settings, **options}])
            for invalid in (
                {"monitored_objects": [None, True], "audit_priority_filter": 0},
                {"monitored_objects": [], "audit_priority_filter": 65536},
                {"monitored_objects": [], "audit_priority_filter": 0, "auditable_operations": 1 << 16},
            ):
                with self.assertRaises((TypeError, ValueError, OverflowError)):
                    configure([{"instance": 1, **{**settings, **invalid}}])
            if isinstance(options.get("monitored_objects"), list):
                options["monitored_objects"].clear()
            self.assertEqual(getattr(server, "_pending_registration_count")(), 1)
            await server.start()
            try:
                reporter = ObjectIdentifier(ObjectType.AUDIT_REPORTER, 1)
                self.assertEqual(await server.read_property(reporter, PropertyIdentifier.AUDIT_PRIORITY_FILTER),
                                 PropertyValue.bit_string(0, priority_bytes))
                if expected is None:
                    with self.assertRaises(BacnetProtocolError) as raised:
                        await server.read_property(reporter, PropertyIdentifier.MONITORED_OBJECTS)
                    self.assertEqual(raised.exception.error_code, ErrorCode.UNKNOWN_PROPERTY.to_raw())
                else:
                    self.assertEqual((await server.read_property(reporter, PropertyIdentifier.MONITORED_OBJECTS)).value,
                                     expected)
                    self.assertEqual((await server.read_property(reporter, PropertyIdentifier.MONITORED_OBJECTS, 0)).value,
                                     len(expected))
                    for index, value in enumerate(expected, 1):
                        self.assertEqual((await server.read_property(reporter, PropertyIdentifier.MONITORED_OBJECTS, index)).value,
                                         value)
            finally:
                await server.stop()

        for options, expected, priority_bytes in (
            ({}, None, b"\xff\xff"),
            ({"monitored_objects": None, "audit_priority_filter": None}, None, b"\xff\xff"),
            ({"monitored_objects": [], "audit_priority_filter": 0}, [], b"\x00\x00"),
            ({"monitored_objects": [None, None], "audit_priority_filter": 65535}, [None, None], b"\xff\xff"),
            ({"monitored_objects": selectors, "audit_priority_filter": 1 << 7},
             [None, target, ObjectType.ANALOG_VALUE.to_raw(), 512, 2**32 - 1, target], b"\x01\x00"),
            ({"monitored_objects": [ObjectType.from_raw(1023)], "audit_priority_filter": 1 << 15},
             [1023], b"\x00\x01"),
        ):
            with self.subTest(options=options):
                asyncio.run(bounded_reporter_test(exercise(options, expected, priority_bytes)))

    def test_a_repeated_reporter_is_refused_at_the_call(self) -> None:
        server = BACnetServer.bip(device_instance=8)
        server.add_audit_reporter(1, "Selected")
        settings = dict(audit_level="audit_all",
                        auditable_operations=2, issue_confirmed_notifications=False)
        server.configure_audit_recipient({"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 9)})
        configure = cast(Callable[..., None], server.configure_audit_reporters)
        configure([{"instance": 1, **settings}])
        with self.assertRaisesRegex(ValueError, "duplicate object identifier"):
            server.add_audit_reporter(1, "Duplicate")
        self.assertEqual(getattr(server, "_pending_registration_count")(), 1)
        configure([{"instance": 1, **{**settings, "audit_level": "none"}}])

    def test_reporter_configuration_is_held_while_a_start_holds_it(self) -> None:
        async def exercise() -> None:
            # No live SC destination claim: missing local TLS files fail the start, which gives the objects back.
            with tempfile.TemporaryDirectory() as directory:
                missing = str(Path(directory) / "missing.pem")
                server = BACnetServer.sc(device_instance=8, hub="wss://localhost:1",
                                         vmac=b"\x02" * 6, device_uuid=b"\x01" * 16,
                                         ca_cert=missing, client_cert=missing, client_key=missing)
                server.add_audit_reporter(1, "Retryable")
                server.configure_audit_recipient({"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 9)})
                for level in ("audit_all", "none"):
                    server.configure_audit_reporters([{"instance": 1, 'audit_level': cast(Any, level), 'auditable_operations': 2, 'issue_confirmed_notifications': False, 'monitored_objects': [None], 'audit_priority_filter': 0}])
                    with self.assertRaisesRegex(RuntimeError, "TLS config error"):
                        await server.start()
                    self.assertEqual(getattr(server, "_pending_registration_count")(), 1)

            for configure_before_start in (False, True):
                with self.subTest(configure_before_start=configure_before_start):
                    server = BACnetServer.bip(device_instance=8, interface="127.0.0.1", port=0)
                    server.add_audit_reporter(2**22 - 2, "Frozen")
                    server.configure_audit_recipient({"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 0)})
                    def configure() -> None:
                        server.configure_audit_reporters([{"instance": 2**22 - 2, 'audit_level': "audit_all", 'auditable_operations': 2, 'issue_confirmed_notifications': True, 'monitored_objects': [ObjectType.ANALOG_VALUE], 'audit_priority_filter': 1 << 7}])
                    if configure_before_start:
                        configure()
                    starting = server.start()
                    with self.assertRaises(RuntimeError):
                        configure()  # Before await: ownership already transferred.
                    await starting
                    try:
                        with self.assertRaises(RuntimeError):
                            configure()
                    finally:
                        await server.stop()
                    # The run took the Reporter object; the configuration
                    # opens again once it stops (#2617), for the Reporter
                    # added again.
                    with self.assertRaisesRegex(ValueError, "no pending Audit Reporter"):
                        configure()
                    server.add_audit_reporter(2**22 - 2, "Frozen")
                    configure()
        asyncio.run(bounded_reporter_test(exercise()))

    def test_reporter_loopback_production_filters_replacement_and_unresolved_recipient(self) -> None:
        # A public network write is the source, not a constructed AuditNotification.
        for level, operations, confirmed, bound, expected in (
            ("audit_all", 2, False, True, 1),
            ("audit_all", 2, True, True, 1),
            ("none", 2, False, True, 0),
            ("audit_all", 0, True, True, 0),
            ("audit_all", 1, False, True, 0),  # READ does not select WRITE.
            ("audit_config", 2, False, True, 0),  # Present_Value is operational.
            ("audit_all", 2, True, False, 0),
            (None, 0, False, True, 0),  # add_audit_reporter alone remains inert.
        ):
            with self.subTest(level=level, operations=operations, confirmed=confirmed, bound=bound):
                asyncio.run(bounded_reporter_test(
                    self._exercise_reporter(level, operations, confirmed, bound, expected)))

    def test_reporter_loopback_selectors_and_priority_masks(self) -> None:
        target = ObjectIdentifier(ObjectType.ANALOG_VALUE, 1)
        other = ObjectIdentifier(ObjectType.ANALOG_VALUE, 2)
        # Each case makes a real commandable Present_Value write, even when its
        # record is suppressed. Both matching and nonmatching priorities matter.
        for selectors, mask, priority, expected in (
            (None, None, None, 1),
            ([], None, None, 0),
            ([None, None], None, None, 0),
            ([target], 65535, 8, 1),
            ([other], 65535, 8, 0),
            ([ObjectType.ANALOG_VALUE], 65535, None, 1),
            ([ObjectType.BINARY_VALUE], 65535, None, 0),
            ([None, target, target, ObjectType.ANALOG_VALUE, None], 65535, None, 1),
            (None, 0, 8, 0),
            (None, 0, None, 0),
            ([target], 1 << 7, 8, 1),
            ([target], 1 << 7, None, 0),
            ([target], 1 << 15, None, 1),
            ([target], 1 << 15, 8, 0),
        ):
            with self.subTest(selectors=selectors, mask=mask, priority=priority):
                asyncio.run(bounded_reporter_test(self._exercise_reporter(
                    "audit_all", 2, True, True, expected,
                    filters={"monitored_objects": selectors, "audit_priority_filter": mask},
                    priority=priority)))
        # Enabled Reporter-target writes bypass selection, WRITE and priorities.
        asyncio.run(bounded_reporter_test(self._exercise_reporter(
            "audit_config", 0, True, True, 1,
            filters={"monitored_objects": [], "audit_priority_filter": 0}, reporter_target=True)))

    async def _exercise_reporter(self, level: str | None, operations: int, confirmed: bool,
                                 bound: bool, expected: int, *, filters: dict[str, Any] | None = None,
                                 priority: int | None = None, reporter_target: bool = False) -> None:
        with tempfile.TemporaryDirectory() as directory:
            parent = BACnetServer.bip(device_instance=9, interface="127.0.0.1", port=0,
                                      broadcast_address="127.0.0.1")
            storage = str(Path(directory) / "parent")
            parent.add_audit_log(7, "Receiver", storage, buffer_size=10)
            parent.configure_audit_notification_sink(7, policy="allow_all")
            child = BACnetServer.bip(device_instance=8, interface="127.0.0.1", port=0,
                                     broadcast_address="127.0.0.1")
            child.add_audit_reporter(0, "Selected")
            child.add_audit_reporter(1, "Unselected")
            child.add_analog_value(1, "Writable")
            await parent.start()
            try:
                parent_address = await parent.local_address()
                # Both configuration orders are supported.
                if bound and confirmed:
                    child.add_device_binding(9, parent_address)
                if level is not None:
                    child.configure_audit_recipient({"kind": "device", "object_identifier": ObjectIdentifier(ObjectType.DEVICE, 9)})
                    child.configure_audit_reporters([{"instance": 0, 'audit_level': "none", 'auditable_operations': 0, 'issue_confirmed_notifications': not confirmed, 'monitored_objects': [], 'audit_priority_filter': 0}])
                    child.configure_audit_reporters([{"instance": 0, 'audit_level': cast(Any, level), 'auditable_operations': operations, 'issue_confirmed_notifications': confirmed, **(filters or {})}])
                    with self.assertRaises(ValueError):
                        child.configure_audit_reporters([{"instance": 99, 'audit_level': "audit_all", 'auditable_operations': 2, 'issue_confirmed_notifications': True}])
                    with self.assertRaises(ValueError):
                        child.configure_audit_reporters([{"instance": 0, 'audit_level': "none", 'auditable_operations': 1 << 16, 'issue_confirmed_notifications': True}])
                    invalid_filters: list[dict[str, Any]] = [
                        {"monitored_objects": [True]}, {"audit_priority_filter": 65536},
                    ]
                    for invalid in invalid_filters:
                        with self.assertRaises((TypeError, ValueError, OverflowError)):
                            child.configure_audit_reporters([{"instance": 0, 'audit_level': "none", 'auditable_operations': 0, 'issue_confirmed_notifications': not confirmed, **invalid}])
                if bound and not confirmed:
                    child.add_device_binding(9, parent_address)
                await child.start()
                try:
                    reporter = ObjectIdentifier(ObjectType.AUDIT_REPORTER, 0)
                    reliability = 10 if not bound else 0
                    self.assertEqual((await child.read_property(reporter, PropertyIdentifier.RELIABILITY)).value, reliability)
                    self.assertEqual(await child.read_property(reporter, PropertyIdentifier.STATUS_FLAGS),
                                     PropertyValue.bit_string(4, b"\x40" if not bound else b"\x00"))
                    self.assertIs((await child.read_property(reporter, PropertyIdentifier.ISSUE_CONFIRMED_NOTIFICATIONS)).value, confirmed)
                    target = reporter if reporter_target else ObjectIdentifier(ObjectType.ANALOG_VALUE, 1)
                    prop = PropertyIdentifier.DESCRIPTION if reporter_target else PropertyIdentifier.PRESENT_VALUE
                    value = PropertyValue.character_string("AR") if reporter_target else PropertyValue.real(42.5)
                    query = cast("AuditLogQueryRequestInput", {
                        "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 7),
                        "query_parameters": {"kind": "by_target", "target_device_identifier":
                            ObjectIdentifier(ObjectType.DEVICE, 8), "successful_actions_only": 0},
                        "requested_count": 10,
                    })
                    async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                                broadcast_address="127.0.0.1", apdu_timeout_ms=2_000) as client:
                        before = audit_snapshot(storage)
                        child_address = await child.local_address()
                        # Exercise repeated unresolved operations beyond the delivery permit count.
                        for _ in range(1 if bound else 65):
                            await client.write_property(child_address, target, prop, value, priority=priority)
                        self.assertEqual(await child.read_property(target, prop), value)
                        if expected:
                            async with asyncio.timeout(5):
                                while True:
                                    ack = await client.audit_log_query_typed(parent_address, query)
                                    if ack["records"]:
                                        break
                                    await asyncio.sleep(0.01)
                            self.assertEqual(len(ack["records"]), 1)
                            datum = ack["records"][0]["record"]["datum"]
                            assert datum["kind"] == "audit_notification"
                            notification = datum["audit_notification"]
                            self.assertEqual(notification["operation"], AuditOperation.WRITE)
                            self.assertEqual(notification["target_device"], device_recipient(8))
                            self.assertEqual(notification["target_object"], target)
                            self.assertEqual(notification["target_property"], {
                                "property_identifier": prop, "property_array_index": None})
                            self.assertIsNone(notification["result"])
                            self.assertEqual(notification["target_priority"], None if reporter_target else priority or 16)
                            self.assertEqual(notification["target_value"], b"\x73\x00AR" if reporter_target
                                             else bytes.fromhex("44 422a0000"))
                            self.assertIsNotNone(notification["target_timestamp"])
                        # Observe counts throughout a bounded negative window. Pace polls
                        # to avoid exhausting transaction IDs; elapsed time alone is not
                        # evidence of delivery/suppression. Core tests prove queue bounds.
                        until = asyncio.get_running_loop().time() + 0.15
                        while True:
                            ack = await client.audit_log_query_typed(parent_address, query)
                            self.assertEqual(len(ack["records"]), expected)
                            self.assertEqual((await parent.read_property(query["audit_log"], PropertyIdentifier.RECORD_COUNT)).value, expected)
                            if asyncio.get_running_loop().time() >= until:
                                break
                            await asyncio.sleep(0.01)
                        if not expected:
                            self.assertEqual(audit_snapshot(storage), before)
                        self.assertEqual((await child.read_property(reporter, PropertyIdentifier.RELIABILITY)).value, reliability)
                finally:
                    await child.stop()
            finally:
                await parent.stop()

    def test_direct_binding_rejects_incompatible_shapes_without_reserving_device(self) -> None:
        server = BACnetServer.bip(device_instance=8)
        for device, address in enumerate((
            "bip6:1234", "bip6:0x40ABCD", "0", "254", "mstp:7",
            "01:02", "01:02:03:04:05", "01:02:03:04:05:06:07",
            "00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:01:ba:c0",
        )):
            with self.subTest(address=address):
                with self.assertRaisesRegex(ValueError, "exactly 6 bytes"):
                    server.add_device_binding(device, address)
                # The rejected attempt cannot reserve this identifier.
                server.add_device_binding(device, ADDRESS)
                with self.assertRaisesRegex(ValueError, "duplicate configured Device"):
                    server.add_device_binding(device, "7f:00:00:01:ba:c0")

    def test_direct_binding_rejects_non_bip_transports_before_retention(self) -> None:
        async def exercise() -> None:
            with tempfile.TemporaryDirectory() as directory:
                missing = str(Path(directory) / "missing.pem")
                cases: list[tuple[BACnetServer, str, type[Exception], str]] = [
                    # An address of the documentation range, which this host
                    # doesn't have.
                    (BACnetServer.ipv6(8, interface="2001:db8::1"),
                     "bip6:1234", OSError, "2001:db8::1|[Aa]ddress"),
                    (BACnetServer.mstp(8, serial_port=missing),
                     "mstp:7", OSError, "Serial open failed"),
                    (BACnetServer.sc(8, hub="wss://localhost:1", vmac=b"\x02" * 6,
                                     device_uuid=b"\x01" * 16, ca_cert=missing,
                                     client_cert=missing, client_key=missing),
                     "01:02:03:04:05:06", RuntimeError, "TLS config error"),
                ]
                for server, address, startup_error, message in cases:
                    with self.subTest(address=address):
                        # Both the transport's own syntax and a six-byte B/IP shape fail.
                        # Exceed core binding capacity with rejected calls: if retained,
                        # startup would fail capacity validation instead of local setup.
                        for device in range(4097):
                            with self.assertRaisesRegex(ValueError, "^device bindings need a B/IP"):
                                server.add_device_binding(device, address if device % 2 else ADDRESS)
                        # Deliberately invalid setup stops before sockets, TLS dialing or serial I/O.
                        with self.assertRaisesRegex(startup_error, message):
                            await server.start()

        asyncio.run(exercise())

    def test_parent_validation_preserves_pending_identity_and_configuration(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            server = BACnetServer.bip(device_instance=8, interface="127.0.0.1", port=0)
            configure = cast(Callable[..., None], server.configure_audit_log_parent)
            parent = {"parent_device_instance": 9, "parent_audit_log_instance": 7}
            with self.assertRaisesRegex(ValueError, "no pending Audit Log"):
                configure(1, **parent)
            server.add_analog_value(1, "Not a log")
            with self.assertRaisesRegex(ValueError, "no pending Audit Log"):
                configure(1, **parent)
            server.add_audit_log(1, "Child", str(Path(directory) / "child"))
            server.configure_audit_notification_sink(1, policy="allow_all")
            configure(1, parent_device_instance=0, parent_audit_log_instance=2**22 - 1)
            configure(1, parent_device_instance=2**22 - 1, parent_audit_log_instance=0)
            configure(1, **parent)
            for name in ("instance", *parent):
                for invalid in (2**22, True, 1.0, "1", None):
                    with self.subTest(field=name, value=invalid), self.assertRaises(ValueError):
                        configure(**{**{"instance": 1, **parent}, name: invalid})
                for invalid in (-1, 2**100):  # outside unsigned32 (#1360)
                    with self.subTest(field=name, value=invalid), self.assertRaises(OverflowError):
                        configure(**{**{"instance": 1, **parent}, name: invalid})
            with self.assertRaisesRegex(ValueError, "must be remote"):
                configure(1, parent_device_instance=8, parent_audit_log_instance=7)
            with self.assertRaises(TypeError):
                configure(1, 9, 7)
            with self.assertRaises(TypeError):
                configure(1, parent_device_instance=9)
            self.assertEqual(getattr(server, "_pending_registration_count")(), 2)

            async def inspect_parent() -> None:
                await server.start()
                try:
                    value = await server.read_property(
                        ObjectIdentifier(ObjectType.AUDIT_LOG, 1), PropertyIdentifier.MEMBER_OF,
                    )
                    self.assertEqual(value.tag, "tagged")
                    # Independent context [0] Device:9, context [1] AuditLog:7.
                    self.assertEqual(value.octets, bytes.fromhex("0c 02000009 1c 0f400007"))
                    self.assertEqual(
                        [(node.tag_number, node.value) for node in value.value],
                        [(0, bytes.fromhex("02000009")), (1, bytes.fromhex("0f400007"))],
                    )
                    # No binding is inferred: the existing Rust health behavior remains visible.
                    reliability = await server.read_property(
                        ObjectIdentifier(ObjectType.AUDIT_LOG, 1), PropertyIdentifier.RELIABILITY,
                    )
                    # The selected sink has no binding: startup must not invent one.
                    self.assertEqual(reliability.value, 10)  # CONFIGURATION_ERROR
                finally:
                    await server.stop()

            asyncio.run(inspect_parent())

    def test_a_repeated_audit_log_is_refused_at_the_call(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            server = BACnetServer.bip(device_instance=8)
            server.add_audit_log(1, "Child", str(Path(directory) / "child"))
            server.configure_audit_log_parent(1, parent_device_instance=9, parent_audit_log_instance=7)
            with self.assertRaisesRegex(ValueError, "duplicate object identifier"):
                server.add_audit_log(1, "Duplicate", str(Path(directory) / "duplicate"))
            self.assertEqual(getattr(server, "_pending_registration_count")(), 1)
            server.configure_audit_log_parent(1, parent_device_instance=10, parent_audit_log_instance=2)

    def test_forwarding_configuration_is_held_while_a_start_holds_it(self) -> None:
        async def exercise() -> None:
            with tempfile.TemporaryDirectory() as directory:
                server = BACnetServer.bip(device_instance=8, interface="127.0.0.1", port=0)
                server.add_audit_log(1, "Child", str(Path(directory) / "child"))

                def rejected() -> None:
                    for address in (ADDRESS, "bip6:1234", "mstp:7", "01:02"):
                        with self.subTest(frozen_address=address), self.assertRaises(RuntimeError):
                            server.add_device_binding(9, address)
                    # Existing malformed-input precedence still applies before lifecycle checks.
                    with self.assertRaises(ValueError):
                        server.add_device_binding(9, "not-an-address")
                    with self.assertRaises(RuntimeError):
                        server.configure_audit_log_parent(
                            1, parent_device_instance=9, parent_audit_log_instance=7,
                        )

                starting = server.start()
                rejected()  # No await: covers the startup-in-flight gap.
                await starting
                try:
                    rejected()
                finally:
                    await server.stop()
                # The configuration is the server's, not the run's (#2617):
                # after stop it changes again, for the next start; the run
                # took the Audit Log, so it is added again first.
                server.add_device_binding(9, ADDRESS)
                server.add_audit_log(1, "Child", str(Path(directory) / "child"))
                server.configure_audit_log_parent(
                    1, parent_device_instance=9, parent_audit_log_instance=7,
                )

        asyncio.run(exercise())

    def test_direct_binding_capacity_rejected_before_registration_transfer(self) -> None:
        server = BACnetServer.bip(device_instance=8)
        server.add_analog_value(1, "Preserved")
        for device in range(4097):
            server.add_device_binding(device, ADDRESS)
        for _ in range(2):
            with self.assertRaisesRegex(ValueError, "configured binding capacity exceeded"):
                _unused = server.start()
            self.assertEqual(getattr(server, "_pending_registration_count")(), 1)

    def test_direct_parent_forwarding_is_queryable_and_durable(self) -> None:
        for hex_address in (False, True):
            with self.subTest(hex_address=hex_address):
                asyncio.run(self._exercise_parent_forwarding(hex_address))

    async def _exercise_parent_forwarding(self, hex_address: bool) -> None:
        with tempfile.TemporaryDirectory() as directory:
            def logger(device: int, instance: int, name: str) -> BACnetServer:
                server = BACnetServer.bip(
                    device_instance=device, interface="127.0.0.1", port=0,
                    broadcast_address="127.0.0.1",
                )
                server.add_audit_log(instance, name, str(Path(directory) / name), buffer_size=10)
                server.configure_audit_notification_sink(instance, policy="allow_all")
                return server

            parent = logger(9, 7, "parent")
            child = logger(8, 1, "child")
            child.add_audit_log(2, "Nonselected", str(Path(directory) / "nonselected"))
            await parent.start()
            try:
                parent_address = await parent.local_address()
                binding_address = parent_address
                if hex_address:
                    ip, port = parent_address.split(":")
                    binding_address = (socket.inet_aton(ip) + int(port).to_bytes(2, "big")).hex(":")
                child.add_device_binding(9, binding_address)
                with self.assertRaisesRegex(ValueError, "duplicate configured Device"):
                    child.add_device_binding(9, "127.0.0.1:1")
                child.configure_audit_log_parent(1, parent_device_instance=99, parent_audit_log_instance=3)
                child.configure_audit_log_parent(1, parent_device_instance=9, parent_audit_log_instance=7)
                with self.assertRaises(ValueError):
                    child.configure_audit_log_parent(99, parent_device_instance=99, parent_audit_log_instance=3)
                await child.start()
                try:
                    oid = ObjectIdentifier(ObjectType.AUDIT_LOG, 1)
                    member = await child.read_property(oid, PropertyIdentifier.MEMBER_OF)
                    self.assertEqual(member.octets, bytes.fromhex("0c 02000009 1c 0f400007"))
                    for property_id, expected in (
                        (PropertyIdentifier.DELETE_ON_FORWARD, False),
                        (PropertyIdentifier.ISSUE_CONFIRMED_NOTIFICATIONS, True),
                        (PropertyIdentifier.RELIABILITY, 0),  # NO_FAULT_DETECTED
                    ):
                        self.assertEqual((await child.read_property(oid, property_id)).value, expected)
                    async with BACnetClient.bip(
                        interface="127.0.0.1", port=0, broadcast_address="127.0.0.1",
                        apdu_timeout_ms=2_000,
                    ) as client:
                        child_address = await child.local_address()
                        child_query = cast("AuditLogQueryRequestInput", target_query())
                        parent_query = cast("AuditLogQueryRequestInput", {
                            **child_query, "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 7),
                        })
                        self.assertEqual((await client.audit_log_query_typed(parent_address, parent_query))["records"], [])
                        notification = cast("AuditNotificationInput", {
                            **minimal_notification(AuditOperation.WRITE),
                            "source_comment": "child to parent",
                            "target_value": b"\x21\x2a",
                        })
                        # Existing public producer operation; no private append or mocked transport.
                        await client.confirmed_audit_notification_typed(
                            child_address, {"notifications": [notification]},
                        )
                        self.assertEqual(len((await client.audit_log_query_typed(child_address, child_query))["records"]), 1)
                        # Child ACK proves only child commit, not parent delivery. Observe parent
                        # commit with a bounded query loop, not a fixed dispatch-order sleep.
                        async with asyncio.timeout(5):
                            while True:
                                forwarded = await client.audit_log_query_typed(parent_address, parent_query)
                                if forwarded["records"]:
                                    break
                                await asyncio.sleep(0.01)
                        self.assertEqual(len(forwarded["records"]), 1)
                        datum = forwarded["records"][0]["record"]["datum"]
                        assert datum["kind"] == "audit_notification"
                        saved = datum["audit_notification"]
                        for key in ("source_device", "target_device", "operation", "source_comment", "target_value"):
                            self.assertEqual(saved[key], notification.get(key))
                        self.assertIsNone(saved["result"])
                        self.assertEqual((await client.audit_log_query_typed(child_address, {
                            **child_query, "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 2),
                        }))["records"], [])
                finally:
                    await child.stop()
            finally:
                await parent.stop()

            # Reconstruct both real file-backed objects. Success never deletes the child record;
            # parent configuration is local-only, not recovered from the durable snapshots.
            for device, instance, name in ((8, 1, "child"), (9, 7, "parent")):
                reopened = logger(device, instance, name)
                await reopened.start()
                try:
                    with self.assertRaises(BacnetProtocolError) as raised:
                        await reopened.read_property(
                            ObjectIdentifier(ObjectType.AUDIT_LOG, instance), PropertyIdentifier.MEMBER_OF,
                        )
                    self.assertEqual(raised.exception.error_code, ErrorCode.UNKNOWN_PROPERTY.to_raw())
                    async with BACnetClient.bip(
                        interface="127.0.0.1", port=0, broadcast_address="127.0.0.1",
                    ) as client:
                        ack = await client.audit_log_query_typed(await reopened.local_address(), {
                            **child_query, "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, instance),
                        })
                        self.assertEqual(len(ack["records"]), 1)
                        datum = ack["records"][0]["record"]["datum"]
                        assert datum["kind"] == "audit_notification"
                        self.assertEqual(datum["audit_notification"]["source_comment"], "child to parent")
                finally:
                    await reopened.stop()

    async def _exercise_static_receiver(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            storage = str(Path(directory) / "receiver")

            def receiver() -> BACnetServer:
                server = BACnetServer.bip(
                    device_instance=503_512,
                    interface="127.0.0.1",
                    port=0,
                    broadcast_address="127.0.0.1",
                )
                server.add_audit_log(1, "Receiver", storage, buffer_size=10)
                # A second log must never become the sink by iteration order.
                server.add_audit_log(2, "Other", str(Path(directory) / "other"))
                server.configure_audit_notification_sink(2, policy="deny_all")
                server.configure_audit_notification_sink(1, policy="allow_all")
                with self.assertRaises(ValueError):
                    server.configure_audit_notification_sink(99, policy="deny_all")
                return server

            server = receiver()
            await server.start()
            try:
                with self.assertRaises(RuntimeError):
                    server.configure_audit_notification_sink(2, policy="deny_all")
                address = await server.local_address()
                async with BACnetClient.bip(
                    interface="127.0.0.1", port=0,
                    broadcast_address="127.0.0.1", apdu_timeout_ms=2_000,
                ) as client:
                    confirmed = cast("AuditNotificationInput", {
                        **minimal_notification(AuditOperation.WRITE),
                        "source_timestamp": BACnetTimeStamp.sequence_number(17),
                        "source_comment": "confirmed",
                        "target_property": {
                            "property_identifier": PropertyIdentifier.PRESENT_VALUE,
                            "property_array_index": 2**64 - 1,
                        },
                        # Application Unsigned containing a value above 2**53.
                        "target_value": b"\x25\x08\xff\xff\xff\xff\xff\xff\xff\xff",
                        "current_value": None,
                        "result": None,
                    })
                    unconfirmed = cast("AuditNotificationInput", {
                        **minimal_notification(AuditOperation.READ),
                        "source_comment": "unconfirmed",
                        "target_timestamp": BACnetTimeStamp.sequence_number(18),
                        "result": (ErrorClass.PROPERTY, ErrorCode.OTHER),
                    })
                    self.assertIsNone(await client.confirmed_audit_notification_typed(
                        address, {"notifications": [confirmed, cast("AuditNotificationInput", {
                            **minimal_notification(), "source_comment": "batch item 2",
                        })]},
                    ))
                    query = cast("AuditLogQueryRequestInput", target_query())
                    query["query_parameters"]["successful_actions_only"] = 0
                    # A confirmed ACK already means both records committed.
                    self.assertEqual(len((await client.audit_log_query_typed(address, query))["records"]), 2)
                    self.assertIsNone(await client.unconfirmed_audit_notification_typed(
                        address, {"notifications": [unconfirmed, cast("AuditNotificationInput", {
                            **minimal_notification(), "source_comment": "batch item 4",
                        })]},
                    ))
                    # Unconfirmed completion means sent, not stored: poll the query
                    # under a deadline rather than assuming dispatch task ordering.
                    async with asyncio.timeout(3):
                        while True:
                            ack = await client.audit_log_query_typed(address, query)
                            if len(ack["records"]) == 4:
                                break
                            await asyncio.sleep(0.01)
                    self.assertIs(ack["no_more_items"], True)
                    records = ack["records"]
                    self.assertEqual([r["sequence_number"] for r in records], [4, 3, 2, 1])
                    datum = records[-1]["record"]["datum"]
                    assert datum["kind"] == "audit_notification"
                    saved = datum["audit_notification"]
                    assert saved["target_property"] is not None
                    assert saved["source_timestamp"] is not None
                    self.assertEqual(saved["target_property"]["property_array_index"], 2**64 - 1)
                    self.assertEqual(saved["target_value"], confirmed.get("target_value"))
                    self.assertEqual(saved["source_timestamp"].value, 17)
                    self.assertEqual(saved["source_device"], confirmed["source_device"])
                    self.assertEqual(saved["target_device"], confirmed["target_device"])
                    self.assertIsNone(saved["current_value"])
                    self.assertIsNone(saved["result"])
                    self.assertIsNone(saved["target_timestamp"])
                    datum = records[1]["record"]["datum"]
                    assert datum["kind"] == "audit_notification"
                    failed = datum["audit_notification"]
                    self.assertEqual(failed["result"], unconfirmed.get("result"))
                    self.assertIsNone(failed["source_timestamp"])
                    self.assertEqual((await client.audit_log_query_typed(address, {
                        **query, "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 2),
                    }))["records"], [])
            finally:
                await server.stop()

            # Reopen the actual file-backed object, not just the same in-memory DB.
            reopened = receiver()
            await reopened.start()
            try:
                async with BACnetClient.bip(
                    interface="127.0.0.1", port=0, broadcast_address="127.0.0.1",
                ) as client:
                    ack = await client.audit_log_query_typed(await reopened.local_address(), query)
                    self.assertEqual([r["sequence_number"] for r in ack["records"]], [4, 3, 2, 1])
                    datum = ack["records"][-1]["record"]["datum"]
                    assert datum["kind"] == "audit_notification"
                    saved = datum["audit_notification"]
                    assert saved["target_property"] is not None
                    self.assertEqual(saved["target_property"]["property_array_index"], 2**64 - 1)
                    self.assertEqual(saved["target_value"], confirmed.get("target_value"))
            finally:
                await reopened.stop()

    def test_receiver_wire_receipt_is_silent_after_reopen(self) -> None:
        asyncio.run(self._exercise_wire_receipt())

    async def _exercise_wire_receipt(self) -> None:
        # Ordinary loopback BACnet/IP fixtures: fixed outer Invoke ID permits
        # exact retransmission, which the high-level client intentionally hides.
        payload = bytes.fromhex("0e 2e 0c 02000001 2f 49 00 ae 0c 02000002 af 0f")
        confirmed = bytes.fromhex("81 0a 001c 01 04 00 05 2a 20") + payload
        unconfirmed = bytes.fromhex("81 0a 001a 01 00 10 0c") + payload
        loop = asyncio.get_running_loop()
        with tempfile.TemporaryDirectory() as directory, socket.socket(
            socket.AF_INET, socket.SOCK_DGRAM
        ) as peer:
            peer.bind(("127.0.0.1", 0))
            peer.setblocking(False)
            storage = str(Path(directory) / "wire")

            def receiver(policy: Literal["allow_all", "deny_all"]) -> BACnetServer:
                server = BACnetServer.bip(
                    device_instance=503_514, interface="127.0.0.1", port=0,
                    broadcast_address="127.0.0.1",
                )
                server.add_audit_log(1, "Wire Sink", storage)
                server.configure_audit_notification_sink(1, policy=policy)
                return server

            async def send(server: BACnetServer, frame: bytes) -> None:
                ip, port = (await server.local_address()).split(":")
                await loop.sock_sendto(peer, frame, (ip, int(port)))

            async def silence(server: BACnetServer, frame: bytes) -> None:
                await send(server, frame)
                with self.assertRaises(TimeoutError):
                    await asyncio.wait_for(loop.sock_recv(peer, 2048), 0.1)

            server = receiver("allow_all")
            await server.start()
            try:
                await send(server, confirmed)
                response = await asyncio.wait_for(loop.sock_recv(peer, 2048), 2)
                self.assertEqual(response, bytes.fromhex("81 0a 0009 01 00 20 2a 20"))
                committed = audit_snapshot(storage)
                self.assertTrue(committed)
                await silence(server, confirmed)
                self.assertEqual(audit_snapshot(storage), committed)
                await silence(server, unconfirmed)
            finally:
                await server.stop()

            # A fresh server/tracker still sees the durable receipt. Existing
            # duplicate-before-authorization semantics survive even deny_all.
            reopened = receiver("deny_all")
            await reopened.start()
            try:
                before = audit_snapshot(storage)
                await silence(reopened, confirmed)
                await silence(reopened, unconfirmed)
                self.assertEqual(audit_snapshot(storage), before)
                async with BACnetClient.bip(
                    interface="127.0.0.1", port=0, broadcast_address="127.0.0.1",
                ) as client:
                    query = cast("AuditLogQueryRequestInput", target_query())
                    ack = await client.audit_log_query_typed(await reopened.local_address(), query)
                    # The unconfirmed request has no receipt identity and these
                    # timestamp-free records are not eligible for merging.
                    self.assertEqual(len(ack["records"]), 2)
            finally:
                await reopened.stop()

    async def _exercise_live_server(self, policy: Literal["deny_all"] | None = None) -> None:
        with tempfile.TemporaryDirectory() as directory:
            server = BACnetServer.bip(
                device_instance=503_511,
                device_name="Typed Audit Artifact Test",
                interface="127.0.0.1",
                port=0,
                broadcast_address="127.0.0.1",
            )
            server.add_audit_log(
                1,
                "Audit Log",
                str(Path(directory) / "audit-log"),
                buffer_size=10,
            )
            if policy is not None:
                server.configure_audit_notification_sink(1, policy=policy)
            snapshot = audit_snapshot(str(Path(directory) / "audit-log"))
            await server.start()
            try:
                address = await server.local_address()
                async with BACnetClient.bip(
                    interface="127.0.0.1",
                    port=0,
                    broadcast_address="127.0.0.1",
                    apdu_timeout_ms=2_000,
                ) as client:
                    typed_query = cast(
                        Callable[[str, Any], Any], client.audit_log_query_typed
                    )
                    typed_confirmed = cast(
                        Callable[[str, Any], Any],
                        client.confirmed_audit_notification_typed,
                    )
                    typed_unconfirmed = cast(
                        Callable[[str, Any], Any],
                        client.unconfirmed_audit_notification_typed,
                    )
                    request = target_query()
                    parameters = request["query_parameters"]
                    before = (
                        tuple(request),
                        request["audit_log"],
                        request["requested_count"],
                        dict(parameters),
                    )
                    ack = await typed_query(address, MappingProxyType(request))
                    self.assertEqual(set(ack), {"audit_log", "records", "no_more_items"})
                    self.assertEqual(ack["audit_log"], request["audit_log"])
                    self.assertEqual(ack["records"], [])
                    self.assertIs(ack["no_more_items"], True)
                    self.assertEqual(
                        before,
                        (
                            tuple(request),
                            request["audit_log"],
                            request["requested_count"],
                            dict(parameters),
                        ),
                    )

                    # RB-20 Python end-to-end on an empty log: both choices ×
                    # all three filters return an honest empty page, and the
                    # widened ranges (u64 cursor, u16 count edges) are accepted.
                    for filter_value in (0, 1, 2):
                        for choice in (
                            {
                                "kind": "by_target",
                                "target_device_identifier": ObjectIdentifier(
                                    ObjectType.DEVICE, 2
                                ),
                                "successful_actions_only": filter_value,
                            },
                            {
                                "kind": "by_source",
                                "source_device_identifier": ObjectIdentifier(
                                    ObjectType.DEVICE, 1
                                ),
                                "successful_actions_only": filter_value,
                            },
                        ):
                            with self.subTest(filter=filter_value, kind=choice["kind"]):
                                choice_query = {
                                    "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 1),
                                    "query_parameters": choice,
                                    "requested_count": 10,
                                }
                                empty = await typed_query(address, choice_query)
                                self.assertEqual(empty["records"], [])
                                self.assertIs(empty["no_more_items"], True)
                    for count in (0, 1, 65_535):
                        with self.subTest(requested_count=count):
                            counted = await typed_query(
                                address, {**request, "requested_count": count}
                            )
                            self.assertEqual(counted["records"], [])
                            # No retained record can match, so even count=0 is
                            # exhaustion here (cf. the Rust count=0/later-match
                            # case, which reports more items).
                            self.assertIs(counted["no_more_items"], True)
                    for cursor in (0, 2**32, 2**64 - 1):
                        with self.subTest(cursor=cursor):
                            paged = await typed_query(
                                address,
                                {**request, "start_at_sequence_number": cursor},
                            )
                            self.assertEqual(paged["records"], [])
                            self.assertIs(paged["no_more_items"], True)

                    # Local conversion failure (no frame sent) versus a valid
                    # empty result: the former raises before transport, the
                    # latter returns an honest page.
                    with self.assertRaises(TypeError):
                        _unused = typed_query(
                            address, {**request, "requested_count": True}
                        )
                    with self.assertRaisesRegex(TypeError, "deprecated Boolean"):
                        _unused = typed_query(
                            address,
                            {
                                **request,
                                "query_parameters": {
                                    **parameters,
                                    "successful_actions_only": False,
                                },
                            },
                        )

                    # An unknown Audit Log instance is a protocol error, unlike
                    # an unknown filter value which is an honest empty page.
                    with self.assertRaises(BacnetProtocolError) as raised:
                        await typed_query(
                            address,
                            {
                                **request,
                                "audit_log": ObjectIdentifier(
                                    ObjectType.AUDIT_LOG, 99
                                ),
                            },
                        )
                    self.assertEqual(
                        raised.exception.error_class, ErrorClass.OBJECT.to_raw()
                    )
                    self.assertEqual(
                        raised.exception.error_code,
                        ErrorCode.UNKNOWN_OBJECT.to_raw(),
                    )

                    invalid = notification_request(
                        minimal_notification(AuditOperation.from_raw(16))
                    )
                    with self.assertRaises(ValueError):
                        _unused = typed_unconfirmed(address, invalid)

                    notification = notification_request(
                        {
                            **minimal_notification(AuditOperation.WRITE),
                            "source_timestamp": BACnetTimeStamp.sequence_number(1),
                            "target_property": {
                                "property_identifier": PropertyIdentifier.PRESENT_VALUE,
                                "property_array_index": None,
                            },
                            "target_value": None,
                            "result": None,
                        }
                    )
                    with self.assertRaises(BacnetProtocolError) as raised:
                        await typed_confirmed(address, notification)
                    self.assertEqual(
                        raised.exception.error_class, ErrorClass.SERVICES.to_raw()
                    )
                    self.assertEqual(
                        raised.exception.error_code,
                        ErrorCode.SERVICE_REQUEST_DENIED.to_raw(),
                    )
                    self.assertIsNone(
                        await typed_unconfirmed(address, notification)
                    )
                    self.assertEqual(
                        (await typed_query(address, request))["records"],
                        [],
                    )

                    raw_query = bytes(
                        [
                            0x0C,
                            0x0F,
                            0x40,
                            0x00,
                            0x01,
                            0x1E,
                            0x0E,
                            0x0C,
                            0x02,
                            0x00,
                            0x00,
                            0x02,
                            0x79,
                            0x01,
                            0x0F,
                            0x1F,
                            0x39,
                            0x05,
                        ]
                    )
                    self.assertEqual(
                        await client.audit_log_query(address, raw_query),
                        bytes([0x0C, 0x0F, 0x40, 0x00, 0x01, 0x1E, 0x1F, 0x29, 0x01]),
                    )
                    raw_notification = bytes(
                        [
                            0x0E,
                            0x2E,
                            0x0C,
                            0x02,
                            0x00,
                            0x00,
                            0x01,
                            0x2F,
                            0x49,
                            0x00,
                            0xAE,
                            0x0C,
                            0x02,
                            0x00,
                            0x00,
                            0x02,
                            0xAF,
                            0x0F,
                        ]
                    )
                    await client.unconfirmed_audit_notification(address, raw_notification)
                    # Give the no-response service time to dispatch, then check
                    # both durable slots, including receipt-only mutations.
                    await asyncio.sleep(0.05)
                    self.assertEqual((await typed_query(address, request))["records"], [])
                    self.assertEqual(
                        audit_snapshot(str(Path(directory) / "audit-log")), snapshot
                    )
            finally:
                await server.stop()


    def test_present_empty_audit_values_survive_typed_notification_and_query(self) -> None:
        asyncio.run(bounded_reporter_test(self._present_empty_audit_values()))

    async def _present_empty_audit_values(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            server = BACnetServer.bip(853, interface="127.0.0.1", port=0)
            server.add_audit_log(1, "empty-values", str(Path(directory) / "audit"), buffer_size=10)
            server.configure_audit_notification_sink(1, policy="allow_all")
            try:
                await server.start()
                async with BACnetClient.bip(interface="127.0.0.1", port=0) as client:
                    address = await server.local_address()
                    # Empty bytes, absence, and encoded NULL retain separate meanings.
                    for target, current in ((None, None), (b"", None), (None, b""), (b"", b""), (b"\x00", b"")):
                        notification = cast("AuditNotificationInput", {
                            **minimal_notification(AuditOperation.WRITE),
                            "target_value": target, "current_value": current,
                        })
                        await client.confirmed_audit_notification_typed(address, {"notifications": [notification]})
                    ack = await client.audit_log_query_typed(address, cast("AuditLogQueryRequestInput", target_query()))
                    saved = []
                    for record in ack["records"]:
                        datum = record["record"]["datum"]
                        self.assertEqual(datum["kind"], "audit_notification")
                        saved.append((datum["audit_notification"]["target_value"], datum["audit_notification"]["current_value"]))
                    # Audit queries return retained records newest-first.
                    self.assertEqual(saved, [(b"\x00", b""), (b"", b""), (None, b""), (b"", None), (None, None)])
            finally:
                await server.stop()



class WriteGroupAuditTests(unittest.TestCase):
    def test_a_write_group_is_audited_as_a_write_of_each_channel(self) -> None:
        # Installed loopback evidence for #1318: Device 8's Channel takes a
        # WriteGroup from an unbound client, and Device 9's Audit Log gets one
        # WRITE record of its Present_Value at the entry's priority, from the
        # client's address and with no invoke ID.
        asyncio.run(bounded_reporter_test(self._exercise()))

    async def _exercise(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            parent = BACnetServer.bip(device_instance=9, interface="127.0.0.1", port=0,
                                      broadcast_address="127.0.0.1")
            storage = str(Path(directory) / "parent")
            parent.add_audit_log(7, "Receiver", storage, buffer_size=10)
            parent.configure_audit_notification_sink(7, policy="allow_all")
            child = BACnetServer.bip(device_instance=8, interface="127.0.0.1", port=0,
                                     broadcast_address="127.0.0.1")
            child.add_audit_reporter(0, "Selected")
            child.add_channel(1, "CH-1", 11, control_groups=[27])
            await parent.start()
            try:
                child.add_device_binding(9, await parent.local_address())
                child.configure_audit_recipient(cast(Any, device_recipient(9)))
                child.configure_audit_reporters([{
                    "instance": 0, "audit_level": "audit_all", "auditable_operations": 2,
                    "issue_confirmed_notifications": True,
                }])
                await child.start()
                try:
                    query = cast("AuditLogQueryRequestInput", {
                        "audit_log": ObjectIdentifier(ObjectType.AUDIT_LOG, 7),
                        "query_parameters": {"kind": "by_target", "target_device_identifier":
                            ObjectIdentifier(ObjectType.DEVICE, 8), "successful_actions_only": 0},
                        "requested_count": 10,
                    })
                    async with BACnetClient.bip(interface="127.0.0.1", port=0,
                                                broadcast_address="127.0.0.1",
                                                apdu_timeout_ms=2_000) as client:
                        await client.write_group(
                            await child.local_address(), 27, 12,
                            [(11, 9, PropertyValue.real(5.0))],
                        )
                        async with asyncio.timeout(5):
                            while True:
                                ack = await client.audit_log_query_typed(
                                    await parent.local_address(), query)
                                if ack["records"]:
                                    break
                                await asyncio.sleep(0.01)
                    self.assertEqual(len(ack["records"]), 1)
                    datum = ack["records"][0]["record"]["datum"]
                    assert datum["kind"] == "audit_notification"
                    notification = datum["audit_notification"]
                    self.assertEqual(notification["operation"], AuditOperation.WRITE)
                    self.assertEqual(notification["target_device"], device_recipient(8))
                    self.assertEqual(notification["target_object"],
                                     ObjectIdentifier(ObjectType.CHANNEL, 1))
                    self.assertEqual(notification["target_property"], {
                        "property_identifier": PropertyIdentifier.PRESENT_VALUE,
                        "property_array_index": None})
                    self.assertEqual(notification["target_priority"], 9)
                    self.assertEqual(notification["target_value"], bytes.fromhex("44 40a00000"))
                    self.assertIsNone(notification["invoke_id"])
                    self.assertEqual(notification["source_device"]["kind"], "address")
                    self.assertIsNone(notification["result"])
                finally:
                    await child.stop()
            finally:
                await parent.stop()


if __name__ == "__main__":
    unittest.main()
