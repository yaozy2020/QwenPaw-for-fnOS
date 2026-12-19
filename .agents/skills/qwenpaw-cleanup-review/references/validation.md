# 验证与 CI 审查

从主仓根目录执行。先用受影响的功能确定检查范围。入口、脚本实际参数和[当前工作流](../../../../.github/workflows/ci.yml)优先于历史记录。

## 隔离与前置条件

确认 Node、Python 3.12、`rust-toolchain.toml` 指定的工具链和所需浏览器能启动。依赖按锁文件安装。避免依赖某轮测试专用的本机路径。临时目录和截图可这样设置。

```bash
mkdir -p "$PWD/build/validation" "$PWD/build/cache"
review_dir=$(mktemp -d "$PWD/build/validation/review.XXXXXXXX")
mkdir -p "$review_dir/tmp" "$review_dir/config" "$review_dir/screenshots"
export TMPDIR="$review_dir/tmp" TMP="$review_dir/tmp" TEMP="$review_dir/tmp"
export XDG_CONFIG_HOME="$review_dir/config" XDG_CACHE_HOME="$PWD/build/cache"
export npm_config_cache="$PWD/build/cache/npm"
export QWENPAW_UI_ARTIFACT_DIR="$review_dir/screenshots"
```

- 确认 Cargo、rustup、npm、Playwright 和 Python 的可写目录均已隔离。不要在提交中包含下载的工具、截图和产物。
- 浏览器可执行文件按 `PLAYWRIGHT_CHROMIUM_EXECUTABLE` → 项目内 `build/playwright-browsers/` → 系统 `/usr/bin/chromium` 的顺序解析（`web/local-paths.mjs`）。项目内那份与 CI 的 `PLAYWRIGHT_BROWSERS_PATH` 同一路径，用 `npx playwright install chromium` 装到 `build/` 即可，不要装进 `HOME` 下的缓存：小容量 tmpfs 会被 Chromium 的 crashpad 写满并导致 `browser.newContext` 报 `Target page, context or browser has been closed`。
- npm 缓存同样可能落在 `HOME` 下。本机的 `HOME` 指向 tmpfs 时，`npm install` 会把 `_cacache` 写进小容量 tmpfs 并把它占满；需要时用 `npm_config_cache="$PWD/build/cache/npm"` 把缓存指到持久盘。
- 临时路径不会隔离进程。需要发信号、改属主、处理 TRIM 数据或模拟 UID 的测试，使用独立 PID、挂载和网络环境。不得对真实服务、用户数据或真实凭据做实验。容器内采用短 UDS 路径，给测试进程有效的非零 session。普通服务用非 root 身份，特权测试按现有脚本要求单独运行。
- `scripts/run-console-static-tests.py` 拒绝把临时环境建在它的源码根内。可把源码只读挂载到容器，提供独立的临时文件系统和离线 wheel 目录。不要在宿主机上任其回退到工作区外。

## 选测与结果

| 改动 | 从哪里验证 | 必须能发现的错误 |
|---|---|---|
| 技能、项目指引、目录清单 | 检查 frontmatter、相对链接、命令与现有文件。清单变化用 `python3 -B scripts/gen-audit.py` 生成报告，再执行 `--check` | 失效引用、过时工具、误导性发布状态 |
| 平台脚本、向导 | `bash scripts/preflight.sh`、`STRICT_CI=1 bash scripts/lint.sh`、`scripts/test-callback-ownership.py`、`scripts/test-platform-callbacks.py` | 入口不可执行、错误属主、选项与持久化不一致、升级或重装丢数据 |
| 前端控制器、页面 | 选 `web/test/` 下对应行为。类型变化运行 `npm run typecheck --prefix web`。浏览器交互用 `STRICT_CI=1`，启动路径变化时增加构建或 Gateway E2E | 错误写回、旧任务覆盖、切页后重复订阅、离线状态或焦点恢复异常 |
| Rust、设置与事务 | 对应模块 `cargo test --locked`，确认过滤后执行数量。跨 target 或交付时增加严格 Clippy | 错误被报告为成功、未完成事务继续写入、信号目标错误 |
| 随包适配 | 按下文逐版校验源、Console、依赖锁和实际安装 | 误推 Beta、混用版本、损坏资源未被拒绝、回滚后精确版本不符 |
| 工作流 | actionlint、ShellCheck、展开共享步骤、实测改动的命令和失败路径 | 失败被吞、依赖未满足却执行、无关检查被跳过、缺少交付文件仍上传 |

只为缺失的行为补最小场景。单纯调整说明、搬移或改名不要求业务全量测试。一次验证能覆盖多个变化时，明确它保护的结果。没有触发目标、跳过或未执行均不能报通过。

## 常用入口

