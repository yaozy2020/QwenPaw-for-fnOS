#!/usr/bin/env python3
"""飞牛端口监听检查：代码不会自动监听 IPv6 端口。

1. TcpListener / UdpSocket 的 bind 参数不得含 IPv6 字面量（::、[）、空 host 或 localhost。
2. --host 后的地址字面量不得是 IPv6。
3. 锁定关键监听来源：管理回环与内核固定 127.0.0.1、反代 host 为硬编码 IPv4、网关走 UDS。
   --check 同时执行第 3 项来源锁定和检测器正反样例自检；变量形式的 bind 地址由来源锁定覆盖。
"""
import re
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "supervisor" / "src"

BIND_CALL = re.compile(r"(?:std::net::|tokio::net::)?(TcpListener|UdpSocket)\s*::\s*bind\s*\(")
STRING_LITERAL = re.compile(r'"((?:[^"\\]|\\.)*)"')
HOST_ARG = re.compile(r'"--host"')

BAD_BIND_SAMPLES = (
    'TcpListener::bind(("::", 8080)).await',
    'std::net::TcpListener::bind(("[::1]:8080".parse::<SocketAddr>().unwrap())).unwrap()',
    'tokio::net::TcpListener::bind(("::1", port)).await',
    'TcpListener::bind(("", port)).await',
    'TcpListener::bind(("localhost", port)).await',
    'args(["app", "--host", "::"])',
)
GOOD_BIND_SAMPLES = (
    'TcpListener::bind(("127.0.0.1", port)).await',
    'TcpListener::bind(("0.0.0.0", port)).await',
)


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


def key_binding_problems(src: Path = SRC) -> list[str]:
    problems = []
    texts = {}
    for rel in ("main.rs", "gateway/web_proxy_manager.rs", "kernel.rs"):
        path = src / rel
        if not path.is_file():
            problems.append(f"关键监听来源文件缺失: {rel}")
        else:
            texts[rel] = path.read_text(encoding="utf-8")

    if "main.rs" in texts:
        main = texts["main.rs"]
        if 'TcpListener::bind(("127.0.0.1", requested_port))' not in main:
            problems.append("main.rs 管理回环绑定不再是 127.0.0.1:requested_port 硬编码字面量")
        if "gateway::bind(&path)" not in main:
            problems.append("main.rs 网关绑定不再走 UDS gateway::bind(&path)")

    if "gateway/web_proxy_manager.rs" in texts:
        proxy = texts["gateway/web_proxy_manager.rs"]
        if not re.search(r'let host = if public \{ "0\.0\.0\.0" \} else \{ "127\.0\.0\.1" \};', proxy):
            problems.append("web_proxy_manager.rs 反代 host 不再是公网 0.0.0.0 / 私有 127.0.0.1 硬编码分支")

    if "kernel.rs" in texts and not re.search(r'"--host",\s*"127\.0\.0\.1",', texts["kernel.rs"]):
        problems.append('kernel.rs 内核 --host 不再是硬编码 "127.0.0.1"')
    return problems


def detector_self_problems() -> list[str]:
    problems = []
    for sample in BAD_BIND_SAMPLES:
        if not find_violations(sample, "self-test"):
            problems.append(f"检测器自检失败：未识别违规样例 {sample}")
    for sample in GOOD_BIND_SAMPLES:
        if find_violations(sample, "self-test"):
            problems.append(f"检测器自检失败：误报合规样例 {sample}")
    return problems


def check_problems() -> list[str]:
    return production_problems() + key_binding_problems() + detector_self_problems()


class ListenAddressTests(unittest.TestCase):
    def test_sources_have_no_ipv6_listen(self):
        self.assertGreater(len(list(SRC.rglob("*.rs"))), 10)
        self.assertEqual(production_problems(), [])
        self.assertEqual(check_problems(), [])

    def test_key_listen_defaults_are_ipv4_or_uds(self):
        self.assertEqual(key_binding_problems(), [])

    def test_key_binding_lock_catches_variable_and_default_host_tampering(self):
        rels = ("main.rs", "gateway/web_proxy_manager.rs", "kernel.rs")
        with tempfile.TemporaryDirectory(prefix="qp-listen-lock-") as tmp:
            base = Path(tmp)
            for rel in rels:
                target = base / rel
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text((SRC / rel).read_text(encoding="utf-8"), encoding="utf-8")
            self.assertEqual(key_binding_problems(base), [])

            cases = (
                ("main.rs", "literal", 'TcpListener::bind(("127.0.0.1", requested_port))', "TcpListener::bind((bind_host, requested_port))"),
                ("main.rs", "literal", "gateway::bind(&path)", "TcpListener::bind((\"127.0.0.1\", 9000))"),
                ("gateway/web_proxy_manager.rs", "literal", 'let host = if public { "0.0.0.0" } else { "127.0.0.1" };', 'let host = "0.0.0.0";'),
                ("kernel.rs", "regex", r'("--host",\s*)"127\.0\.0\.1"', r'\1"host_arg"'),
            )
            for rel, kind, original, replacement in cases:
                path = base / rel
                pristine = path.read_text(encoding="utf-8")
                if kind == "literal":
                    self.assertIn(original, pristine)
                    tampered = pristine.replace(original, replacement, 1)
                else:
                    tampered, count = re.subn(original, replacement, pristine, count=1)
                    self.assertEqual(count, 1)
                path.write_text(tampered, encoding="utf-8")
                with self.subTest(file=rel, kind=kind):
                    self.assertNotEqual(key_binding_problems(base), [])
                path.write_text(pristine, encoding="utf-8")

    def test_detector_catches_ipv6_and_localhost_binds(self):
        for bad in BAD_BIND_SAMPLES:
            with self.subTest(bad=bad):
                self.assertTrue(find_violations(bad), bad)
        for good in GOOD_BIND_SAMPLES:
            with self.subTest(good=good):
                self.assertEqual(find_violations(good), [])
        self.assertEqual(detector_self_problems(), [])


if __name__ == "__main__":
    if "--check" in sys.argv:
        problems = check_problems()
        if problems:
            print("监听地址检查未通过（代码不得自动监听 IPv6）：")
            for item in problems:
                print("  -", item)
            sys.exit(1)
        print("监听地址检查通过：未绑定 IPv6 地址，关键监听来源已锁定且检测器自检通过")
    else:
        unittest.main()
