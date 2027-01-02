#!/bin/bash
# QwenPaw for fnOS 极简 Launcher 打包脚本 (对齐 DSH 零构建架构)
# 用法: bash build.sh
#
# 发布完整性纪律(P0/P1,勿回退):
#   1. cargo 构建失败必须终止出包 —— `cargo build 2>&1 | tail -1` 会吞掉退出码,
#      且陈旧二进制会被当成"本次构建结果"入包(先删产物再构建,存在即可信)。
#   2. staging 白名单复制 —— 不再 tar 整个项目目录;supervisor/target、web 源、
#      构建工具等绝不入包(audit-fpk.sh 兜底校验)。
#   3. 构建后自动审计 FPK 内容与执行位。

set -o pipefail

PROJ_DIR="$(cd "$(dirname "$0")" && pwd)" || exit 1
if [ -z "$PROJ_DIR" ] || [ "$PROJ_DIR" = "/" ]; then
  echo "ERROR: 无法确定安全的项目目录" >&2
  exit 1
fi
build_supervisor() {
  local target=$1 target_dir=$2
  if [[ $target == aarch64-unknown-linux-musl ]]; then
    export CC_aarch64_unknown_linux_musl=${CC_aarch64_unknown_linux_musl:-aarch64-linux-musl-gcc}
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
  fi
  (cd "$PROJ_DIR/supervisor" && RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C target-feature=+crt-static -C relocation-model=static" \
    "$CARGO_BIN" build --locked --release --target "$target" --target-dir "$target_dir")
}

CARGO_BIN="$(command -v cargo 2>/dev/null || true)"
[ -z "$CARGO_BIN" ] && [ -x "$HOME/.cargo/bin/cargo" ] && CARGO_BIN="$HOME/.cargo/bin/cargo"
if (( $# )); then
  if [[ $# != 2 || $1 != --check-supervisor || ( $2 != x86_64 && $2 != aarch64 ) ]]; then
    echo '用法: bash build.sh [--check-supervisor {x86_64|aarch64}]' >&2
    exit 1
  fi
  [[ -n $CARGO_BIN ]] || { echo 'ERROR: 未找到 cargo 工具链' >&2; exit 1; }
  SUP_TARGET=$(python3 -B "$PROJ_DIR/scripts/fnos_platform.py" --arch "$2" rust_target) || exit 1
  CHECK_DIR=$(mktemp -d) || exit 1
  trap 'rm -rf -- "$CHECK_DIR"' EXIT
  TARGET_DIR=$(realpath -m "${CARGO_TARGET_DIR:-$CHECK_DIR}") || exit 1
  build_supervisor "$SUP_TARGET" "$TARGET_DIR" || exit 1
  exec_check="$TARGET_DIR/$SUP_TARGET/release/qwenpaw-supervisor"
  bash "$PROJ_DIR/scripts/audit-fpk.sh" --check-supervisor "$2" "$exec_check" || exit 1
  exit 0
fi

VERSION=$(grep '^version' "$PROJ_DIR/manifest" | awk -F'=' '{print $2}' | tr -d ' ')
# 版本号提取必须有失败保护:manifest 格式漂移(缩进/换行/键改名)会让这里静默得到
# 空串,产出文件名变成 "qwenpaw--x86.fpk" 并一路带到 Release 里。
if [ -z "$VERSION" ]; then
  echo "ERROR: 无法从 manifest 提取 version(检查 '^version' 行格式)" >&2
  exit 1
fi
if ! printf '%s' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9]+)?$'; then
  echo "ERROR: manifest version '$VERSION' 不符合 X.Y.Z[-N] 格式" >&2
  exit 1
fi
# 输出路径可被环境变量覆盖（CI 用 FPK_OUT=$GITHUB_WORKSPACE）；
# 默认是 build/output 目录。
FPK_OUT="${FPK_OUT:-${PROJ_DIR}/build/output}"
SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git -C "$PROJ_DIR" log -1 --format=%ct 2>/dev/null || echo 0)}"
export SOURCE_DATE_EPOCH
mkdir -p "$FPK_OUT" || exit 1
FPK_OUT="$(cd "$FPK_OUT" && pwd)" || exit 1
export FPK_PLATFORM="${FPK_PLATFORM-x86}"
SUP_TARGET=$(python3 -B "$PROJ_DIR/scripts/fnos_platform.py" "$FPK_PLATFORM" rust_target) || exit 1
if [[ $FPK_PLATFORM == arm && ${FPK_MODE:-signed} != debug ]]; then
  echo 'ERROR: ARM 预适配仅允许调试构建' >&2; exit 1
fi
FPK_NAME="qwenpaw-${VERSION}-${FPK_PLATFORM}.fpk"
case "${FPK_MODE:-signed}" in
  signed) FN_ARGS=() ;;
  debug) FN_ARGS=(--nosign); FPK_NAME="${FPK_NAME%.fpk}-debug.fpk" ;;
  *) echo 'ERROR: FPK_MODE 只接受 signed 或 debug' >&2; exit 1 ;;
