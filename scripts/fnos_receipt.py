"""Stage a fnOS inventory, then issue or verify a detached BuildReceipt."""

import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import struct
import tarfile
import tempfile
import zlib


from fnos_platform import PROFILES
INVENTORY = 'app/fnos-inventory.json'
SIGNATURE = {'META-INF/checksums.json', 'META-INF/developer.crt', 'META-INF/signature.json'}
HOOKS = {'cmd/main'} | {f'cmd/{action}_{step}' for action in ('install', 'upgrade', 'config', 'uninstall')
                        for step in ('init', 'callback')}
CONFIG = {'config/privilege', 'config/resource'}
OUTER = HOOKS | CONFIG | {'manifest', 'LICENSE', 'ICON.PNG', 'ICON_256.PNG',
                          'wizard/install', 'wizard/upgrade', 'wizard/uninstall'}
EXTRA = {
    'kimicode': {'cmd/acorn.cjs', 'cmd/acorn-LICENSE', 'cmd/lifecycle', 'cmd/engine-store.py', 'cmd/fnos_platform.py',
                 'cmd/engine_catalog.py', 'cmd/engine_download.py', 'cmd/engine_verify.py',
                 'cmd/engine_layout.py', 'cmd/engine_adapter.py', 'cmd/engine_publish.py',
                 'cmd/fnos-gh.py', 'cmd/runtime-environment.py', 'cmd/worktree-match.cjs',
                 'cmd/kimi-code-managed', 'cmd/kimi-code-sandbox'},
    'qwenpaw': {'wizard/config'},
}
PATCHES = {f'app/www/patches/qwenpaw-{v}-base-path' for v in ('2.3.0.post1', '2.3.1', '2.3.1.post1')}
LOCKS = {'app/bootstrap.lock', 'app/requirements.lock'}
MAX_FILE = 256 * 1024 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def encode(value):
    return (json.dumps(value, ensure_ascii=False, allow_nan=False, sort_keys=True, separators=(',', ':')) + '\n').encode()


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f'重复字段: {key!r}')
        result[key] = value
    return result


def decode(data):
    obj = json.loads(data.decode('utf-8'), object_pairs_hook=unique)
    require(isinstance(obj, dict), '需要 JSON 对象')
    return obj


def write(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        try:
            tmp.write(data)
            tmp.flush()
            os.fchmod(tmp.fileno(), 0o644)
            os.replace(tmp.name, path)
        finally:
            Path(tmp.name).unlink(missing_ok=True)
    return digest(data)


def check_profile(profile):
    require(isinstance(profile, dict) and set(profile) == {'project', 'version', 'signed', 'target', 'source', 'tools', 'locks'},
            'profile 字段不完整或未知')
    require(profile['project'] in ('kimicode', 'qwenpaw') and isinstance(profile['signed'], bool), '项目或签名类型无效')
    require(isinstance(profile['version'], str) and profile['version'], '版本无效')
    for key in ('source', 'tools', 'locks'):
        require(isinstance(profile[key], dict) and profile[key], f'profile 缺少 {key}')
    target = profile['target']
    require(isinstance(target, dict) and target.get('platform') in PROFILES, '未知平台')
    platform = target['platform']
    expected = PROFILES[platform]._asdict()
    require(encode(target) == encode(expected), f'{platform} 目标定义不符')


def check_elf(data, profile, path):
    require(len(data) >= 64 and data[:7] == b'\x7fELF\x02\x01\x01', f'{path}: 需要 ELF64 little-endian')
    kind, machine, version, entry, start = struct.unpack_from('<HHIQQ', data, 16)
    header, stride, count = struct.unpack_from('<HHH', data, 52)
    kinds = (3,) if profile['project'] == 'kimicode' else (2, 3)
    require(kind in kinds and machine == profile['target']['elf_machine'] and version == 1,
            f'{path}: ELF 类型或架构不符')
    require(header == 64 and stride == 56 and 0 < count <= 128 and 64 <= start <= len(data) - stride * count,
            f'{path}: ELF 程序头无效')
    executable = False
    for pos in range(start, start + stride * count, stride):
        segment, flags, offset, address, _, size, memory = struct.unpack_from('<IIQQQQQ', data, pos)
        require(segment != 3, f'{path}: 动态解释器 PT_INTERP')
        if segment == 1:
            require(size <= memory and offset + size <= len(data), f'{path}: 非法 ELF 加载段')
            if flags & 1 and entry and address <= entry < address + size:
                executable = True
        if segment == 2:
            require(size and size % 16 == 0 and offset + size <= len(data), f'{path}: 非法 PT_DYNAMIC')
            for i in range(offset, offset + size, 16):
                tag, = struct.unpack_from('<Q', data, i)
                if tag == 0:
                    break
                require(tag != 1, f'{path}: 动态依赖 DT_NEEDED')
            else:
                raise ValueError(f'{path}: 缺少 DT_NULL')
    require(executable, f'{path}: ELF 入口不在可执行加载段')


def manifest(data, profile, checksum):
    text = data.decode('utf-8')
    if checksum is None:
        # fnpack strips the quotes around desc/changelog and appends the app.tgz MD5.
        text = re.sub(r'(?m)^(\w+[ \t]*=[ \t]*)([`"])(.*)\2$', r'\1\3', text)
    else:
        suffix = f'checksum                   = {checksum}\n'
        require(text.endswith(suffix), 'manifest checksum 与 app.tgz 不匹配')
        text = text[:-len(suffix)]
    fields = unique((line.split('=', 1)[0].strip(), line.split('=', 1)[1].strip())
                    for line in text.splitlines() if '=' in line)
    require('checksum' not in fields, 'manifest 含额外 checksum')
    expected = {'appname': profile['project'], 'version': profile['version'],
                **{k: profile['target'][k] for k in ('platform', 'os_min_version')}}
    for key, value in expected.items():
        require(fields.get(key) == value, f'manifest {key} 与 profile 不符')
    return text.encode()


def check_path(name):
    require(not re.search(r'[\x00-\x1f\x7f\\]', name) and all(part not in ('', '.', '..') for part in name.split('/')),
            f'非法路径: {name!r}')
    name.encode('utf-8')


def staged(root):
    require(stat.S_ISDIR(root.lstat().st_mode), f'暂存目录无效: {root}')

    def walk(directory):
        for path in directory.iterdir():
            name = path.relative_to(root).as_posix()
            info = path.lstat()
            mode = stat.S_IMODE(info.st_mode)
            if stat.S_ISDIR(info.st_mode):
                yield name, mode, None
                yield from walk(path)
            else:
                require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_size <= MAX_FILE,
                        f'非法暂存文件: {name!r}')
                yield name, mode, path.read_bytes()

    yield from walk(root)