```bash
node --test web/test/statusSnapshot.test.mjs
STRICT_CI=1 node --test --test-name-pattern='实际场景名称' web/test/ui-1.2-behavior.test.mjs
STRICT_CI=1 npm test --prefix web
npm run typecheck --prefix web
npm run build --prefix web

cargo fmt --manifest-path supervisor/Cargo.toml --all -- --check
cargo test --locked --manifest-path supervisor/Cargo.toml --bin qwenpaw-supervisor service::tests
cargo clippy --locked --manifest-path supervisor/Cargo.toml --all-targets -- -D warnings

git diff --check
python3 -B scripts/gen-audit.py --check
bash scripts/preflight.sh
STRICT_CI=1 bash scripts/lint.sh
```

`preflight.sh` 已包含版本一致性。`lint.sh` 检查 Shell 和管理边界。Gateway 浏览器入口为 `npm run test:e2e:gateway --prefix web`，`test:e2e` 是相同入口。WebKit 单独用 `test:e2e:gateway:webkit`。先读 `web/e2e/run.mjs`，它会在临时目录构建控制台、编译普通 release 并核验进程清理。

### 运行时与恢复

仅在满足隔离要求时选用。核对脚本实际加载的二进制、摘要和功能开关。构建目录若被重定向，先检查各测试读取的路径。不要把普通版的 `QWENPAW_TEST_SUP_BIN` 传给故障注入测试。

```bash
cargo build --locked --release --manifest-path supervisor/Cargo.toml
STRICT_CI=1 bash scripts/test-lifecycle.sh
bash scripts/test-config-callback.sh
python3 -B scripts/test-platform-callbacks.py --filter keep-reinstall
python3 -B scripts/test-platform-callbacks.py
python3 -B scripts/test-runtime-venv-contract.py
python3 -B scripts/test-locked-install.py
python3 -B scripts/test-supervisor-api.py
python3 -B scripts/test-gateway-uds.py GatewayUDSTests.test_disconnected_configuration_retains_gate_until_rollback

CARGO_TARGET_DIR="$PWD/supervisor/target/test-hooks" cargo build --locked --release \
  --features test-hooks --bin qwenpaw-supervisor --manifest-path supervisor/Cargo.toml
bash scripts/test-venv-recovery.sh
```

`--filter` 适合定向复现，全套平台测试已包含该场景。重启要核对新旧进程身份、端口、锁和无关进程。保留数据重装要核对实际启动版本、账号、配置、记忆和下载源。故障注入同时消费普通测试运行时和独立 test-hooks 监督者。SIGKILL 结果不能推断断电恢复。

### 手动适配与随包检查

明确要求适配新版时才准备目标源码。源码准备与配对回归需要 GNU `patch`，精简容器中先用 `patch --version` 确认。正式基线和兼容清单由 `scripts/shipping_patch.py` 读取。日常验证覆盖已选版本，不查询新版本、不建单、不修改版本钉。上游 PR 合并后仍须验证正式 wheel 的实际能力，详见[交接中的切换条件](../../../../docs/session-handoff-2026-11-04.md#正式发行后的切换条件)。

```bash
python3 -B scripts/test-base-path-source.py
python3 -B scripts/test-rate-limiter.py
node --test scripts/check-console-payload.test.mjs
python3 -B scripts/test-console-static-runner.py
python3 -B scripts/run-console-static-tests.py --all-shipping
```

`--all-shipping` 共用一次锁定的测试依赖安装，每版分别准备源码、启动进程并禁止跳过。单版复现可改用 `--patch-root`，离线依赖用 `--wheelhouse`。Node 完整性检查按 CI 中 `scripts/shipping_patch.py` 的输出逐版传 `--patch-root`。验证失败传播时只修改临时副本，分别检查文件摘要损坏、有效摘要下行为错误，以及后续正常版本能否继续执行。

## 工作流和交付核对

```bash
actionlint -shellcheck "$(command -v shellcheck)" .github/workflows/ci.yml
```

确认 ShellCheck 可用。工具缺失时优先查已有缓存，下载后按发布校验和验证。技能和文档只引用实际存在的工作流。

- 展开 YAML 锚点和脚本内调用，核对各 runner 独立检出、安装与产物来源。npm 缓存只复用下载，按 `web/package-lock.json` 失效。`validate`、`web`、`gateway`、`rust`、`runtime` 保持独立。核对失败、前置失败和取消三条路径。用 `!cancelled()` 继续独立检查时须验证前置步骤的 `outcome`。
- `candidate` 必须等五项全部成功，使用 `FPK_MODE=debug`。核对 musl 构建、FPK 审计、SHA256 回读、工具记录和 14 天保留期。签名仅在明确要求的本机构建执行。不要为了验证而推送、建单或上传。
- 签名包按 [README](../../../../README.md#本机签名) 验签。对照调试包时核对实际文件内容、权限及两份程序摘要，单独核验签名元数据和 `app.tgz` 校验值。调试构建会归一化属主和目录权限，签名包须保留 fnpack 原始字节。区分本地验签、平台联网核验与真机验收。