esac
if [ -n "${FNPACK_KEY:-}${FNPACK_CERT:-}" ]; then
  if [ "${FPK_MODE:-signed}" != signed ] || [ ! -r "${FNPACK_KEY:-}" ] || [ ! -r "${FNPACK_CERT:-}" ]; then
    echo 'ERROR: 签名需要成对提供可读的 FNPACK_KEY 和 FNPACK_CERT 文件' >&2; exit 1
  fi
  FN_ARGS=(--key "$(realpath "$FNPACK_KEY")" --cert "$(realpath "$FNPACK_CERT")")
fi
OUTPUT="$FPK_OUT/$FPK_NAME"
PACK_WORK="$(mktemp -d "$FPK_OUT/.fnpack.XXXXXXXX")" || exit 1
trap 'rm -rf -- "$PACK_WORK"' EXIT
STAGE="$PACK_WORK/staging"
mkdir -p "$STAGE" "$PACK_WORK/tmp" || exit 1
# fnpack 的临时归档会继承 NAS 目录默认 ACL；只清除本次临时树的 ACL，避免把可写掩码带入 FPK。
if command -v setfacl >/dev/null 2>&1; then
  setfacl -b "$PACK_WORK" "$PACK_WORK/tmp" || exit 1
fi
chmod 0700 "$PACK_WORK" "$PACK_WORK/tmp" || exit 1
resolver=(python3 "$PROJ_DIR/tools/resolve-fnpack.py" "$PACK_WORK")
if [ -n "${FNPACK_EXPECTED:-}" ]; then resolver+=("$FNPACK_EXPECTED"); fi
"${resolver[@]}" || exit 1
profile=(qwenpaw "$FPK_PLATFORM" "${FPK_MODE:-signed}" "$PACK_WORK")
python3 -B "$PROJ_DIR/scripts/fnos_profile.py" freeze "${profile[@]}" || exit 1

GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
NC='\033[0m'

echo -e "${GREEN}===== QwenPaw for fnOS v${VERSION} Launcher 打包 =====${NC}"

# [1/4] preflight 一致性门禁
# SKIP_GATES=1 时跳过（CI 场景：宿主侧已跑过 preflight+AUDIT，且容器内可能无 python3）
if [ "${SKIP_GATES:-0}" != "1" ]; then
  echo "[1/4] preflight 一致性门禁 ..."
  bash "$PROJ_DIR/scripts/preflight.sh" || {
    echo -e "${RED}ERROR: preflight 失败${NC}"
    exit 1
  }
else
  echo "[1/4] preflight 跳过（SKIP_GATES=1，已在宿主侧完成）"
fi

# [1b/4] 构建监督者(musl 静态链接; 不依赖 fnOS 的 glibc 版本)
SUP_BIN_SRC="$PROJ_DIR/supervisor/target/$SUP_TARGET/release/qwenpaw-supervisor"
if [ -n "$CARGO_BIN" ]; then
  echo "[1b/4] 构建监督者 (cargo release --locked, musl static) ..."
  rm -f "$SUP_BIN_SRC" || exit 1
  build_supervisor "$SUP_TARGET" "$PROJ_DIR/supervisor/target" || {
    echo -e "${RED}ERROR: 监督者 cargo 构建失败,终止出包${NC}"
    exit 1
  }