def members(data, prefix=''):
    with gzip.GzipFile(fileobj=io.BytesIO(data), mode='rb') as stream, tarfile.open(fileobj=stream, mode='r:') as tar:
        for index, item in enumerate(tar):
            name = prefix + item.name
            require(index < 50000 and tar.offset <= 2 * MAX_FILE, f'归档过大: {name!r}')
            require(item.type in (tarfile.REGTYPE, tarfile.AREGTYPE, tarfile.DIRTYPE) and item.sparse is None,
                    f'非法归档成员类型: {name!r}')
            require(0 <= item.size <= MAX_FILE and (item.isfile() or item.size == 0), f'归档成员尺寸无效: {name!r}')
            yield name, item.mode, tar.extractfile(item).read() if item.isfile() else None
        stream.seek(tar.offset)
        padding = stream.read(1024 * 1024)
        require(len(padding) >= 1024 and not any(padding) and not stream.read(1), '归档结束标记无效或存在额外内容')


def component(name):
    for prefix in ('app/www/dsh-web', 'app/www/patches', 'app/www/plugins', 'app/kimi-web', 'app/www', 'app/ui'):
        if name.startswith(prefix + '/'):
            return prefix
    if name.endswith('-supervisor'):
        return 'supervisor'
    return 'app' if name.startswith('app/') else 'outer'


