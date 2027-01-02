#!/usr/bin/env bash
set -euo pipefail

prefix=$(mktemp -d "${RUNNER_TEMP:?}/arm-musl.XXXXXXXX")
if [[ $# == 0 ]]; then
    curl -fsSL --retry 3 --max-time 120 -o "$prefix/musl-dev.deb" \
        https://deb.debian.org/debian/pool/main/m/musl/musl-dev_1.2.3-1_arm64.deb
else
    cp -- "$1" "$prefix/musl-dev.deb"
fi
(cd "$prefix" && printf '%s  musl-dev.deb\n' 55c2ca4bc3041c8ed8ac7dc3ef6080d9551a21650568b2fd7610b59eaf98a4f4 | sha256sum -c -)
dpkg-deb -x "$prefix/musl-dev.deb" "$prefix/sys"
mkdir "$prefix/cross"
for tool in as ld; do
    ln -s "$(command -v "aarch64-linux-gnu-$tool")" "$prefix/cross/$tool"
done
sed -e "s|/usr/include/aarch64-linux-musl|$prefix/sys/usr/include/aarch64-linux-musl|g" \
    -e "s|/usr/lib/aarch64-linux-musl|$prefix/sys/usr/lib/aarch64-linux-musl|g" \
    "$prefix/sys/usr/lib/aarch64-linux-musl/musl-gcc.specs" > "$prefix/arm.specs"
cc="$prefix/aarch64-linux-musl-gcc"
printf '#!/bin/sh\nexec aarch64-linux-gnu-gcc -B"%s/cross/" -specs "%s/arm.specs" "$@"\n' "$prefix" "$prefix" > "$cc"
chmod 755 "$cc"
printf '#include <stdint.h>\nint main(void) {return 0;}\n' | "$cc" -x c -c - -o "$prefix/probe.o"
export LC_ALL=C
readelf -h "$prefix/probe.o" | grep -q 'Machine:.*AArch64'
printf 'CC_aarch64_unknown_linux_musl=%s\nAR_aarch64_unknown_linux_musl=%s\n' \
    "$cc" "$(command -v aarch64-linux-gnu-ar)" >> "${GITHUB_ENV:?}"
