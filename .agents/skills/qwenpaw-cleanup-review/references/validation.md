# 验证与工具选择

本文件提供命令入口和选择依据，不是每次都要全跑的清单。先读取当前脚本和工作流；命令在文档中出现不代表已执行。

## 环境准备

- 所有命令从主项目根目录运行。先确认工具可用和版本；遵循锁文件，不为完成清理随意升级依赖。
- 测试日志、临时目录、浏览器截图、下载工具与缓存放在仓库内。前端测试会创建截图，必须设置 `QWENPAW_UI_ARTIFACT_DIR`；不要依赖它可能指向工作区外的默认值。
- 先检查 Node/Python/Cargo、已有依赖和浏览器。Node 不在 PATH 时按最新工作区指引定位，不能把某台机器的绝对路径写进生产代码或 skill 命令。
- 浏览器安装存在不代表能启动。先核对可执行文件及运行环境；必要时通过 `PLAYWRIGHT_CHROMIUM_EXECUTABLE` 指定已验证可启动的 Chromium。使用无跳过的严格模式，不通过关闭测试掩盖缺依赖。

前端测试目录示例：

```bash
review_dir="$PWD/build/validation/cleanup-review-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$review_dir/tmp" "$review_dir/config" "$review_dir/screenshots" "$PWD/build/cache"
export TMPDIR="$review_dir/tmp"
export XDG_CONFIG_HOME="$review_dir/config"
export XDG_CACHE_HOME="$PWD/build/cache"
export npm_config_cache="$PWD/build/cache/npm"
export QWENPAW_UI_ARTIFACT_DIR="$review_dir/screenshots"
```

这只隔离文件路径，不隔离进程或网络。Rust/运行时回归可能要求更短的 UDS 路径、私有 PID/网络 namespace 或特定权限，不能直接假定上述环境满足要求。

## 按受影响功能选择验证

先说明本次修改可能破坏的功能，再从现有测试中选择能发现该错误的用例。下面的表是定位入口，不是按文件类型自动执行的套餐。

| 变更 | 相关验证入口 | 扩大范围的依据 |
|---|---|---|
| 前端状态或纯逻辑 | 受影响行为所在的 `web/test/*.test.mjs`；类型接口变化时做 typecheck | 沿调用关系检查共享状态消费者；只有影响广泛或无法可靠界定时才运行完整前端测试 |
| 焦点、滚动、导航、弹窗 | `web/test/ui-1.2-behavior.test.mjs` 中对应交互场景 | 检查受影响的打开、切换、关闭或恢复路径；只有挂载、编译或打包受影响时增加相应构建验证 |
| Rust 逻辑 | 对应功能的模块测试，优先使用测试过滤 | 事务、进程或通道变化才增加相关运行时场景；全量测试和严格 Clippy 按影响范围及当前交付阶段选择 |
| Shell | 改动脚本的语法与静态检查 | 入口、参数传递或执行条件变化时验证对应功能；注释变化不触发运行时回归 |
| CI | actionlint；真实调用链、失败传播和候选依赖检查 | 执行环境、二进制来源或依赖关系变化时实际运行受影响检查；纯步骤改名不要求重跑业务测试 |
| skill 或文档 | 发生变化的内容、frontmatter、链接或指令一致性 | 文件清单变化按项目约定处理审计报告；不触发无关构建和业务测试 |

例如：修改目录列表读取后的写回逻辑，应验证异常读取不产生 PUT/DELETE、合法输入保留既有绑定；它不构成重跑主题切换测试的理由。把 helper 改名但行为和调用关系未变，通常由类型检查和已有功能用例提供保障，无需新增“新函数存在”的测试。

新增用例前检查已有覆盖。相同输入类别若导致同一失败路径且不增加独立保障，可合并为一个数据驱动用例；保留有不同业务后果的场景。测试数量和覆盖率数值是辅助信息，不是目标。已通过且不受后续修改影响的测试不重复运行。

常用入口：

```bash
# 前端；选择与本次变更有关的命令
node --test web/test/statusSnapshot.test.mjs
node --test --test-name-pattern='实际场景名称' web/test/ui-1.2-behavior.test.mjs
STRICT_CI=1 npm test --prefix web
npm run typecheck --prefix web
npm run build --prefix web

# Rust；运行前确认 Cargo 缓存、target 与测试隔离环境
cargo test --locked --manifest-path supervisor/Cargo.toml
cargo clippy --locked --manifest-path supervisor/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path supervisor/Cargo.toml --check

# 一致性与静态检查
STRICT_CI=1 bash scripts/lint.sh
bash scripts/preflight.sh
python3 scripts/gen-audit.py --check
git diff --check
```

