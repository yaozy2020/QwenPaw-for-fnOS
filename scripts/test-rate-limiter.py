#!/usr/bin/env python3
import ast
import importlib.util
from pathlib import Path
from types import SimpleNamespace
import unittest

from shipping_patch import shipping_patch, shipping_patches

SOURCE = shipping_patch()[1] / "payload/app/rate_limiter.py"
SPEC = importlib.util.spec_from_file_location("fnos_rate_limiter", SOURCE)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class LoginRateLimiterTests(unittest.TestCase):
    def test_read_only_checks_do_not_create_attacker_controlled_keys(self):
        limiter = MODULE.LoginRateLimiter()
        self.assertFalse(limiter.is_ip_rate_limited("203.0.113.1"))
        self.assertEqual(limiter.user_delay_seconds("unknown"), 0)
        limiter.clear_user_failed_attempts("unknown")
        self.assertEqual(len(limiter.ip_attempts), 0)
        self.assertEqual(len(limiter.user_attempts), 0)

    def test_ip_lock_does_not_lock_other_clients(self):
        limiter = MODULE.LoginRateLimiter()
        for _ in range(50):
            limiter.record_login_attempt("203.0.113.1", "owner", False)
        self.assertTrue(limiter.is_ip_locked("203.0.113.1"))
        self.assertFalse(limiter.is_ip_limited("203.0.113.2"))

    def test_attacker_controlled_tables_have_bounded_cardinality(self):
        limiter = MODULE.LoginRateLimiter()
        limiter.max_tracked_ips = 32
        limiter.max_tracked_users = 32
        for index in range(100):
            limiter.record_login_attempt(f"203.0.113.{index}", f"user-{index}", False)
        self.assertLessEqual(len(limiter.ip_attempts), 32)
        self.assertLessEqual(len(limiter.user_attempts), 32)
        self.assertLessEqual(len(limiter.locked_ips), 32)


class ManagedClientIpTests:
    @classmethod
    def setUpClass(cls):
        source = cls.payload / 'payload/app/auth.py'
        tree = ast.parse(source.read_text(encoding="utf-8"))
        nodes = [
            node for node in tree.body
            if isinstance(node, ast.Import)
            or (isinstance(node, ast.ImportFrom)
                and node.module == "ipaddress")
            or (isinstance(node, (ast.Assign, ast.AnnAssign))
                and any(isinstance(target, ast.Name) and target.id in {"_BRACKETED", "_V4_PORT", "_LOOPBACK", "_warned_untrusted_ips", "_MAX_WARN_IPS", "logger", "resolve_client_ip", "_CONSOLE_PUBLIC_PATHS", "_CONSOLE_PUBLIC_PREFIXES"} for target in ast.walk(node)))
            or (isinstance(node, ast.FunctionDef)
                and node.name in {"_normalize_ip", "_parse_networks", "_ip_in_networks", "_resolve_client_ip", "is_loopback_ip", "is_trusted_proxy"})
        ]
        middleware = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "AuthMiddleware")
        skip_auth = next(node for node in middleware.body if isinstance(node, ast.FunctionDef) and node.name == "_should_skip_auth")
        skip_auth.decorator_list = []
        nodes.append(skip_auth)
        cls.auth = {"__name__": "fnos_auth_client_ip_test", "Request": object, "HTTPConnection": object}
        exec(compile(ast.Module(body=nodes, type_ignores=[]), str(source), "exec"), cls.auth)
        cls.auth.update({
            "_get_config_cached": lambda: (SimpleNamespace(security=SimpleNamespace(allow_no_auth_hosts=["127.0.0.1", "::1"])), []),
            "is_auth_enabled": lambda: True,
            "has_registered_users": lambda: True,
            "get_route_path": lambda scope: scope["path"],
            "_PUBLIC_PATHS": set(),
            "_PUBLIC_PREFIXES": (),
        })
        entry_source = source.with_name("fnos_entry.py")
        entry_tree = ast.parse(entry_source.read_text(encoding="utf-8"))
        entry_nodes = [node for node in entry_tree.body if isinstance(node, ast.FunctionDef) and node.name == "_native_scope"]
        cls.entry = {}
        exec(compile(ast.Module(body=entry_nodes, type_ignores=[]), str(entry_source), "exec"), cls.entry)
        cls.entry["_PRIVATE"] = object()

    def request(self, scope, headers):
        scope.setdefault("path", "/api/auth/login")
        return SimpleNamespace(scope=scope, headers=headers, client=SimpleNamespace(host="127.0.0.1"), method="POST")

    def test_verified_managed_address_is_independent_of_proxy_config(self):
        scope = self.entry["_native_scope"]({
            "headers": [
                (b"x-fnos-entry-command", b"native"),
                (b"x-fnos-managed-client-ip", b"203.0.113.9"),
            ],
        })
        request = self.request(scope, {"x-forwarded-for": "192.0.2.1"})
        self.assertEqual(self.auth["_resolve_client_ip"](request), "203.0.113.9")

    def test_unmanaged_forwarded_header_is_not_trusted(self):
        scope = self.entry["_native_scope"]({
            "headers": [(b"x-fnos-managed-client-ip", b"203.0.113.9")],
        })
        self.assertNotIn("fnos_managed_client_ip", scope)
        request = self.request(scope, {"x-forwarded-for": "203.0.113.9"})
        self.assertEqual(self.auth["_resolve_client_ip"](request), "127.0.0.1")

    def test_direct_loopback_remains_available_for_cli_access(self):
        request = self.request({}, {})
        self.assertTrue(self.auth["_should_skip_auth"](request))


# 2.3.0.post1 predates the managed-client scope; baseline post1 and retained 2.3.1 implement it.
class BaselinePost1ClientIpTests(ManagedClientIpTests, unittest.TestCase):
    payload = dict(shipping_patches())['2.3.1.post1']


class Retained231ClientIpTests(ManagedClientIpTests, unittest.TestCase):
    payload = dict(shipping_patches())['2.3.1']


if __name__ == "__main__":
    unittest.main()
