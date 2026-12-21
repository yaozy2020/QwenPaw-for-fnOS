#!/usr/bin/env python3
"""飞牛端口监听检查：代码不会自动监听 IPv6 端口。

1. TcpListener / UdpSocket 的 bind 参数不得含 IPv6 字面量（::、[）、空 host 或 localhost。
2. --host 后的地址字面量不得是 IPv6。
3. 锁定关键监听来源：管理回环与内核固定 127.0.0.1、反代 host 为硬编码 IPv4、网关走 UDS。
"""
import re
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "supervisor" / "src"

BIND_CALL = re.compile(r"(?:std::net::|tokio::net::)?(TcpListener|UdpSocket)\s*::\s*bind\s*\(")
STRING_LITERAL = re.compile(r'"((?:[^"\\]|\\.)*)"')
HOST_ARG = re.compile(r'"--host"')


def call_argument(text: str, open_paren_index: int) -> str:
    depth = 0
    i = open_paren_index
    in_str = False
    while i < len(text):
        ch = text[i]
        if in_str:
            if ch == "\\":
                i += 2
                continue
            if ch == '"':
                in_str = False
        else:
            if ch == '"':
                in_str = True
            elif ch in "([{":
                depth += 1
            elif ch in ")]}":
                depth -= 1
                if depth == 0:
                    return text[open_paren_index + 1:i]
        i += 1
    raise ValueError("unbalanced parenthesis")


def find_violations(text: str, name: str = "src") -> list[str]:
    problems = []
    for m in BIND_CALL.finditer(text):
        kind = m.group(1)
        try:
            arg = call_argument(text, m.end() - 1)
        except ValueError:
            problems.append(f"{name}: {kind} 括号不配对")
            continue
        if "::" in arg or "[" in arg:
            problems.append(f'{name}: {kind}::bind 参数疑似绑定 IPv6：{arg.strip()[:80]}')
        elif '"localhost"' in arg or '""' in arg:
            problems.append(f'{name}: {kind}::bind 参数不得用 localhost/空 host：{arg.strip()[:80]}')
    for m in HOST_ARG.finditer(text):
        following = text[m.end():m.end() + 120]
        lit = STRING_LITERAL.search(following)
        if lit and ":" in lit.group(1):
            problems.append(f'{name}: --host 后的地址疑似 IPv6：{lit.group(1)}')
    return problems


def production_problems(root: Path = SRC) -> list[str]:
    problems = []
    for path in sorted(root.rglob("*.rs")):
        rel = path.relative_to(root).as_posix()
        if rel.startswith("bin/") or rel == "api/test_support.rs":
            continue
        problems.extend(find_violations(path.read_text(encoding="utf-8"), rel))
    return problems


class ListenAddressTests(unittest.TestCase):
    def test_sources_have_no_ipv6_listen(self):
        self.assertGreater(len(list(SRC.rglob("*.rs"))), 10)
        self.assertEqual(production_problems(), [])

    def test_key_listen_defaults_are_ipv4_or_uds(self):
        main = (SRC / "main.rs").read_text(encoding="utf-8")
        self.assertIn("TcpListener::bind((\"127.0.0.1\", requested_port))", main)
        self.assertIn("gateway::bind(&path)", main)

        proxy = (SRC / "gateway" / "web_proxy_manager.rs").read_text(encoding="utf-8")
        self.assertRegex(proxy, r'let host = if public \{ "0\.0\.0\.0" \} else \{ "127\.0\.0\.1" \};')

        kernel = (SRC / "kernel.rs").read_text(encoding="utf-8")
        self.assertRegex(kernel, r'"--host",\s*"127\.0\.0\.1",')

    def test_detector_catches_ipv6_and_localhost_binds(self):
        for bad in (
            'TcpListener::bind(("::", 8080)).await',
            'std::net::TcpListener::bind(("[::1]:8080".parse::<SocketAddr>().unwrap())).unwrap()',
            'tokio::net::TcpListener::bind(("::1", port)).await',
            'TcpListener::bind(("", port)).await',
            'TcpListener::bind(("localhost", port)).await',
        ):
            with self.subTest(bad=bad):
                self.assertTrue(find_violations(bad), bad)
        self.assertTrue(find_violations('args(["app", "--host", "::"])'))


if __name__ == "__main__":
    if "--check" in sys.argv:
        problems = production_problems()
        if problems:
            print("监听地址检查未通过（代码不得自动监听 IPv6）：")
            for item in problems:
                print("  -", item)
            sys.exit(1)
        print("监听地址检查通过：未绑定 IPv6 地址，监听为 Unix socket 或 IPv4")
    else:
        unittest.main()