class Inventory:
    def __init__(self, profile):
        check_profile(profile)
        self.profile = profile
        self.project = profile['project']
        self.supervisors = {f'cmd/{self.project}-supervisor'}
        self.executable = set(HOOKS)
        if self.project == 'qwenpaw':
            self.supervisors.add('app/bin/qwenpaw-supervisor')
        else:
            self.executable.update(('cmd/kimi-code-managed', 'cmd/kimi-code-sandbox'))
        self.executable.update(self.supervisors)
        self.files = {}
        self.dirs = set()
        self.special = {}
        self.generated_modes = {}

    def add(self, name, mode, data, packed):
        check_path(name)
        require(name not in self.files and name not in self.dirs and name not in self.special, f'重复路径: {name}')
        if packed == 'outer':
            require(name != 'app' and not name.startswith('app/'), f'外层非法 app 路径: {name}')
        generated = name in SIGNATURE or name in ('app.tgz', 'manifest')
        raw_signed = packed and self.project == 'qwenpaw' and self.profile['signed']
        if packed and (generated or data is None):
            self.generated_modes[name] = mode
        if data is None:
            require(mode == 0o755 or (raw_signed and mode == 0o700), f'{name}: 目录权限 {mode:04o}')
            self.dirs.add(name)
            return
        expected = 0o755 if name in self.executable else 0o644
        if self.project == 'qwenpaw' and name.startswith('app/www/dsh-web/'):
            expected = 0o444
        if raw_signed and generated:
            require(mode in (0o600, 0o644, 0o700), f'{name}: 生成文件权限 {mode:04o}')
        else:
            require(mode == expected, f'{name}: 权限 {mode:04o}，需要 {expected:04o}')
        if name == INVENTORY or name == 'manifest' or name in SIGNATURE or name == 'app.tgz':
            require(packed or name in (INVENTORY, 'manifest'), f'暂存目录含生成文件: {name}')
            self.special[name] = data
            return
        if name.endswith('/manifest.json') and name.rsplit('/', 1)[0] in PATCHES:
            self.special[name] = data
        if name in self.supervisors:
            check_elf(data, self.profile, name)
        else:
            require(not data.startswith(b'\x7fELF'), f'未登记的 ELF: {name}')
        self.record(name, mode, data)

    def record(self, name, mode, data):
        self.files[name] = dict(archive='app.tgz' if name.startswith('app/') else 'outer',
                                mode=f'{mode:04o}', size=len(data), sha256=digest(data))

    def collect(self, entries, packed):
        for name, mode, data in entries:
            self.add(name, mode, data, 'outer' if packed else None)
        checksum = None
        if packed:
            app = self.special.pop('app.tgz')
            checksum = hashlib.md5(app, usedforsecurity=False).hexdigest()
            for name, mode, data in members(app, 'app/'):
                self.add(name, mode, data, 'app.tgz')
            self.dirs.add('app')
        else:
            for name in CONFIG:
                copy = 'app/' + name
                require(copy not in self.files and 'app/config' not in self.dirs, '暂存目录不应含 fnpack 生成的 app/config')
                self.files[copy] = dict(self.files[name], archive='app.tgz')
            self.dirs.add('app/config')
        self.special['manifest'] = manifest(self.special['manifest'], self.profile, checksum)
        self.record('manifest', 0o644, self.special['manifest'])
        signed = packed and self.profile['signed']
        signatures = SIGNATURE if signed else set()
        require(SIGNATURE.intersection(self.special) == signatures and all(self.special[p] for p in signatures),
                '签名文件不完整或签名状态不符')
        if signed and 'META-INF' not in self.dirs:
            self.dirs.add('META-INF')
        paths = set(self.files) | signatures | {INVENTORY}
        parents = {p.as_posix() for name in paths for p in PurePosixPath(name).parents if p.parts}
        require(parents == self.dirs, f'目录不匹配: {sorted(parents ^ self.dirs)[:5]}')
        require(self.supervisors <= self.files.keys(), '缺少监督者')
        require(len({self.files[name]['sha256'] for name in self.supervisors}) == 1, '监督者两份副本不一致')
        for name in CONFIG:
            require(self.files['app/' + name]['sha256'] == self.files[name]['sha256'], f'配置副本不一致: {name}')
        allowed = OUTER | EXTRA[self.project] | self.supervisors | {'app/' + name for name in CONFIG}
        prefixes = ('app/www/', 'app/ui/')
        if self.project == 'kimicode':
            prefixes += ('app/kimi-web/',)
        for name in self.files:
            require(name in allowed or name.startswith(prefixes), f'未登记的文件: {name}')
        groups = {}
        for name, entry in self.files.items():
            groups.setdefault(component(name), {})[name] = entry
        self.components = {key: dict(count=len(group), sha256=digest(encode(group))) for key, group in groups.items()}
        return encode(dict(schema=1, profile_sha256=digest(encode(self.profile)), components=self.components,
                           files=self.files, manifest_scope='fnpack-without-checksum'))


def stage(root, profile):
    inventory = Inventory(profile)
    data = inventory.collect(staged(root), False)
    return write(root / INVENTORY, data)


def inspect(fpk, profile):
    inventory = Inventory(profile)
    require(fpk.is_file() and fpk.stat().st_size <= MAX_FILE, f'无效 FPK: {fpk}')
    data = fpk.read_bytes()
    rebuilt = inventory.collect(members(data), True)
    require(inventory.special.get(INVENTORY) == rebuilt, '包内 fnos-inventory.json 缺失或与成品重算结果不符')
    receipt = dict(schema=1, profile=profile, inventory_sha256=digest(rebuilt), components=inventory.components,
                   signed=SIGNATURE <= inventory.special.keys(), fpk_sha256=digest(data))
    return encode(receipt), inventory