elif [ "$FPK_PLATFORM" = x86 ] && [ "${ALLOW_STALE_BINARY:-0}" = "1" ] && [ -x "$SUP_BIN_SRC" ]; then
  echo -e "${YELLOW}[1b/4] 警告: 启用 ALLOW_STALE_BINARY=1,复用已有监督者产物(非全新构建)${NC}"
else
  echo -e "${RED}ERROR: 未找到 cargo 工具链。发布构建必须通过 cargo 编译最新产物。${NC}"
  echo -e "${RED}       若在本地调试且确需复用已有二进制,请显式设置 ALLOW_STALE_BINARY=1${NC}"
  exit 1
fi
if [ ! -x "$SUP_BIN_SRC" ]; then
  echo -e "${RED}ERROR: 监督者二进制缺失或不可执行($SUP_BIN_SRC)${NC}"
  exit 1
fi
SUP_SHA256=$(sha256sum "$SUP_BIN_SRC" | awk '{print $1}')
echo "  监督者 SHA256: ${SUP_SHA256}"

# [2a/4] 编译控制台(vite:web/src → 单文件 dist/index.html,app/www 运行时契约不变)
echo "[2a/4] 编译控制台 (vite) ..."
NODE_BIN="$(command -v node 2>/dev/null || true)"
if [ -z "$NODE_BIN" ] && [ -x /var/apps/nodejs_v24/target/bin/node ]; then
  NODE_BIN=/var/apps/nodejs_v24/target/bin/node
fi
if [ -z "$NODE_BIN" ]; then
  echo -e "${RED}ERROR: 未找到 node,控制台编译需要${NC}"
  exit 1
fi
if [ ! -x "$PROJ_DIR/web/node_modules/.bin/vite" ]; then
  echo "  vite 未安装,执行 npm ci ..."
  NPM_REGISTRY="${NPM_REGISTRY:-${NPM_CONFIG_REGISTRY:-https://registry.npmmirror.com}}"
  npm_ci_log="$PACK_WORK/npm-ci.log"
  npm_ci_rc=0
  (cd "$PROJ_DIR/web" && env PATH="$(dirname "$NODE_BIN"):$PATH" \
    npm ci --registry="$NPM_REGISTRY" --no-audit --no-fund >"$npm_ci_log" 2>&1) || npm_ci_rc=$?
  tail -20 "$npm_ci_log"
  if [ "$npm_ci_rc" -ne 0 ]; then
    echo -e "${RED}ERROR: npm ci 失败（退出码 ${npm_ci_rc}）${NC}"
    exit 1
  fi
fi
GIT_SHA="$(git -C "$PROJ_DIR" rev-parse --short HEAD 2>/dev/null || echo "${SOURCE_COMMIT:-unknown}")"
BUILD_ID="v${VERSION}+${GIT_SHA}"
export BUILD_ID
(cd "$PROJ_DIR/web" && "$NODE_BIN" build.mjs) || {
  echo -e "${RED}ERROR: 控制台编译失败(语法/引用错误在 web/src 中)${NC}"
  exit 1
}

# 控制台单文件与字节预算门禁（只读检查 web/dist，失败必须终止出包）
echo "控制台字节预算检查 ..."
"$NODE_BIN" "$PROJ_DIR/scripts/check-panel-budget.mjs" || {
  echo -e "${RED}ERROR: 控制台字节预算或单文件契约检查失败,终止出包${NC}"
  exit 1
}

# [2/4] staging 唯一权威白名单目录树与权限归一化
echo "[2/4] staging 唯一权威白名单物化与权限归一化 ..."
# 顶层纯净白名单:清单/许可/图标 (mode 0644)
python3 -B "$PROJ_DIR/scripts/shipping_patch.py" --platform "$FPK_PLATFORM" --manifest-out "$STAGE/manifest" || exit 1
cp "$PROJ_DIR/LICENSE" "$STAGE/LICENSE" || { echo "ERROR: 复制 LICENSE 失败"; exit 1; }
cp "$PROJ_DIR/ICON.PNG" "$PROJ_DIR/ICON_256.PNG" "$STAGE/" || { echo "ERROR: 复制图标失败"; exit 1; }
chmod 0644 "$STAGE/manifest" "$STAGE/LICENSE" "$STAGE/ICON.PNG" "$STAGE/ICON_256.PNG" || exit 1