`lint.sh` 当前只运行 Shell 语法、shellcheck 与管理边界，不能代替前端和运行时测试。文件清单变化时先运行 `python3 scripts/gen-audit.py`，再执行 `--check`；不手工修改生成报告。

## 隔离运行时验证

先阅读目标脚本，核对所需二进制、来源和摘要。普通 release 与 test-hooks 分开构建，按实际影响选择测试：

```bash
cargo build --locked --release --manifest-path supervisor/Cargo.toml
STRICT_CI=1 bash scripts/test-lifecycle.sh
bash scripts/test-config-callback.sh
python3 scripts/test-platform-callbacks.py
python3 scripts/test-runtime-venv-contract.py
python3 scripts/test-supervisor-api.py
python3 scripts/test-gateway-uds.py

# 只供故障注入；不进入正式包
CARGO_TARGET_DIR="$PWD/supervisor/target/test-hooks" cargo build --locked --release \
  --features test-hooks --bin qwenpaw-supervisor --manifest-path supervisor/Cargo.toml
bash scripts/test-venv-recovery.sh
```

以上是测试入口，**先满足隔离条件再执行**：

- 不接触真实 TRIM 根、配置、凭据或 NAS 服务。临时数据目录不等于 `/proc` 隔离。
- 复用已核验的隔离方式前先阅读实现；不要依赖某轮 `build/validation/` 下的临时脚本必然存在。
- 私有 PID namespace 中，测试进程需要有效的非 0 session 身份；隔离包装方式不当可能触发真实身份门禁，应修正测试环境，不放宽生产校验。
- UDS 路径有长度限制；若工作区路径过长，可在私有 mount namespace 内给当前工作区提供短路径映射。不要因此向宿主工作区外写入数据。
- 缺依赖、端口不可用、前置失败、未触发故障点或环境条件跳过，都不能记为完整通过。

Gateway 浏览器入口为 `npm run test:e2e:gateway --prefix web`，WebKit 为 `npm run test:e2e:gateway:webkit --prefix web`。先阅读 `web/e2e/run.mjs` 的构建和隔离要求。FPK、真实网络和 fnOS 验收是另外的证据，不能由管理面板 mock 测试替代。

## CI 审查和 actionlint

阅读 `.github/workflows/ci.yml`、`.github/workflows/release.yml`、`.github/workflows/upstream.yml` 以及它们实际调用的脚本。特别核对：

1. `lint.sh`、`build.sh`、E2E runner 内部是否已经运行相同检查或构建。
2. 测试消费的是普通 release、musl 还是 test-hooks；重建或环境改变是否赋予第二次执行独立意义。
3. 移走的检查是否仍执行，是否在失败后阻断 candidate/Release。
4. required checks 名称、`needs`、step 条件、超时、工作目录、权限和执行位是否保持正确。
5. 取消策略是否只淘汰过时 CI；同标签发布仍保持串行与不可变性约束。

本地工作流检查示例（工具路径按当前环境确认）：

```bash
actionlint .github/workflows/ci.yml .github/workflows/release.yml .github/workflows/upstream.yml
```

若 shellcheck 不在 PATH，用 actionlint 的 `-shellcheck` 参数指定已验证的可执行文件；不要把没执行的内嵌 Shell 检查报告为通过。工具缺失时先判断项目已有缓存；需要下载时放入仓库构建目录并核验版本与发布校验和，不把工具二进制提交。

GitHub 运行记录可用已安装并认证的 `gh run list`、`gh run view` 只读核对。记录属于哪个提交，区分本地语法通过与修改后的远端 CI 通过。不得为了验证自动 push、触发 Release 或发布资产。

## 可选分析工具

| 工具 | 用途 | 使用限制 |
|---|---|---|
| `vue-tsc` 的 unused 检查 | 未使用局部变量、参数及类型接口 | 无法证明整个文件或动态入口未使用 |
| Clippy | Rust 冗余转换和常见写法问题 | 不判断业务事务是否必要 |
| Knip | 前端未使用文件、导出和依赖候选 | 先配置 Vue、测试、构建入口；不能据输出直接删文件 |
| dependency-cruiser | 循环、越层依赖及模块方向 | 先核对当前版本对 Vue SFC 的支持；工具看不到的依赖需补充分析 |
| cargo-machete | Rust 未使用直接依赖候选 | 核对 features、条件编译和构建脚本 |
| jscpd | 相似片段定位 | 相似语法不等于相同业务语义 |

按实际收益选择工具，不把可选工具全部安装为项目依赖或新增 CI 作业。当前安装状态应现场核对；历史讨论过不等于已经接入。
