#!/bin/bash
# lint.sh — Shell 语法、shellcheck 与管理层静态边界检查
# 用法: bash scripts/lint.sh；前端和运行时回归由 CI 的对应作业独立执行
# 注意: 不用 set -e（工程铁律），失败显式 exit 1

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SHELLCHECK_VER="0.10.0"
SHELLCHECK_SHA256="f35ae15a4677945428bdfe61ccc297490d89dd1e544cc06317102637638c6deb"
fail=0

echo "========== lint: 语法与静态检查 =========="

echo "[1/3] bash -n ..."
for f in "$ROOT"/cmd/* "$ROOT"/build.sh "$ROOT"/scripts/*.sh; do
    [ -f "$f" ] || continue
    if bash -n "$f" 2>/dev/null; then
        echo "  [  OK ] ${f#"$ROOT"/}"
    else
        echo "  [FAIL] ${f#"$ROOT"/}"
        bash -n "$f"
        fail=1
    fi
done

# 生命周期回调只允许删除 TRIM_* 约束内的路径。
echo "  [gate] uninstall_callback 全局路径删除检查 ..."
if grep -nE '[^#]*rm[[:space:]]+-rf[[:space:]]+"/?vol' "$ROOT/cmd/uninstall_callback" >/dev/null; then
    echo "  [FAIL] cmd/uninstall_callback 含硬编码 /vol* 删除（会绕过 TRIM_* 隔离）"
    fail=1
else
    echo "  [  OK ] 无硬编码 /vol* 删除"
fi

# .sha256 内必须携带纯文件名，避免写入构建机绝对路径。
echo "  [gate] build.sh 的 .sha256 必须携带纯文件名 ..."
if grep -qE 'sha256sum[[:space:]]+"\$OUTPUT"' "$ROOT/build.sh"; then
    echo "  [FAIL] build.sh 直接对 \$OUTPUT(绝对路径) 调用 sha256sum"
    fail=1
else
    echo "  [  OK ] .sha256 以纯文件名生成"
fi

echo "[2/3] 管理核心与 Gateway-only 物料边界 ..."
if python3 "$ROOT/scripts/test-management-boundary.py"; then
    echo "  [  OK ] 管理核心静态边界检查通过"
else
    echo "  [FAIL] 管理核心静态边界检查失败"
    fail=1
fi

echo "  [gate] 端口监听地址检查（代码不自动监听 IPv6）..."
if python3 -B "$ROOT/scripts/check-listen-addresses.py" --check; then
    echo "  [  OK ] 端口监听地址检查通过"
else
    echo "  [FAIL] 端口监听地址检查失败"
    fail=1
fi

shellcheck_hash_valid() {
    [ -f "$1" ] || return 1
    local actual
    actual="$(sha256sum "$1")" || return 1
    [ "${actual%% *}" = "$SHELLCHECK_SHA256" ]
}

echo "[3/3] shellcheck v${SHELLCHECK_VER} ..."
SC_BIN="$(command -v shellcheck 2>/dev/null || true)"
if [ -n "$SC_BIN" ] && ! shellcheck_hash_valid "$SC_BIN"; then
    echo "  [WARN] 系统 shellcheck 哈希不符合钉住的 v${SHELLCHECK_VER}，改用隔离缓存"
    SC_BIN=""
fi
if [ -z "$SC_BIN" ]; then
    CACHE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/qwenpaw-build"
    mkdir -p "$CACHE_DIR"
    SC_BIN="$CACHE_DIR/shellcheck"
    if [ -f "$SC_BIN" ] && ! shellcheck_hash_valid "$SC_BIN"; then
        echo "  [FAIL] 缓存 shellcheck SHA256 不匹配，拒绝执行并重新下载"
        rm -f "$SC_BIN"
    fi
    if [ ! -f "$SC_BIN" ]; then
        TARBALL="$CACHE_DIR/shellcheck-${SHELLCHECK_VER}.tar.xz"
        if curl -fSL --max-time 120 -o "$TARBALL" \
            "https://github.com/koalaman/shellcheck/releases/download/v${SHELLCHECK_VER}/shellcheck-v${SHELLCHECK_VER}.linux.x86_64.tar.xz" \
            && tar -xJf "$TARBALL" -C "$CACHE_DIR" "shellcheck-v${SHELLCHECK_VER}/shellcheck"; then
            mv "$CACHE_DIR/shellcheck-v${SHELLCHECK_VER}/shellcheck" "$SC_BIN"
        fi
        rm -f "$TARBALL"
    fi
    if ! shellcheck_hash_valid "$SC_BIN"; then
        echo "  [FAIL] shellcheck SHA256 校验失败，禁止进入门禁执行"
        SC_BIN=""
    elif [ ! -x "$SC_BIN" ]; then
        chmod +x "$SC_BIN" || echo "  [WARN] 无法设置缓存 shellcheck 执行位"
    fi
fi
if [ -n "$SC_BIN" ] && [ -x "$SC_BIN" ]; then
    TARGETS=(cmd/main cmd/install_callback cmd/upgrade_callback cmd/config_callback cmd/uninstall_callback cmd/install_init cmd/upgrade_init cmd/config_init cmd/uninstall_init build.sh scripts/lint.sh scripts/preflight.sh scripts/audit-fpk.sh scripts/test-lifecycle.sh scripts/test-venv-recovery.sh scripts/test-config-callback.sh)
    if "$SC_BIN" -S error "${TARGETS[@]/#/$ROOT/}" 2>&1; then
        echo "  [  OK ] error 级问题为 0（warning 级见上方输出，不拦截）"
    else
        echo "  [FAIL] shellcheck error 级问题需修复"
        fail=1
    fi
else
    if [ "${STRICT_CI:-0}" = "1" ]; then
        echo "  [FAIL] STRICT_CI 模式下不允许跳过 shellcheck 门禁"
        fail=1
    else
        echo "  [SKIP] shellcheck 不可用（网络/二进制缺失），跳过本层"
    fi
fi

echo "========================================="
if [ "$fail" -eq 0 ]; then
    echo "lint: ALL CHECKS PASSED"
    exit 0
fi
echo "lint: FAIL"
exit 1