# cmd 目录白名单精准物化 (严禁任何未跟踪的测试/.pid残留入包)
mkdir -p "$STAGE/cmd"
for f in main install_init install_callback upgrade_init upgrade_callback uninstall_init uninstall_callback config_init config_callback; do
  cp "$PROJ_DIR/cmd/$f" "$STAGE/cmd/$f" || { echo "ERROR: 复制 cmd/$f 失败"; exit 1; }
  chmod 0755 "$STAGE/cmd/$f" || exit 1
done
cp "$SUP_BIN_SRC" "$STAGE/cmd/qwenpaw-supervisor" || { echo "ERROR: 复制监督者入口失败"; exit 1; }
chmod 0755 "$STAGE/cmd/qwenpaw-supervisor" || exit 1

# config 目录白名单精准物化 (mode 0644)
mkdir -p "$STAGE/config"
cp "$PROJ_DIR/config/privilege" "$STAGE/config/privilege" || { echo "ERROR: 复制 config/privilege 失败"; exit 1; }
cp "$PROJ_DIR/config/resource" "$STAGE/config/resource" || { echo "ERROR: 复制 config/resource 失败"; exit 1; }
chmod 0644 "$STAGE/config/privilege" "$STAGE/config/resource" || exit 1

# wizard 目录白名单精准物化 (mode 0644)
mkdir -p "$STAGE/wizard"
for f in install upgrade config uninstall; do
  if [ -f "$PROJ_DIR/wizard/$f" ]; then
    cp "$PROJ_DIR/wizard/$f" "$STAGE/wizard/$f" || { echo "ERROR: 复制 wizard/$f 失败"; exit 1; }
    chmod 0644 "$STAGE/wizard/$f" || exit 1
  fi
done

# app 运行时白名单精准物化 (统一 Gateway 静态控制台与 4 个桌面图标)
mkdir -p "$STAGE/app/ui/images" "$STAGE/app/www" "$STAGE/app/bin"

cp "$PROJ_DIR/app/ui/config" "$STAGE/app/ui/config" || { echo "ERROR: 复制 app/ui/config 失败"; exit 1; }
chmod 0644 "$STAGE/app/ui/config" || exit 1

# 复制 4 个桌面入口图标 (P1-2 修复)
for icon in console_64.png console_256.png icon_64.png icon_256.png; do
  if [ -f "$PROJ_DIR/app/ui/images/$icon" ]; then
    cp "$PROJ_DIR/app/ui/images/$icon" "$STAGE/app/ui/images/$icon" || { echo "ERROR: 复制桌面图标 $icon 失败"; exit 1; }
    chmod 0644 "$STAGE/app/ui/images/$icon" || exit 1
  else
    echo -e "${RED}ERROR: 必需桌面图标缺失: app/ui/images/$icon${NC}"
    exit 1
  fi
done

# 监督者二进制入包 (mode 0755)
cp "$SUP_BIN_SRC" "$STAGE/app/bin/qwenpaw-supervisor" || { echo "ERROR: 复制监督者运行时失败"; exit 1; }
chmod 0755 "$STAGE/app/bin/qwenpaw-supervisor" || exit 1

# 控制台以编译产物覆盖并生成预压缩兄弟文件
if [ ! -f "$PROJ_DIR/web/dist/index.html" ]; then
  echo -e "${RED}ERROR: web/dist/index.html 缺失,控制台编译未执行${NC}"
  exit 1
fi
CONSOLE_HTML="$STAGE/app/www/index.html"
cp "$PROJ_DIR/web/dist/index.html" "$CONSOLE_HTML" || { echo "ERROR: 复制控制台 HTML 失败"; exit 1; }
cp "$PROJ_DIR/web/dist/auth-callback.html" "$STAGE/app/www/auth-callback.html" || { echo "ERROR: 复制授权回调 HTML 失败"; exit 1; }
chmod 0644 "$CONSOLE_HTML" "$STAGE/app/www/auth-callback.html" || exit 1