def sidecar(fpk):
    return fpk.with_name(fpk.name + '.receipt.json')


def verify(fpk, trusted):
    data = sidecar(fpk).read_bytes()
    require(digest(data) == trusted, '可信回执 SHA-256 不匹配')
    receipt, inventory = inspect(fpk, decode(data)['profile'])
    require(receipt == data, 'BuildReceipt 与成品不匹配')
    return inventory


def check_manifests(left, right):
    if left.profile['target']['platform'] == 'arm':
        left, right = right, left
    text = left.special['manifest'].decode()
    x86, arm = left.profile['target'], right.profile['target']
    for key in ('platform', 'os_min_version'):
        text, count = re.subn(rf'(?m)^({key}[ \t]*=[ \t]*){re.escape(x86[key])}$', r'\g<1>' + arm[key], text)
        require(count == 1, f'manifest {key} 格式不符')
    if left.project == 'qwenpaw':
        text = text.replace('需 fnOS ' + x86['os_min_version'], '需 fnOS ' + arm['os_min_version'])
    require(text.encode() == right.special['manifest'], 'manifest 出现平台和 fnOS 门槛以外差异')


def common_patch(inv, root):
    raw = inv.special[root + '/manifest.json']
    obj = decode(raw)
    entries = unique((item['path'], item) for item in obj['files'])
    for path in LOCKS:
        sha = inv.files[f'{root}/payload/{path}']['sha256']
        require(entries[path]['sha256'] == sha, f'{root}: {path} 锁摘要不匹配')
        entries[path]['sha256'] = '@lock'
    # Preserve whitespace and key order as well as all non-lock JSON values.
    return encode(obj), re.sub(rb'("sha256"\s*:\s*")[0-9a-f]{64}"', rb'\1"', raw)


def compare(left, right):
    def batch(inv):
        return encode({k: v for k, v in inv.profile.items() if k != 'target'})

    require(batch(left) == batch(right), '项目、版本、源码、工具、锁或签名状态不同批')
    require(left.profile['target'] != right.profile['target'], '需要 x86 和 arm 两个目标')
    require(left.generated_modes == right.generated_modes, 'fnpack 生成文件或目录权限不一致')
    require(left.files.keys() == right.files.keys(), f'文件集合不同: {sorted(left.files.keys() ^ right.files.keys())[:5]}')
    check_manifests(left, right)
    allowed = {'manifest'} | left.supervisors
    if left.project == 'qwenpaw':
        for root in PATCHES:
            if root + '/manifest.json' in left.files:
                require(common_patch(left, root) == common_patch(right, root), f'{root}: 补丁清单含锁摘要以外差异')
                allowed.add(root + '/manifest.json')
                allowed.update(f'{root}/payload/{path}' for path in LOCKS)
    changed = {name for name in left.files if left.files[name] != right.files[name]}
    require(changed <= allowed, f'白名单外差异: {sorted(changed - allowed)[:5]}')
    return sorted(changed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    for command in ('stage', 'issue', 'verify', 'compare'):
        sub = commands.add_parser(command)
        sub.add_argument('path', type=Path, metavar='stage_dir' if command == 'stage' else 'fpk')
        if command in ('stage', 'issue'):
            sub.add_argument('profile', type=Path)
        else:
            sub.add_argument('receipt_sha256')
        if command == 'compare':
            sub.add_argument('other_fpk', type=Path)
            sub.add_argument('other_receipt_sha256')
    args = parser.parse_args()
    try:
        if args.command == 'stage':
            print(stage(args.path, decode(args.profile.read_bytes())))
        elif args.command == 'issue':
            receipt, _ = inspect(args.path, decode(args.profile.read_bytes()))
            print(write(sidecar(args.path), receipt))
        else:
            first = verify(args.path, args.receipt_sha256)
            if args.command == 'compare':
                second = verify(args.other_fpk, args.other_receipt_sha256)
                print(json.dumps(compare(first, second), ensure_ascii=False))
            else:
                print(args.receipt_sha256)
    except (OSError, ValueError, TypeError, KeyError, EOFError, tarfile.TarError, zlib.error, RecursionError) as error:
        parser.exit(1, f'fnos-receipt {args.command}: {error}\n')


if __name__ == '__main__':
    main()
