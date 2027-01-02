#!/usr/bin/env bash
set -euo pipefail

case ${1:-} in
    kimicode) builder=scripts/build.sh ;;
    qwenpaw) builder=build.sh ;;
    *) exit 2 ;;
esac
out=${2:?specify a new batch directory}
[[ ! -e $out && ! -L $out ]] || { printf '候选目录已存在：%s\n' "$out" >&2; exit 1; }
mkdir -p -- "$(dirname -- "$out")"
work=$(mktemp -d -- "${out}.tmp.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
unset FNPACK_KEY FNPACK_CERT FPK_KEY FPK_CERT
export FPK_SIGN='' FPK_MODE=debug SKIP_GATES=0 ALLOW_STALE_BINARY=0 PYTHONDONTWRITEBYTECODE=1
if [[ -z ${SOURCE_DATE_EPOCH:-} ]]; then
    SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
fi
export SOURCE_DATE_EPOCH

receipts=()
for arch in x86 arm; do
    export FPK_PLATFORM=$arch
    dir="$work/batch/$arch"
    mkdir -p -- "$dir"
    FPK_OUT="$dir" bash "$builder" | tee "$work/$arch.log"
    sha=$(sed -n 's/^BuildReceipt SHA-256: //p' "$work/$arch.log")
    [[ $sha =~ ^[0-9a-f]{64}$ ]]
    receipts+=("$sha")
    if [[ $1 == kimicode ]]; then
        files=("$dir"/*.fpk)
        [[ ${#files[@]} == 1 && -s ${files[0]} ]]
        name=${files[0]##*/}
        (cd "$dir" && sha256sum -- "$name" > "$name.sha256")
        FPK_OUT="$work/repeat/$arch" bash "$builder"
    fi
done
python3 -B .github/fnos_candidate.py prepare "$work/batch" "${receipts[@]}" "$1"
mv -T -- "$work/batch" "$out"