if [ -n "$NODE_BIN" ] && [ -x "$NODE_BIN" ]; then
  "$NODE_BIN" -e 'const {readFileSync,writeFileSync}=require("fs"),{gzipSync,brotliCompressSync,constants}=require("zlib");const f=process.argv[1],b=readFileSync(f);writeFileSync(f+".gz",gzipSync(b,{level:9}));writeFileSync(f+".br",brotliCompressSync(b,{params:{[constants.BROTLI_PARAM_QUALITY]:11}}))' "$CONSOLE_HTML" \
    && chmod 0644 "$CONSOLE_HTML.gz" "$CONSOLE_HTML.br" \
    && echo "    预压缩: index.html.gz/.br 已生成" \
    || echo -e "${YELLOW}    警告: 预压缩生成失败，运行时回退未压缩${NC}"
elif command -v gzip >/dev/null 2>&1; then
  gzip -9 -c "$CONSOLE_HTML" > "$CONSOLE_HTML.gz" && chmod 0644 "$CONSOLE_HTML.gz" && echo "    预压缩: 无 node，仅生成 index.html.gz"
fi

python3 -B "$PROJ_DIR/scripts/shipping_console.py" --stage "$STAGE/app/www/dsh-web" || exit 1

# 保留完整安装清单，使用 gzip 副本无损存储对应的 Console 原件。
mkdir -p "$STAGE/app/www/patches" || exit 1
python3 -B "$PROJ_DIR/scripts/shipping_patch.py" --platform "$FPK_PLATFORM" --stage "$STAGE/app/www/patches" || exit 1
find "$STAGE/app/www/patches" -type f -exec chmod 0644 {} + || exit 1

# 统一所有目录为 0755 (P1-3 权限归一化)
find "$STAGE" -type d -exec chmod 0755 {} + || exit 1

python3 -B "$PROJ_DIR/scripts/fnos_receipt.py" stage "$STAGE" "$PACK_WORK/profile.json" || exit 1

# fnpack 在当前目录生成 <appname>.fpk，部分错误也会返回 0。
echo "[3/4] fnpack 构建 FPK (${FPK_MODE:-signed}) ..."
(cd "$PACK_WORK" && TMPDIR="$PACK_WORK/tmp" ./fnpack build -d "$STAGE" "${FN_ARGS[@]}") || exit 1
if [ ! -s "$PACK_WORK/qwenpaw.fpk" ]; then
  echo 'ERROR: fnpack 未生成本次 FPK，请检查上面的打包或签名错误' >&2
  exit 1
fi
if [ "${FPK_MODE:-signed}" = debug ]; then
  python3 "$PROJ_DIR/tools/normalize-fpk.py" "$PACK_WORK/qwenpaw.fpk" "$PACK_WORK/$FPK_NAME" || exit 1
else
  # 保留 fnpack 签名后的原始字节。
  mv "$PACK_WORK/qwenpaw.fpk" "$PACK_WORK/$FPK_NAME" || exit 1
fi

echo "[3b/4] FPK 内容与签名审计 ..."
FPK_MODE="${FPK_MODE:-signed}" bash "$PROJ_DIR/scripts/audit-fpk.sh" "$PACK_WORK/$FPK_NAME" || exit 1

echo "[4/4] 生成 SHA256 与打包工具记录 ..."
python3 -B "$PROJ_DIR/scripts/fnos_profile.py" issue "${profile[@]}" "$PACK_WORK/$FPK_NAME" || exit 1
(cd "$PACK_WORK" && sha256sum "$FPK_NAME" > "$FPK_NAME.sha256") || exit 1
mv "$PACK_WORK/$FPK_NAME.receipt.json" "$OUTPUT.receipt.json" &&
  mv "$PACK_WORK/$FPK_NAME" "$OUTPUT" &&
  mv "$PACK_WORK/$FPK_NAME.sha256" "$OUTPUT.sha256" &&
  mv "$PACK_WORK/fnpack.json" "$OUTPUT.fnpack.json" || exit 1

echo ""
echo -e "${GREEN}===== 纯净 Launcher 打包完成 =====${NC}"
echo "输出: $OUTPUT"
ls -lh "$OUTPUT"
echo ""
echo "SHA256:"
cat "${OUTPUT}.sha256"
