"""Verify uv wheels and stage architecture candidates outside the shipping patches."""
import argparse
import hashlib
import io
from pathlib import Path
import platform
import shutil
from typing import NamedTuple
import urllib.request
import zipfile

from fnos_platform import BY_ARCH

UV_VERSION = '0.13.12'
MACHINE = {arch: p.elf_machine for arch, p in BY_ARCH.items()}


class Wheel(NamedTuple):
    tag: str
    directory: str
    sha256: str

    @property
    def name(self):
        return f'uv-{UV_VERSION}-py3-none-{self.tag}.whl'


WHEELS = {
    'x86_64': (
        Wheel('manylinux2014_x86_64.manylinux_2_17_x86_64',
              'a7/96/b45e5b4fe983d24d331b0466184ac7047d2498e666731606322408f5cf09',
              'b474962e22ab0a1ee00921698763df427e944c166e27b0699c7f87db4dc80f7a'),
    ),
    'aarch64': (
        Wheel('manylinux2014_aarch64.manylinux_2_17_aarch64.musllinux_1_1_aarch64',
              '1e/8c/6ecb2631340ffaeb458c7f8107f3ebbce7d4147c1d6fc4c91e40e5c2c0e6',
              'ea089187bcc07ea7556072c008be5d29c527dfa697386dc49afe82a5ea3632b4'),
        Wheel('manylinux_2_28_aarch64',
              '46/e1/b9296f8571c46fbeb1eefaaa1d636b190667aff958b9ea8adf294d924bbd',
              '2339b389eb42ab303e0e9fd9990c94a410d9cdbafa0b5a564cdd9773c893a0b6'),
    ),
}


def wheels_for(arch):
    if arch not in WHEELS:
        raise ValueError(f'unsupported uv architecture: {arch}')
    return WHEELS[arch]


def verify_wheel(arch, data):
    digest = hashlib.sha256(data).hexdigest()
    wheel = next((w for w in wheels_for(arch) if w.sha256 == digest), None)
    if wheel is None:
        raise ValueError(f'{arch}: uv wheel SHA256 mismatch')
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        with archive.open(f'uv-{UV_VERSION}.data/scripts/uv') as binary:
            header = binary.read(64)
    if (len(header) != 64 or header[:7] != b'\x7fELF\x02\x01\x01'
            or int.from_bytes(header[18:20], 'little') != MACHINE[arch]):
        raise ValueError(f'{arch}: unexpected uv ELF')
    return wheel


def prepare_uv_wheel(wheel_dir, supplied):
    arch = platform.machine()
    default = wheels_for(arch)[0]
    if supplied:
        data = Path(supplied).read_bytes()
    else:
        url = f'https://files.pythonhosted.org/packages/{default.directory}/{default.name}'
        with urllib.request.urlopen(url, timeout=60) as response:
            data = response.read()
    path = wheel_dir / verify_wheel(arch, data).name
    path.write_bytes(data)
    return path


def stage_candidates(arch, wheel_dir, output):
    from shipping_patch import ROOT, shipping_payloads, stage_patch

    if output.parent.resolve() != ROOT / 'build' or output.name in ('', '.', '..'):
        raise ValueError('stage must be a new direct child of build/')
    for wheel in wheels_for(arch):
        if verify_wheel(arch, (wheel_dir / wheel.name).read_bytes()) != wheel:
            raise ValueError(f'wrong wheel for {wheel.name}')
    output.mkdir(parents=True, exist_ok=False)
    try:
        for version, directory, raw, payload in shipping_payloads(platform=BY_ARCH[arch].platform):
            stage_patch(directory, output, prepared=(raw, payload))
            print(f'{version} {arch} manifest sha256={hashlib.sha256(raw).hexdigest()}')
    except BaseException:
        shutil.rmtree(output)
        raise


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--arch', choices=WHEELS, required=True)
    parser.add_argument('--wheel-dir', type=Path, required=True)
    parser.add_argument('--stage', type=Path, required=True)
    args = parser.parse_args()
    try:
        stage_candidates(args.arch, args.wheel_dir, args.stage)
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
