# 当前交接：QwenPaw for fnOS

更新于 2026-12-29。本文集中记录发布状态、当前送审物料和必要证据。现行行为见[管理契约](management-contract-inventory.md)，操作与验证纪律见 [AGENTS.md](../AGENTS.md) 和[架构与验证](management-refactor-plan.md)。

## 发布状态与日志规则

发布记录沿用用户确认的状态，本地构建和验证单列。

| 版本 | 状态 |
|---|---|
| 1.6.0 | 首个发布版本 |
| 1.6.5 | 已发布 |
| 1.6.6 | 已送审，审核结果待定 |
| 1.7.0 | 用户确认已下架 |
| 1.7.1 | 升级及异常启动整改验证，测试版 1.7.1-1 |
| 1.7.2 | 已在本机构建正式签名包，尚未送审。前一轮真机验证使用 1.7.2-6 |
| 1.7.3 | 已发布，2026-12-16 在虚拟 fnOS 应用中心实际安装。1.7.3 签名原包手动升级至 1.8.0 已通过验收，商店渠道不单独验收 |
| 1.7.4 | 已完成 2.3.1 适配并构建签名包，未送审 |
| 1.7.5 | 开发验证阶段，安装向导可选工作目录，最低 fnOS 1.2.1200，未送审 |
| 1.8.0 | **已上架**（2026-12-19 用户确认）。post1 登录清理及健康检查诊断的签名、包内复验见下节 |
| 1.8.1 | 未单独发布；该批未发布变更已合并入当前开发版本 1.8.3 |
| 1.8.2 | 未单独发布；该批未发布变更（Miuix/飞牛双风格、首装引导、日志来源切换、端口回退与升级保留、响应速度优化、移动端修复，以及 2026-12-27 内核安装 60 秒健康窗口、提前退出快速回滚与 `supervisor.log` 记录 `err`）已合并入当前开发版本 1.8.3。前序签名包 `47c4fc3f…`（监督者 `d6af8a26…`）**从未在线提交开发者中心**，不含健康窗口修复与 1.8.3 延迟 SDK 适配，不再作为送审候选；其签名、包级与 VM4 证据仅对该历史包有效，见下方历史小节 |
| 1.8.3 | 当前开发版本（`manifest` 为 1.8.3），累计未发布的 1.8.1、1.8.2 批次，并为 `2.3.1.post1` 随包适配合入延迟导入 Anthropic、Gemini、Playwright SDK（930 文件载荷、安装器与 FPK 审计精确路径门禁、轻量及真实 SDK 回归）。已在本机构建正式签名候选包 `9f9b5ed6…`（见下方「1.8.3 本机签名候选包」），**未送审、未发布，未做真机验收**；下方 1.8.2 历史小节中的「当前最新」「唯一候选」「送审提交指引」及 334/385/397 字旧 changelog 上传或粘贴表述**均已废止**，仅针对当时的 1.8.2 历史物料，严禁据此上传 `47c4fc3f…` |

> **发布状态订正（2026-12-19）**：1.8.0 已上架。本文档其余「未送审」「尚未送审」表述记录的是
> 各自签名包在其构建日期时的状态，属于历史证据，按项目约定保留不改；判断当前发布状态
> 以本表与用户口径为准。

用户确认 1.6.8 更新已撤回。1.6.9 已合并到 `main`，提交 `d4cfec6` 的[六项 CI](https://github.com/yaozy2020/QwenPaw-for-fnOS/actions/runs/49005123787)通过，本地未生成正式签名包。1.7.0 的送审更新日志汇总 1.6.8–1.7.0。

更新日志按实际发布批次：单版本只写本版；多个未发布版本一起发布时才累计这批变更，不重复已发布历史。现有 1.6.6 送审包在规则明确前生成，包内仍包含 1.6.0–1.6.6 累计日志；本次文档清理保留该不可变物料，不修改 manifest 或重签包，后续说明按新规则执行。

## 1.8.3 工作树：低并发安装复测（2026-12-29）

可用逻辑核不超过 2 个且未指定 `UV_CONCURRENT_DOWNLOADS` 时，只给 uv 安装子进程设置下载并发 4。x86 调试 FPK SHA-256 `fa73439d7050d43450432cec028ef1f8b1bcf156740b269eeb9509faca5fe6f4`，supervisor `b9b01b4d380d9f7c76f1c3a0d6c6c0721395e50c5fd90012bcf2191a921cd030`。

- 同一 `2.3.1.post1`、单逻辑核、小队列本地 TLS 索引、隔离 tmpfs 与每轮新缓存，按旧、新、新、旧顺序首装。下节对照包 `c10f524b…` 用时 24.745 / 24.098 秒，新包 16.592 / 16.684 秒，均值 24.42 → 16.64 秒（缩短约 31.9%）。该数据仅覆盖此受限索引场景。四轮均核对实际运行版本、载荷和删除清单。
- 新包隔离首装 `2.3.1`、升级到 `2.3.1.post1`、损坏载荷后回滚与账号数据保留通过。安装模块 154 项、三版锁定安装及缓存隔离、venv 契约、严格 Clippy、静态检查与调试包审计通过。真机和公网镜像耗时待验。

## 1.8.3 工作树：安装引导与原生 Console 首屏（2026-12-29）

本节记录签名候选 `9f9b5ed6…` 之后的工作树。该候选未包含下述改动。这里使用的 x86 调试 FPK SHA-256 为 `c10f524be340fd6367cbaf4f254432483c378669f2ea4476f03f52b543aeb252`，随包 supervisor 为 `7a4e91f780b8cf5255c0ecca021ed73a90b13404a5acc0ae808ce6af6226b6f5`。

- **安装引导**：检查套件 pip 的 `--python` 参数，支持时创建 `venv --without-pip` 并向暂存环境安装锁定的 pip 和 uv；缺少能力时走普通 venv。安装失败直接交给原有事务处理。使用本地 TLS 索引的 188 个制品、隔离包用户和真实内核，首装 `2.3.1` 约 34 秒、升级至 `2.3.1.post1` 约 27 秒（各一次，按任务状态轮询）。逐文件核验、版本接口、账号与数据保留、损坏压缩载荷后的回滚通过。
- **同版本首装对照**：固定同一调试包、本地 TLS 索引、单逻辑核、每轮全新缓存和 tmpfs，`2.3.1.post1` 各三次。兼容组仅从套件 pip 的帮助输出隐藏 `--python`，记录每次实际 venv 参数，按 100 ms 间隔查询状态。提交到引导完成（进入 `installing`）的中位耗时为 4.27 → 1.42 秒；提交到 `done` 为 34.03 → 34.75 秒，整段未测出稳定提速。依赖安装到启动前的阶段耗时 22.7–33.4 秒，后续优先分别测量 uv 获取和展开依赖、载荷校验与复制。六次均核对载荷、版本钉、缓存隔离及实际运行版本。
- **原生 Console**：仅在 `2.3.1.post1` 构建时拆出 AgentScope Markdown 默认代码块渲染器。加载中或加载失败时先显示原文。`scripts/test-shipping-console.py` 检查 `chat-vendor` 静态依赖中的单个 JS 文件小于 2.5 MiB。基于 `4f833b729b179b76714ddff5bd1fcb6385bdf652` 重放后的源码补丁 SHA-256 为 `2da87654789f634a2f3be8738f9144d4c82916dd642c885e22ac2409bbc12346`，载荷清单 SHA-256 为 `40197a5692e3e690658bbd6bd7d4b4b3964c4ff5b21bfe0c0329327e0e8fd685`。生成时向 `scripts/build-base-path-patch.py` 传入 `--previous-manifest` 指向替换前的清单 `3ae4afaa…`，覆盖其 930 个文件及历史删除项的摘要；新清单为 930 个文件、2,320 个删除项。下次同版本重建也要传入替换前的清单。
- **移动验收**：Playwright 模拟 Pixel 5（Chromium 141）和 iPhone 13（WebKit 26.0），用回环静态服务、模拟网关 API 和 `/app/qwenpaw/web/chat`，三次独立上下文从导航到输入中英文成功的中位耗时分别为 1,244 → 950 ms、2,346 → 1,861 ms；Chromium 四倍 CPU 降速为 4,480 → 3,646 ms。请求的 JS/CSS 按 Brotli 文件合计从 2,598,701 降至 1,943,460 字节。两种视口均检查切换路由后返回、页面错误及横向溢出。另在两个引擎中直接触控输入框、挂载编译后的默认代码块组件：空白对话不请求该重型分包，延迟响应时显示原文、响应后出现代码工具栏，主动中断该请求时保留原文，均无页面异常。Android 和 iOS 真机、fnOS App 内嵌 WebView 待验。
- **验证边界**：三版 Console 静态回归、安装契约、锁定安装、严格 Clippy、构建和包审计通过。当前命名空间只映射一个 UID，管理台 `test:e2e:gateway:webkit` 在夹具 `chown(1000)` 时返回 `EINVAL`，未进入浏览器用例。Rust 主程序 559 项分 root 和包用户覆盖，单次全量及管理台 WebKit 需在多 UID 环境复验。
- **ARM64 预检**：以 CPython 3.12、aarch64、glibc 2.28 / 2.36 核对 `2.3.1.post1` 的 185 项锁定依赖，182 项可匹配带已锁摘要的 wheel。`uv==0.13.12` 在 `app/bootstrap.lock` 和 `app/requirements.lock` 中仅锁定 x86_64 wheel（`b474962e…`），需同步核验并加入目标制品摘要，更新 `scripts/test-locked-install.py` 的平台选择。`alibabacloud-tea==0.4.3` 和 `proxy-tools==0.1.0` 仅有源码包，须验证目标机离线构建与缓存复用；另需目标架构 FPK、监督者和真机事务回归。

## 1.8.3 版本推进与 post1 延迟 SDK 适配（2026-12-27，未签名、未送审、未发布）

本节记录当前开发版本。下方 1.8.2 各节的标题与正文均保留当时原文，其中的版本号、changelog 字数（334/385/397 字）、「当前最新」「唯一候选」、送审上传指引、文件数和「未随包」等表述均指历史时点，其中旧包上传与旧日志粘贴操作**均已废止、禁止执行**；当前唯一可核对的工作树日志全文为本节 393 字版本（正式送审仍须以新构建包内 `manifest` 复核）。该本地候选补丁自 1.8.3 起进入 `2.3.1.post1` 随包载荷。

### 版本与累计更新日志

- `manifest` 版本为 `1.8.3`，README badge、`supervisor/Cargo.toml` 与 `Cargo.lock` 已用 `scripts/sync-version.py` 同步。`1.8.1`、`1.8.2` 均未单独发布，其未发布变更与本版合并为同一发布批次；已上架 `1.8.0`（2026-12-19 用户确认）状态及 README `### 1.8.0 更新日志` 原文不变。
- README 当前日志合并为单一 `### 1.8.3 更新日志`，契约文档工作树指称改为 `1.8.3`，`manifest desc` 与安装/升级向导文件未改。`manifest changelog` 为 **393 字**（前序为 397 字），全文如下（正式打包后须核对包内 `manifest` 与平台 `update/info` 的 `wizardInfo.changeLog` 逐字一致）：

  `v1.8.3 控制台、端口、日志与内核启动优化更新。界面风格可选「Miuix」或「飞牛」并修复冷启动主题闪烁，改善移动端触控体验；首装引导与版本管理分开；日志支持内核与面板切换。内核固定端口被占用时自动回退并保留偏好。内核安装、设置重启和升级后就绪检查窗口为 60 秒，安装时提前退出快速回滚并记录原因。2.3.1.post1 适配延后加载 Anthropic、Gemini 和 Playwright SDK，减少启动阶段提前导入开销；首次初始化相关模型或使用浏览器功能仍需承担加载耗时，可能稍慢。优化管理接口与独立反代响应速度。保留 2.3.1、2.3.0.post1 完整适配，不再随包适配旧 Beta。 【升级提示】需 fnOS 1.2.1200 或更高版本。升级保留内核版本、已选下载源、端口偏好和登录方式；已装 2.3.1.post1 按原版本更新补丁，可能需联网下载原版本。`

### 载荷与行为边界

- `2.3.1.post1` 清单由 925 增至 **930** 个文件，逻辑载荷合计 **55,162,182** 字节（原 55,062,568）；`manifest.json` SHA-256 为 `3ae4afaa1b03b90a2620f3198fc2e9d363610c7ee71059b60b9866867f7fc3ce`，源补丁 SHA-256 为 `7c772be2c7d04d0d16c7774350e70952c62827f6bb9ecfa8377e7e0f7b126bc2`。新增 5 个载荷路径为 `providers/anthropic_provider.py`、`providers/gemini_provider.py`、`providers/adapters/anthropic.py`、`providers/model_error_policy.py` 与 `browser/control_link/playwright/adapter.py`；原 925 项逐字段不变，`delete_files` 仍为 1,815 条，无 `previous_sha256` 与 `equivalent_runtime_fingerprints`。
- `patches/verified-version`、`patches/retained-versions`、`2.3.1` 与 `2.3.0.post1` 随包载荷、三版依赖锁、上游版本钉、Beta 非随包规则及 `manifest` 的 `platform=x86` 均未改变；未新增 ARM64 打包或支持承诺。安装器与 FPK 审计只新增 4 个精确 provider 文件路径，`providers/` 未整目录放行，`browser` 规则不变。
- 导入服务或 provider 模块不提前加载 `anthropic`、`google.genai`、`playwright.async_api`。provider 的连接检查、模型拉取与多模态探测等路径把 SDK 导入和 HTTP 客户端 `_client` 构造经工作线程 `run_sync_io` 执行；Anthropic 适配器 `_request_client` 仅在 `_qp_cached_client is None` 时在工作线程执行首次 `anthropic` 导入，随后的客户端构造仍在调用线程同步完成。上游 `AnthropicChatModel` 基类构造在调用线程同步加载 `anthropic` 并构造客户端，Gemini 模型初始化同样同步导入 `google.genai.types`，因此首次初始化 Anthropic 或 Gemini 模型、首次使用浏览器功能仍可能承担首次同步加载耗时；不宣称所有异步路径首次使用都不阻塞。下节 8.63→6.02 秒等数据属于合入前本地候选实验快照，本次未在最终 930 文件载荷上重测同口径基准，不作为 1.8.3 随包实测收益。

### 升级应用规则核对

- `pending_upgrade_mirror` 仅在目标版本精确为 `1.8.0` 时切换腾讯云；升级至 `1.8.3` 保留已选下载源且不生成 `pip-mirror-1.8.0` 标记。`UPGRADE` 下 `install_callback` 不采用环境 `wizard_port`/`wizard_log_level`：版本钉为随包适配 `Exact` 或补丁待更新时提前返回（记录「已识别适配内核，延至升级回调检查并启动」），不提交空 `SettingsPatch`；仅其余未提前返回的 `UPGRADE` 分支提交空 `SettingsPatch`。两条路径均保留版本钉、端口偏好、日志级别、已保存下载源与登录方式，补丁检查与启动由升级回调按原版本钉事务执行。`wizard/upgrade` 已提示更新适配补丁时可能需联网下载原版本，本次未改向导文件。
- 旧 post1 补丁标记因清单指纹不同且不在 `equivalent_runtime_fingerprints` 中，`BasePathPatch::needs_apply` 返回真，升级回调按原版本钉进入既有安装事务更新适配。5 个新增覆盖项的 `original_sha256` 对应官方 wheel 原文件，满足覆盖前置条件；内容哈希与权限 `0644` 已匹配的文件跳过写入。本地缓存缺失原版本 wheel 时需从已选 HTTPS 源下载，失败按未提交事务回滚环境与版本钉并恢复旧服务。上述升级逻辑已核对源码，尚未在 1.8.3 安装包上做真机升级实测。

### 已执行的验证

在包含新 post1 载荷、安装器与审计路径门禁、配套测试及本次版本文档改动的隔离组合副本中运行以下检查（隔离 HOME/TMPDIR 与缓存，清空平台 `TRIM_*` 和向导 `wizard_*` 变量，离线使用本地缓存与依赖），全部退出码为 0：

- `python3 -B scripts/gen-audit.py` 及 `--check`（`AUDIT_REPORT.md` 已按组合树再生并随本分支提交）、`python3 -B scripts/sync-version.py --check`、`bash scripts/preflight.sh`、`STRICT_CI=1 bash scripts/lint.sh`（shellcheck 使用本地已有二进制，未联网下载）。
- `bash scripts/audit-fpk.sh --self-test`。
- `python3 -B scripts/test-base-path-source.py`：12 项通过。
- `python3 -B scripts/run-console-static-tests.py --all-shipping`（离线 wheelhouse）：三版各 34 项 Console 测试通过；`2.3.1.post1` 通过 `LAZY_SDK_GATE_PASS`（含 4 个新进程子项），`2.3.0.post1` 与 `2.3.1` 仅条件跳过 post1 专属 lazy 断言。
- `scripts/test-deferred-sdk.py`（只读全依赖环境加私有覆盖层离线运行）：`service-import`、`anthropic-first-use`、`anthropic-adapter`、`gemini-first-use`、`playwright-first-use` 共 5 个真实 SDK 场景全部通过，未连接真实模型 API、未下载浏览器页面。

单独在只含本次版本文档改动的分支上运行 `gen-audit.py --check` 会因 post1 清单仍是旧值而报过期，须在包含新载荷的组合树或最终合入树运行。本次未改 Rust 源码，未在该组合副本重跑 Rust 测试或完整 Rust 二进制构建。

### 1.8.3 本机签名候选包（2026-12-27）

- 源码基线：主仓 `HEAD=c9b7bd13cf3311595abebfa7534d1c10d7158a63`（`main`），工作树无未提交源码改动。基线核对：`sync-version.py --check`、`gen-audit.py --check`、`preflight.sh`（构建内）及 `shipping_patch.py` 均通过，随包版本为 `2.3.1.post1`（930 文件，55,162,182 字节）、`2.3.0.post1`（1,165 文件）、`2.3.1`（967 文件），不含旧 Beta。
- 签名物料：`build/candidates/1.8.3-signed/qwenpaw-1.8.3-x86.fpk`（**49,808,819** 字节），SHA-256 **`9f9b5ed6e414d2814db2ca9abcbacf329ac72765f0412a793b2be08c57c22705`**（`.sha256` 经 `sha256sum -c` 回读通过）。同目录 `.fnpack.json` 为官方 fnpack 1.3.4（SHA-256 `f1c8579c…a0269`）。使用仓库外 `/vol2/1000/备份/developer.{key,crt}` 签名（仅引用路径），包内证书与本机 `developer.crt` 逐字节一致，证书 DER SHA-256 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838`，`signature.json` 为 RSA-SHA256。
- 构建环境：离线 musl 静态 release（rustc/cargo 1.99.1，`CARGO_NET_OFFLINE=true`，私有 `CARGO_HOME`/`TMPDIR`/`HOME`）。包内 `cmd/qwenpaw-supervisor` 与 `app/bin/qwenpaw-supervisor` SHA-256 均为 **`679cac964d9867e8c4540521ca67f80ed07bc56eec78f38cac6f9f7dd392997e`**（ELF64 静态 musl、无 `PT_INTERP`、无 test-hooks 标记，euid 0 执行 `serve` 退出码 1 并拒绝启动）。与 `build/validation/release183-merged-c9b7bd1/` 同提交调试包相比，`app/www/index.html` 逐字节一致（SHA-256 `ad578e39…764e4c`），`app.tgz` 仅监督者二进制因嵌入构建缓存路径不同而不同；两监督者文件 SHA 相同，包内无 PEM 私钥或 `developer.key`。
- 已执行验证（证据目录 `build/validation/release183-signed-20261227/`）：构建内 preflight、字节预算、`audit-fpk.sh` 全过；独立 `FPK_MODE=signed bash scripts/audit-fpk.sh` 复验 `ALL CHECKS PASSED`（含 `checksums.json` 全文件覆盖与 openssl RSA-SHA256 验签）。独立解包核对包内 `manifest` 除 `checksum`（等于 `app.tgz` MD5 `9c2d0bc4…437cd2`）外与工作区逐键一致，`changelog` 393 字与工作区逐字一致。从签名包提取的 musl 监督者 `679cac96…` 在私有 user/mount/net 命名空间运行 `scripts/test-supervisor-api.py` **15 组全部 PASS（rc=0）**（`pkg-musl-supervisor-api.log`，test-runtime `7808c9c8…`）。
- 未覆盖：未送审、未发布、未做 VM/实体 NAS 安装升级验收、未重跑真实 `2.3.1.post1` 930 文件安装/补丁更新事务与多 UID 门禁、托管 CI 未运行；本地验签不代替开发者中心联网核验证书注销与归属。

### 当前状态、合入与待验门禁

1. 当前已产出上述本机签名候选包 `9f9b5ed6…`（仅本机构建与包级/musl API 验证），**未送审、未发布，未做真机验收**。后续签名包的包级验证不替代多 UID 托管 CI 或真机验收。下方 1.8.2 旧签名包 `47c4fc3f…` 及旧「送审提交指引」中的版本号 `1.8.2`、334 字日志均为保留的历史记录，送审时不得上传旧包或照抄旧指引。
2. 合入时须先落入延迟 SDK 载荷、安装器与审计路径门禁及配套测试改动（或与本次版本文档提交同批合入），再在主仓最终树重跑 `python3 -B scripts/gen-audit.py` 与 `--check`，核对 post1 为 930 文件、55,162,182 字节且其余两版摘要不变。主仓存在其他未提交修改时只叠加本分支对范围内文件的增量，不用分支整树覆盖，也不代提交无关改动。
3. 送审前须完成正式 FPK 构建审计与签名验签、包内 musl 程序黑盒与审计、真实 `2.3.1.post1` 930 文件安装及从旧 post1 补丁事务升级验收、托管 CI（含多 UID 权限用例与 Gateway E2E）和真实 NAS 的 1.8.0→1.8.3 升级验收，并核对平台 `wizardInfo.changeLog`。J1900、J5005 等具体机型实机与 ARM64 未在本次验证范围内。

## 1.8.2 低性能设备兼容和启动验证（2026-12-27，开发工作树）

本节接续下方健康窗口修复，属 1.8.2 历史工作树记录。当时 `manifest` 版本为 1.8.2、changelog 为 397 字（**已废止**：397 字仅为历史时点字数，不得作为当前更新日志使用或据本节直接送审；当前开发版本为 1.8.3，有效日志以顶部 1.8.3 节 393 字全文及最终打包 `manifest` 为准）。旧签名包 `47c4fc3f…` 不含本轮源码，且其上传指引已废止；后续送审须基于 1.8.3 重新构建、签名，核对包内及平台更新日志，并对包内 musl 程序做审计、黑盒和真机验收。本次没有安装到实体 NAS。

- 就绪检查以实际版本为准，不按 CPU 型号分支。安装、设置重启、旧服务恢复、初始化后重启和升级后版本核对，每个检查窗口 60 秒。安装进度显示 `starting_secs`，等待期间暂停重复读 pip 日志。手动及自动启动的 `startup` 用于显示进程就绪情况，观察超时保留进程和入口。关停和进程换代会使旧观察作废。具体时序及结果查询见[管理契约](management-contract-inventory.md)。
- 管理面板端口修改采用异步受理，按监督者实例和序号查询终态。断线、任务被替换或状态无法确认时不重复写入。旧客户端的同步设置路径仍保留。测试运行时的暂停夹具改为 90 秒，避免与 60 秒健康期限竞争。断连后第 25 秒仍检查配置事务和操作锁。
- 版本探测在长等待中降频，保留每 50 ms 的等待取消点和判成功前的身份复核。发现有效工具套件后跳过同级或更低优先级目录的重复核验。并行工作树中的补丁写入按文件暂存，已匹配内容及权限时跳过写入，保留全清单校验和外层事务恢复。

### 实测口径

- **官方内核单核测试**。在 Ryzen 7 7840HS 上用独立用户、PID、挂载和网络命名空间，仅开放回环。将服务和本地 HTTPS 索引限制到一个逻辑核，临时文件系统用 tmpfs。每次均重新安装官方 `2.3.1.post1`、锁定依赖和完整适配，按约 200 ms 采样 `starting` 至 `done`。在 GNU 构建 `e49cbba0…` 上，无额外负载时为 4.02 秒，同核另加 4 个计算进程时为 19.89 秒。合入补丁暂存清理后的 GNU 构建 `06aa49d7…` 在同核竞争下为 20.30 秒，从提交到完成共 49.72 秒。解除竞争后重启从 `starting` 到 `ready` 约 5.77 秒。再次施加同样竞争，修改端口约 4 ms 收到 202，25.88 秒确认成功，期间其他写入返回 409。新端口精确版本、偏好文件、事务清理、925 个补丁文件、1815 个删除项、版本钉和 uv 缓存隔离均核验通过。以上各场景为单次样本，日志在 `build/validation/j5/logs/real-{single,contention,merged}.log`。这些结果说明真实内核在启动超过原约 15 秒窗口时仍可成功，不足以认定用户现场的唯一故障原因。
- **低内存补丁应用**。`build/validation/low-spec/` 中用 GNU 测试构建、单逻辑核、全新官方 wheel 目录及按 `sha256-gzip-v1` 布置的 `2.3.1.post1` 载荷，对照逐文件暂存前后各 3 次。测试进程峰值 RSS 中位数从 99404 KiB 降至 35676 KiB。每次核对全部 925 个目标摘要、1815 个删除项及最终指纹。见 `before.log`、`after.log`，仅代表补丁加载和应用。隔离测试中 `install::` 150 项通过，含 29 项补丁用例。GNU release 监督者 `6bcab37d…` 通过三版锁安装与真实 venv 契约。测试时独立 PID 命名空间原先用 `setsid -w` 作为 PID 1，等待子进程时退出，改由独立 PID 1 回收孤儿后原测试集通过。
- **独立按需导入实验，未随包**。只针对 `2.3.1.post1` 的本地候选 `build/validation/low-spec/qwenpaw-2.3.1.post1-lazy-sdk.patch`，SHA256 `7d14bc3cb4a893755f225710fdc38aa0b89ff1ee55fa086cd0b20edfaa920401`。延迟导入 Anthropic、Gemini 和 Playwright，保留同一进程，在异步连接检查和浏览器首次启动路径用现有工作线程加载。上述宿主单逻辑核、私有网络、Python 3.12.4、官方 wheel 加本地适配 Python 和 Console，直接启动 `qwenpaw app`，每 50 ms 采样至受管进程监听的回环 HTTP 返回精确版本。两组各 3 次新字节码目录、3 次复用字节码目录，启动时间中位数分别为 8.63 → 6.02 秒、3.80 → 2.63 秒。就绪时进程峰值 RSS 分别为 293264 → 226700 KiB、273252 → 207188 KiB。未清 OS 页缓存。补丁重放后相关上游用例 123 项通过，另测首次导入的线程与事件循环响应、真实 SDK 客户端构造和 Playwright 驱动启停，未连真实模型服务或打开浏览器页面。见 `verified-http.log`、`replay.log`、`check_first_use.py`。首次使用仍需支付导入成本。此补丁仅在本地验证目录，未变更 `patches/`、依赖锁或版本钉，不能把该组改善计入随包效果。
- **导入和缓存对照**。同宿主热页缓存，使用官方未打补丁的 wheel 和完整锁，只导入 CLI 与应用模块，不监听 HTTP。首次按需生成字节码为 7.912 秒（1 次），之后中位 3.835 秒（4 次），全量预编译后中位 3.827 秒（5 次）。全量预编译在本卷 64 KiB 分配单元下额外占用约 729 MB，强制单路 uv 安装的空缓存中位耗时从 1.98 秒增至 6.11 秒。保留按需 `.pyc`、uv 默认并发和复制模式。该组差值反映缓存条件，不能算作代码提速。原始数据在 `build/validation/j5-perf/`。
- **虚拟机回归**。`06aa49d7…` 对应的 GNU 监督者和测试程序在 QEMU TCG、Debian 6.1、1 核与 2 核各 2048 MiB 下，各通过 6 个指定用例。包括设置提交、失败回滚、关停中断、进程换代、20 秒与 40 秒就绪及超过 60 秒回滚的组合用例、真实 UDS 网关断连后保留操作锁。使用受控测试服务，网关客户端 UID 0，监督者 UID 1000。宿主单 UID 命名空间无法执行该网关用例，故在独立虚拟机完成。四次最终运行均正常关机，详见 `build/validation/j5-vm/logs/summary-final-validation-r3.json`。未在该虚拟机运行完整官方内核或模拟真实 NAS 磁盘。
- **合并回归**。独立环境中监督者 554 个不同测试、测试运行时 15 项、面板 409 项通过（对应 `web-release.log`；监督者 554 项由 `units-merged.log` 的 553 项加 `quota-merged.log` 的 1 项 root 专项组成）。管理 API 15 组、平台回调 98 个场景、配置回调、生命周期、真实 venv 契约、锁定依赖安装及 7 个 SIGKILL 恢复点通过。模拟进程提前退出约 0.3 秒触发 `kernel_exited`，存活无 HTTP 时 60.0 秒、81 轮触发 `health_timeout`，均回滚。下节 119 轮为降频前记录。面板原始大小 412171 字节，gzip 125499 字节，Brotli 106452 字节，均符合预算。Rust fmt、严格 Clippy、前端类型检查、构建、仓库预检、严格 lint、版本同步与审计检查通过。日志位于 `build/validation/j5/logs/`。
- **架构边界**。运行环境按编译目标选择 x86_64 或 aarch64 的系统动态库目录，两个分支有单测。当前 `manifest` 仍为 x86。ARM64 仍需核验 fnOS 应用架构与依赖、Rust musl 交叉构建、ELF 审计、uv 引导制品及完整依赖的 ARM64 哈希锁，并在对应硬件实测安装、重启、升级与回滚。未将 x86 结果外推为 J5005 或 ARM 真机验收。

## 1.8.2 内核慢启动健康检查窗口与失败日志修复（2026-12-27，源码已改，未重签未送审）

- **问题背景与证据边界**：用户实体 NAS 安装内核 `2.3.1.post1` 时，两次均在内核进入 `Starting` 后约 15–16 秒收到 SIGTERM 并触发事务回滚（补丁标记与 dist-info 消失，HTTP 采样全为 000），更换到 `/vol1` 后仍复现。只读复核确认：外壳原安装健康检查在 `install/mod.rs` 传 `attempts=30`，`probe_version` 每轮先按 10×50ms 等待，合计约 15 秒再加探测开销，窗口偏短是高度可信的主因；健康检查直连 `127.0.0.1` 内核端口，不经过飞牛网关；内核 `_app.py` 的 `Server ready in 1.397s` 只从 FastAPI 生命周期开始计时，不含解释器与模块导入。同时复核指出 `fastprobe.log` 仅两行不足以证明全程 50ms 覆盖、第一次安装的 `1.346s` 就绪记录未在现存附件中找到、`supervisor.log` 漏记 `snap.error` 导致失败时只有 `msg` 没有失败详情。因此不将「慢启动超过 15 秒」认定为唯一已证根因，权限、磁盘、端口、404 与版本问题不作绝对排除；本次处理外壳层三项可核对缺陷：窗口固定约 15 秒、进程提前退出仍空等、失败详情不落盘。
- **代码改动**（均在工作树，未 commit）：
  - `supervisor/src/install/process.rs`：`probe_version` 改为可选 `overall_deadline` + `cancelled` + `exited` 三路停止条件，`HealthFailureKind` 区分 `Cancelled` / `Deadline` / `Exited` / `AttemptsExhausted`（修复 `wait_for_version_deadline_at` 原先借用 `cancelled=true` 表达截止时间的语义混用）。保留每轮先等 500ms（10×50ms 可取消切片）再探测的节奏；单次 `connect_timeout`、读写超时与响应读取总预算均封顶到剩余截止时间，截止时刻后完成的响应不判成功。`process_exit_monitor(pid)` 在构造时读取一次 `procfs::process_identity` 固定 `starttime`，之后只在 `IdentityStatus::Gone`（含僵尸）或 `Reused` 时报告退出详情，`Alive`/`Unknown` 不误报；`pid <= 0` 时不启用监测。成功仍要求 HTTP 200 且 JSON 字符串 `version` 与目标精确一致。
  - `supervisor/src/install/mod.rs`：新增 `pub(crate) const INSTALL_HEALTH_TIMEOUT: Duration = Duration::from_secs(60)`；安装路径捕获 `on_success()` 返回的内核 PID 并创建 `process_exit_monitor`，以 `Starting` 后 `Instant::now() + 60s` 的明确截止时间调用 `wait_for_version_deadline_monitored`。错误分类：取消仍由 `check_cancelled` 进入 `Phase::Cancelled`（`安装已被停止`）；`Exited` 报 `内核包已安装，但内核进程启动后提前退出 (kernel_exited): ...`；其余健康失败报 `内核包已安装，但在 60 秒启动健康检查期限内未就绪 (health_timeout): ...`。`on_stop` → 环境/版本钉回滚 → `on_restore`、互斥、精确版本钉校验、`health_checked`/`commit` 持久化顺序全部保持原契约。
  - `supervisor/src/kernel.rs` `wait_healthy`：轮询期间同样传入 `process_exit_monitor(pid)`（`on_success` 后立即构造，覆盖元数据探测之后的等待期），`wait_healthy` 调用方（设置重启、初始化后重启及失败恢复、原服务恢复）遇到内核中途退出时提前失败，不再空等满健康检查窗口；手动启动、手动重启与自动启动走 `spawn_observed` 异步观察，不调用阻塞式 `wait_healthy`。
  - `supervisor/src/main.rs`：新增 `install_log_field` / `format_install_log`，安装 `on_change` 统一写 `[Supervisor] install seq=... phase=... fetched=... msg=... err=...`（`snap.recovery_error` 非空时追加 `recovery_error=...`）。各字段将控制字符替换为空格并 trim、按 UTF-8 边界经 `truncate_utf8` 截断（`msg` 512、`err` 2048、`recovery_error` 1024 字节）；单行写入 `supervisor.log`，包含 `health_timeout` 或 `kernel_exited` 的完整脱敏健康诊断，不含响应正文。
  - `scripts/test-runtime-venv-contract.py`：`VERSIONS` 增加 `4.0.0`。3.0.0（安装成功但 `app` 退出码 23）改为断言 `kernel_exited` 快速回滚（错误含 `kernel_exited`/`提前退出`/`检查地址`/`已尝试`/`退出详情`，不含 `health_timeout`，健康诊断耗时 `<10s`）；新增 4.0.0（`app` 打印标记后 `time.sleep(3600)` 存活但不监听 HTTP）断言走满 60 秒期限后 `health_timeout` 回滚（含 `60 秒`/`健康检查已超过截止时间`/`连接内核失败`/`检查地址`，耗时 `60.0 <= x < 70.0`，轮次 `>30`）。两者均核对回滚后恢复 `2.0.0` generation、`init` 计数不变、用户数据逐字节不变；新增 `supervisor.log` 断言所有 `phase=Failed` 安装行 `err=` 非空且分别包含两类失败详情。`wait_install_terminal` 轮询上限 120s→180s。
  - 文档与日志：`docs/management-contract-inventory.md` 更新健康检查/期限/日志契约；`README.md` 1.8.2 更新日志增加对应条目；`manifest changelog` 增加「内核安装健康检查期限明确为 60 秒，内核进程提前退出时立即停止等待并回滚，面板日志记录具体失败详情。」当时工作树 `manifest changelog` 全文（385 字；**已废止**：仅为 1.8.2 中间历史快照，字数与全文均不得作为当前送审日志粘贴，当前以顶部 1.8.3 节 393 字版本及最终打包 `manifest` 为准）：

    `v1.8.2 控制台、日志、端口与内核适配更新。界面风格可选「Miuix」或「飞牛」，统一配色与样式并修复冷启动主题闪烁，改善移动端触控体验。首装引导与版本管理分开，安装内核统一在「部署版本」卡操作。日志支持切换查看内核日志与面板日志，筛选、导出与清空作用于当前日志。内核固定端口被占用时自动回退到空闲端口并保留原端口偏好，端口冲突提示更明确。内核安装健康检查期限明确为 60 秒，内核进程提前退出时立即停止等待并回滚，面板日志记录具体失败详情。正式基线适配 QwenPaw 2.3.1.post1（含上游子路径支持），保留 2.3.1 与 2.3.0.post1 完整适配，不再随包适配 2.3.1b2、2.3.1b3。优化管理接口与独立反代响应速度。 【升级提示】需 fnOS 1.2.1200 或更高版本。本次升级保留当前内核版本、已选下载源、端口偏好和登录方式。`

### 本次已执行的本地验证（2026-12-27）

- **工具链、构建与隔离环境**：工具链 rustc/cargo 1.99.1（`/vol2/1000/下载/project/.rustup/toolchains/1.99.1-x86_64-unknown-linux-gnu`，仅只读使用其 bin，不修改 `project` 仓文件），离线 `--locked --offline`，`CARGO_HOME` 复用工作区已有离线注册表软链 `build/validation/release182-signed-20261226/cargo-home-gnu`。外层 user namespace 仅映射单 UID（`0→939`），测试启动器 `build/validation/health-window/run-tests.py`（生成物，在 gitignored `build/` 内）用 Python `ctypes` 自建嵌套 `CLONE_NEWUSER`（内层 euid 1000 映射外层 0；root 专项用内层 euid 0）+ 私有 `CLONE_NEWNS`（`/tmp` 挂全新 `size=16G,mode=1777` tmpfs、`umask 0022`，避开宿主 `/tmp` 仅 233 MiB tmpfs 及工作区继承 ACL 对权限/路径断言的干扰）+ 私有 `CLONE_NEWNET`（内部 `lo` 拉起，不占用宿主端口也不访问外网；保留共享宿主 PID 命名空间使 session/pgid>1）。
- **本地二进制 SHA-256（GNU，非 musl FPK 程序）**：普通 release `qwenpaw-supervisor` = `80d82336dd5fa1bc1e49b9756ffafaf20fd8d384c746227046c195f9130796b2`，`qwenpaw-test-runtime` = `7808c9c8c06c6c50e3c0f900373db6f650ec29570304a3def664a0fb68a5936a`，test-hooks release `qwenpaw-supervisor` = `3a1e396da4611ff41f3c1cc2ab262534c00769e545736d446e2db8ede72fbc40`。
- **Rust 单测 / fmt / Clippy**：非 root 隔离环境 **545 通过 / 0 失败 / 1 过滤跳过**（跳过 root 专属 `real_uds_sse_quota...`），用时 70.82s；内层 euid 0 命名空间补跑 SSE 配额与 `check_identity_accepts_cmdline_when_another_users_exe_is_unreadable` **2 项通过**（后者非 root 批中亦已通过，主程序合计 546 个不同用例全过，较原 540 新增 6 个）；`test-runtime` **15/15** 通过。新增用例含 `install_health_cold_start_window_covers_20s_40s_and_60s_deadline`（单测内 4 线程并行跑完整 `try_start`：20s 冷启动 `Done`、40s 冷启动 `Done`、64s 才就绪在 60s 被 `health_timeout` 拒绝并回滚恢复旧环境/版本钉/旧服务、0.4s 提前退出子进程 <10s 内报 `kernel_exited` 回滚；实测 61.27s 通过，调整超时场景终态计时上限后复跑仍 61.27s 通过）、取消/截止/版本不一致分类测试、退出监测测试、`kernel.wait_healthy` 提前退出停止测试与 2 个日志脱敏测试。`cargo fmt --all -- --check` 与 `cargo clippy --locked --offline --all-targets -- -D warnings` 均 rc=0（日志在 `build/validation/health-window/`）。
- **黑盒（均在内层非 root + 私有 net/mount/tmpfs 命名空间运行，除注明外使用上述普通 GNU release）**：
  - `test-runtime-venv-contract.py`（`QWENPAW_TEST_PIP_WHEEL` 指向本地已缓存 `pip-26.2.2-py3-none-any.whl`，SHA-256 `fd7f4dfa…3a70` 与钉住值一致，全程断外网）：`RUNTIME VENV CONTRACT PASSED`（rc=0，87s）。实测 3.0.0 提前退出 `kernel_exited` 回滚：健康等待 `0.1s`（`已尝试 0 轮`即确认退出，`退出详情：内核进程 ... 已退出（含僵尸状态确认）`）；4.0.0 存活无 HTTP 走满期限 `health_timeout` 回滚：`60.0s`、`已尝试 119 轮`、最后失败 `连接内核失败: Connection refused (os error 111)`；两者回滚后均恢复 `2.0.0` 健康服务与版本钉、`init` 计数与用户数据不变；`supervisor.log` 两条 `phase=Failed` 行 `err=` 均非空并分别含两类诊断；Simple Index 仅见 24 个 localhost 预期请求；监督者退出码 0、临时根清理。日志 `build/validation/health-window/runtime-venv-contract.log`。
  - `test-supervisor-api.py`：15 组 `PASS`（rc=0，`api-blackbox.log`）；`test-platform-callbacks.py`：98 场景通过（rc=0，`platform-callbacks.log`）；`STRICT_CI=1 bash scripts/test-lifecycle.sh`：`ALL CHECKS PASSED`（rc=0，4m52s，`lifecycle.log`）。
  - `test-venv-recovery.sh`（test-hooks 监督者 `3a1e396d…` + 普通 test-runtime `7808c9c8…`）：7/7 真实 SIGKILL 注入点全部命中并恢复通过，`ALL 7 CRASH INJECTION TESTS PASSED`（rc=0，20.8s，`venv-recovery-clean.log`）。如实记录：首轮同一块 shell 把普通 release 的 `QWENPAW_TEST_SUP_BIN` 导出给了该脚本，违反「故障注入不传普通版 `QWENPAW_TEST_SUP_BIN`」规则，导致 30s 等不到注入点（安装正常 `done`）；停止该错误运行、确认无残留进程后取消该环境变量按脚本默认 test-hooks 路径重跑，方得上述 7/7 通过，首轮结果不计通过。
- **仓库静态门禁**：`scripts/preflight.sh`、`STRICT_CI=1 bash scripts/lint.sh`、`scripts/sync-version.py --check`、`scripts/gen-audit.py --check`、`git diff --check` 在最终文档状态下全部 rc=0。`lint.sh` 的 shellcheck 0.10.0 使用本地已缓存且 SHA-256 命中钉住值 `f35ae15a…deb` 的二进制（`build/validation/compat-231-post1/cache/xdg/qwenpaw-build/shellcheck` 经 `PATH` 前置）；首轮未设该缓存时 `lint.sh` 在线下载 tarball 后 `tar` 默认 `chown 1001` 超出单 UID 映射报 `EINVAL` 失败，属当前命名空间属主映射限制，改用既有缓存后通过。
- **未覆盖与送审前待办**：
  - 本次未打包 FPK、未签名、未产出 musl 程序。前序签名包 `47c4fc3f…` 及其 musl 监督者 `d6af8a26…` 均不含本修复；送审前必须按规则重新构建签名包（此处 385 字为**已废止**的 1.8.2 中间快照，禁止照抄；1.8.3 已更新为 393 字，正式送审打包后须核对新包内 `manifest` 与平台 `wizardInfo.changeLog` 逐字一致），对新包内 musl 程序重跑包级黑盒与审计验签，并在隔离 VM / 真机做升级及真实 `2.3.1.post1` 安装验收。下节的包级、musl、VM4 验收证据只对 `47c4fc3f…` 历史包有效，不能冒充新包证据。
  - 未 commit/push/tag，托管 CI（含 `runtime` 20 分钟总预算及 `candidate`）未在远端运行；`test-runtime-venv-contract.py` 本地墙钟因新增 4.0.0 60s 场景约为 87s，需在 CI 观察 `runtime` 作业总时长余量。本机单 UID 映射限制未跑的 `test-callback-ownership.py` 与 Gateway Playwright E2E 同前序限制（本次未改 `web/`）。
  - 未操作用户实体 NAS、未重新安装真实内核；用户现场慢启动在 60 秒窗口内可通过的概率提高，但若实体盘/环境冷启动仍超 60 秒，仍会按 `health_timeout` 回滚（此时 `supervisor.log` 的 `err=` 与 `install.error` 都会给出最后失败详情供下一轮诊断）。60 秒窗口在实体 NAS 上的实际效果待新包真机验证。

## 1.8.2 最终送审候选签名包与真机升级端口修复验收（2026-12-26，历史记录：已废止送审、从未在线提交开发者中心）

> **【已废止，仅作历史记录】** 本节原文「本节是 1.8.2 当前最新签名与验收记录」中的「当前最新」表述**已废止**：当前开发版本为 1.8.3，`47c4fc3f…` 不含 60 秒健康窗口修复与 1.8.3 延迟 SDK 适配，**禁止作为送审候选上传**。下方标注「未构建 FPK、未签名」的同日期小节记录的是更前序源码阶段状态，一并按项目约定保留为历史证据。当前发布状态、送审物料与更新日志以顶部状态表、1.8.3 节及用户确认为准。

- **历史签名包（原称「送审正式包（唯一候选）」，该候选身份已废止、禁止上传）**：`build/candidates/1.8.2-signed/qwenpaw-1.8.2-x86.fpk`（**已废止送审，禁止上传至开发者中心**），**49,753,473** 字节，SHA-256 **`47c4fc3f052fa178c5cc908918e175fc19b151509e378b5081a91fed845d0c10`**（`.sha256` 经 `sha256sum -c` 回读通过）。同目录 `.fnpack.json` 记录官方 fnpack 1.3.4（SHA-256 `f1c8579c161b4dea79cbe193343a32a52b238a77312c73ade7672880408a0269`）。包内 `manifest` 与工作区 `manifest` 去除首尾引号/反引号后语义键值逐键一致（包内由 fnpack 去引号并追加 `checksum`，`checksum` 等于 `app.tgz` MD5，`logs/manifest-consistency.json`）。
- **签名与构建**：本机 `FNPACK_KEY`/`FNPACK_CERT` 签名（密钥只引用路径、不入包、不入日志），证书 DER SHA-256 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838`，与历史正式包同一证书。源码基线为 `main` 提交 `605923a` 加工作树未提交变更（M1–M4 低风险性能项、1.8.1→1.8.2 版本与合并日志、端口升级修复、三轮移动端 UI 修复）；按纪律未 commit、未 push、未 tag。包内 `cmd/qwenpaw-supervisor` 与 `app/bin/qwenpaw-supervisor` SHA-256 均为 `d6af8a2628fd2535d730823cf21a139e737b01b3b1787ce83f8788db369c789f`（musl 静态、无 `PT_INTERP`、无 test-hooks 标记，实测 euid 0 拒绝启动 `serve`），与下述真机升级验收所用监督者二进制**逐字节相同**。同源码调试对照包位于 `build/validation/release182-signed-20261226/fpk-debug-final/qwenpaw-1.8.2-x86-debug.fpk`（49,648,611 字节，SHA-256 `11335a0f2d9cf1507cef369a75e1aa853e3d5b6e0b79fd49b5277731c13446ba`，仅对照用，不送审）。汇总证据 `build/validation/release182-signed-20261226/package-evidence.json`。
- **废弃包警示**：
  - 首版未修复端口回归的签名包（SHA-256 `05d5ef5dfcd3b6fa0e40bfaf8c3b981b5e83711909eceb24001d91736e2e366e`、旧监督者 `e3807c3f…150f`）已移至 `build/validation/release182-signed-20261226/attempt1-superseded-port-pref/`，存在「真机升级把固定端口偏好重置为 0」缺陷，**严禁作为送审物料**。
  - 移动端 UI 第一轮修复前构建的签名包（SHA-256 `a797b4441ca57f38de7f5934db31f1932d1b597572b69e76c15c0e56659e4161`、49,749,016 字节，即下方 VM4 真机 UI 升级验收当时上传的包）已移至 `build/validation/release182-signed-20261226/superseded-before-mobile-ui/`。
  - 只含第一轮移动端修复的签名包（SHA-256 `e577c06ee71ab33221a23d7fe7c72e0d8f9470e25111902e0ca1aa95af75a4d7`、49,751,460 字节）已移至 `build/validation/release182-signed-20261226/superseded-before-mobile-ui-2/`。
  - 只含前两轮移动端修复的签名包（SHA-256 `488a54812d05593da6fa8c30108e134534c29e8438ea91144ec46a6b8276b000`、49,751,797 字节）已移至 `build/validation/release182-signed-20261226/superseded-before-mobile-ui-3/`，**已被 `47c4fc3f…` 取代**。
  - 以上各包均**不再作为送审物料**；`build/candidates/1.8.2-signed/` 只含唯一最终签名包 `47c4fc3f…`。

### 合并精简日志与内核/系统范围

- 版本保持正式形态 `1.8.2`；1.8.1 未单独发布，其变更合并入 1.8.2 不单独列段；已上架 1.8.0 日志不重复写入 `manifest changelog`（README 保留 `### 1.8.0 更新日志` 历史原文与「1.8.0 已上架（2026-12-19 确认）」事实）。日志已去掉「共享层」「TCP Nagle」「1 KiB 压缩阈值」等内部实现话术和「不再执行 1.8.0 一次性切换下载源」的重复迁移解释，升级为「保留当前内核版本、已选下载源、端口偏好和登录方式」并与实测一致。内核基线 `patches/verified-version=2.3.1.post1`、`patches/retained-versions`（`2.3.0.post1`、`2.3.1`）未改，旧 beta 不推荐、不预选、不随包适配。
- 历史 `manifest changelog` 快照（334 字；**已废止，禁止作为当前更新日志粘贴**，仅记录当时包内 `changelog` 与平台 `update/info` 的 `wizardInfo.changeLog` 一致状态；当前 1.8.3 有效全文见顶部 1.8.3 节 393 字版本）：

  `v1.8.2 控制台、日志、端口与内核适配更新。界面风格可选「Miuix」或「飞牛」，统一配色与样式并修复冷启动主题闪烁，改善移动端触控体验。首装引导与版本管理分开，安装内核统一在「部署版本」卡操作。日志支持切换查看内核日志与面板日志，筛选、导出与清空作用于当前日志。内核固定端口被占用时自动回退到空闲端口并保留原端口偏好，端口冲突提示更明确。正式基线适配 QwenPaw 2.3.1.post1（含上游子路径支持），保留 2.3.1 与 2.3.0.post1 完整适配，不再随包适配 2.3.1b2、2.3.1b3。优化管理接口与独立反代响应速度。 【升级提示】需 fnOS 1.2.1200 或更高版本。本次升级保留当前内核版本、已选下载源、端口偏好和登录方式。`

### 真机发现并已修复的升级端口/日志偏好回归（RED→GREEN）

- **实锤根因**：在首版未修复签名包（`05d5ef5d…`）上从 1.8.0 做纯 Web UI 升级，`service_port=32123` 被重置为 `0`。用隔离 VM3 上的毫秒级 `/proc/<pid>/environ` 捕获器直接抓到飞牛平台在纯 UI 升级中传给 `platform install`（`install_callback`）与 `platform upgrade` 两个回调的真实环境均为：`TRIM_APP_STATUS="UPGRADE"`、`wizard_port="0"`、`wizard_log_level="info"`、`wizard_pypi_mirror="aliyun"`（即平台把 `app_env` 里持久化的初次安装向导值自动注入所有回调，实测捕获见 `vm3-after-upgrade.log`）。而 `wizard/upgrade` 只有提示项、无端口或日志级别字段，原 `install_callback` 把非空 `wizard_port="0"` 当作升级用户输入提交设置事务，覆盖了用户后来设置的固定端口偏好；同理可把日志级别覆盖回安装向导旧值。此前测试只覆盖了「`wizard_port` 缺省/空串」分支，未模拟平台注入持久化非空值，故源码测试与首包初验未暴露。
- **最小修复**：`supervisor/src/platform.rs` 新增 `install_wizard_patch`：`TRIM_APP_STATUS="UPGRADE"` 时不采用环境 `wizard_port`/`wizard_log_level`，返回 `SettingsPatch::default()`（序列化为 `{}`，私有控制 UDS 单测已覆盖解析），服务端 `apply` 对空 patch 按「配置未更改」成功返回、不写 `service_port`/`service_port_mode`/`qwenpaw-log-level`、不重启内核，同时保持 `configure` 启动管理进程与 `platform_handoff`/`finish_callback` 交接流程不变。非升级安装/重装向导仍应用向导里的显式端口与日志级别。同步更新 `AGENTS.md` 与 `docs/management-contract-inventory.md` 对应契约条款。
- **回归证据**：`scripts/test-platform-callbacks.py` 新增场景「upgrade ignores injected install-wizard port/log level while fresh install wizard applies them」，模拟平台真实注入环境并断言三文件与源不变，附非升级安装向导显式值仍生效的对照断言；在未修复二进制 `f685112e…` 上失败（RED：`port='0\n' mode='auto:0\n' level='info\n'`，`logs/red-platform-injected-wizard.log`），修复后通过（GREEN，并在最终 GNU release 与最终包内 musl 全量 98 场景中通过）。`platform.rs` 单测 `install_wizard_patch_preserves_stored_settings_on_upgrade_and_applies_install_wizard` 覆盖升级忽略注入值与安装向导各分支。

### 已执行的最终验证结果（均在本机本轮实际运行）

- **包级与签名审计**：构建内 preflight、内容/载荷/压缩审计与 RSA-SHA256 验签通过；独立 `audit-fpk.sh` 对签名包与调试包再次运行均 `audit: ALL CHECKS PASSED`（`audit-signed-verify-pair.log`、`audit-debug-verify-pair.log`）。签名包与同源码调试包 `app.tgz` 内 1,723 个文件内容 **0 差异**，外层 manifest 差异键仅 `checksum`，无 PEM 私钥与 `developer.key`；`.sha256` 边车纯文件名核对通过。三版载荷（`2.3.1.post1` 925 文件、`2.3.0.post1` 1,165 文件、`2.3.1` 967 文件）清单与压缩还原逐文件核对通过，均无 test-hooks 标记。
- **Rust 与黑盒（最终修复源码，`gnu-final-summary.tsv` 全部 rc=0）**：工具链 1.99.1，`cargo fmt --check`、严格 `clippy --all-targets -- -D warnings`、release 与独立 test-hooks 构建全过。普通 GNU release 监督者 SHA-256 `192f049e572b7818ee939dd7c740b4420e9f29eea3dab4c8dcdc5fee96916085`，test-runtime `7808c9c8c06c6c50e3c0f900373db6f650ec29570304a3def664a0fb68a5936a`，test-hooks 监督者 `c3dccb1f798155e34ace0f06250f21beb7a73b36a4eb675b6cb3aba89c63b1b9`（独立 target 构建，仅供故障注入，不进 FPK）。主程序单测：**非 root 隔离命名空间 538 项通过 + 2 项 root 命名空间专项（SSE 配额与 `/proc` 跨属主不可读回退前置）通过 = 540/540 通过**，test-runtime **15/15 通过**，0 失败、0 忽略（修复前首轮高负载并行测试曾有 1 次测试内 `fs::copy` 后立即 `exec` 的瞬态 `ETXTBSY`，该用例定向隔离复跑及修复后整组非 root 批次均一次通过；`test-check-identity` 在普通非 root 私有命名空间无跨属主进程，按前置分组在 root 命名空间实跑通过）。黑盒全绿：平台回调 **98 场景**（含新增回归）、管理 API 15 组、配置回调全过（27 项）、`STRICT_CI=1` 生命周期全过、真实 venv 契约通过、哈希锁安装三版共 9 项 `LOCKED_INSTALL_PASS`、Gateway UDS 权限拒绝用例通过、test-hooks `test-venv-recovery.sh` **7 个 SIGKILL 注入点全部真实命中并恢复通过**。
- **最终签名包内 musl 程序与载荷（`package-final-summary.tsv` 全部 rc=0）**：从最终 FPK 提取的 musl 监督者运行 `test-supervisor-api.py` 15 组 PASS、`test-platform-callbacks.py` **98 场景** PASS；提取包内 `app.tgz` 的载荷与 musl 监督者，在独立 user/PID/mount/net 命名空间 + 本地自签 CA 的 HTTPS PEP 503 索引（哈希锁定离线包源，运行期不访问外网）下完成真实 `2.3.1` 安装（185 个锁定包安装、967 载荷文件与 2,793 删除项逐一核对、精确版本 HTTP 健康）→ 事务升级 `2.3.1.post1`（925 文件、1,815 删除项核对、venv inode 替换）→ 账号与改名聊天及数据哨兵保留、`deployment_type`/`platform_origin` 字段核对、预览 Cookie `HttpOnly`/`SameSite=Strict`/路径作用域且业务 API 带预览 Cookie 401、PawApps `DELETE` 204、私有 UDS 密码重置后旧密码与旧令牌 401、桌面绑定迁移与内核重启后新密码可用及原生 `<base href>` 精确一次、篡改包内 `console/index.html.gz` 载荷后安装失败并回滚保留原环境/版本钉/账号/数据且无 staging 残留与 `recovery_required=false`、监督者退出 0（`final-pkg-real-kernel.log`：`ALL_REAL_KERNEL_POST1_TESTS_PASSED=OK`）。全程使用最终包内程序，测试后临时 venv 目录已清理。
- **Web / 静态 / 门禁**：
  - Web `npm run typecheck` 通过；三轮移动端 UI 修复后的最终源码运行 `STRICT_CI=1 npm test` **400 项通过、0 失败、0 跳过、0 取消**（原 376 项 + 第一轮 6 项 + 第二轮 8 项 + 第三轮 10 项移动端行为测试，`npm test` rc=0；前两轮 382/390 项与修复前 376 项亦全过），`npm audit` **0 vulnerabilities**。
  - benchmark 脚本单测 **33 项通过**（在私有 tmpfs `/tmp` 满足夹具「`TMPDIR` 必须在仓库外」前置断言后复跑，`static-benchmark-performance-retry.log` `Ran 33 tests ... OK`；首轮在工作区 `TMPDIR` 下的 33 个 `setUp` 前置失败不作数）。Console 载荷校验器 23 项、面板预算单测 9 项通过；最终构建后 `check-panel-budget.mjs` 通过（`indexRaw` 408,965/460,800、`indexGzip` 124,617/143,360、`indexBrotli` 105,599/122,880、`inlineCss` 72,828/81,920、`authCallbackRaw` 11,876/20,480，`logs/final-panel-budget-mobile3.log`；包内 `www/index.html` 与该 `web/dist/index.html` SHA-256 均为 `bb59b12951754050b654b14895ebbacf7d32fc18df03fd9302ce78c49ee05733`）。
  - 三版出货 Console 静态行为测试离线各 **34 项**（共 **102 项**）全过、0 跳过（先用官方 PyPI 下载 15 个精确锁定 wheel 到工作区 `wheelhouse-console-static/`，再在断网命名空间 `--wheelhouse` 离线安装测试环境执行，`console-static-all-shipping-offline.log`）；`test-shipping-console.py`、`check-console-payload.mjs` 三版逐项、`audit-fpk.sh --self-test`、fnpack 解析器、补丁源回放、限速器与静态 runner 单测全部通过。
  - `scripts/preflight.sh`、`STRICT_CI=1 bash scripts/lint.sh`（shellcheck 0.10.0 钉住 SHA-256 命中缓存离线执行）、`scripts/sync-version.py --check`、`python3 -B scripts/gen-audit.py --check`、`git diff --check` 在最终文档与清单状态下均通过（收尾再次复跑确认）。
- **隔离虚拟 fnOS 1.2.1202 验收**（QEMU TCG、无 `/dev/kvm`；所有测试 VM 均为以只读 backing 方式指向外部干净基础盘的独立 qcow2 overlay，原底盘与密码文件未改；测试结束后所有 VM 已通过 guest `poweroff` 正常关机并删除自产 overlay 与大体积临时 venv，转发端口与浏览器驱动全部关闭，宿主真实 NAS 服务与 `127.0.0.1:18091` 未触碰）：
  - **最终签名包纯 Web UI 升级（VM4）**：干净底盘先经应用中心 `appcenter-cli install-fpk` 全新安装 1.8.0 签名包（SHA-256 `f373d27f…0c64`，平台 `signatureStatus=verified`、`class=install`/`start` `success`）；随后通过管理 API 把下载源从向导阿里云改为**清华大学源**、设固定内核端口 `32123`、日志级别改为 `trace`，并在共享目录与卷根外部放置哨兵文件。再由 Playwright Chromium 在真实 fnOS 桌面应用中心上传当时最新 `1.8.2` 签名包（`a797b444…`，移动端 UI 修复前构建，现归档于 `superseded-before-mobile-ui/`）→ 上传任务 `status=2 success` → `update/info` 返回 `packageVerification.status="verified"` 且 `wizardInfo.changeLog` 与精简日志逐字一致 → 弹出单步「升级 QwenPaw 外壳」向导（核对提示文案且无 `内核回环端口` 输入项）→ 点击「下一步」→ `update/task` 执行（平台日志 `class=upgrade`、`signatureStatus=verified`、`msg=success version=1.8.2`，随后 `class=start success`）→ UI 出现「打开」。应用中心详情显示 `当前版本 1.8.2`、来源 `手动安装`，截图 `vm/shots/vm4-appcenter-post-upgrade-detail.png` 已人工查看。
  - **升级后保留与运行态断言（`vm4-upgrade-assertions.json` 10/10 `all_passed=true`）**：`service_port=32123` 与 `service_port_mode=fixed:32123`（均 0600）保留、`qwenpaw-log-level` 仍为 `trace`、清华源原值保留、无 pin 状态保留、内外哨兵内容保留；新监督者 PID 变化、属主 uid 994（`qwenpaw`），可执行文件与安装目录副本 SHA-256 均为 `d6af8a26…789f`；`/status` 的 `port` 为 32123、`install.phase=idle`、`recovery_required=false`，且不包含管理实际端口 M（M 与 0600 `var/supervisor-port` 一致）；管理 HTTP 与独立反代均只绑 `127.0.0.1`，无 IPv6 或非回环监听；常驻 `serve` 进程的 `TRIM_*`/`wizard_*` 环境恰好为契约允许的 7 个键。升级后 Gateway 控制台显示「清华大学镜像源」，截图 `vm4/shots/vm4-post-upgrade-console.png` 已人工查看。
  - **真实 Gateway + Chromium API/UI 断言（`vm4-readonly-api.json` `ok=true` 及同环境分项日志）**：`/status` 200 不泄露管理端口；`GET /port/check` 正常 200，命中管理端口 400 `supervisor_port_in_use`、越界/非数字 400 `invalid_port_range`、无 CSRF `POST` 403、带有效 CSRF `POST` 405；`/logs` 的 `kernel`/`supervisor`/默认来源只返回对应文件内容，非法值、裸 `source`、重复 `source` 均 400；`POST /mirror` 与 `POST /logs/clear` 无/错 CSRF 均 403 且无副作用，带真实 `qwenpaw_csrf` Cookie + `X-CSRF-Token` 清 `source=supervisor` 只清面板文件不影响内核文件；UI 指针点击 `button[data-source]` 切换显示对应日志文件与标记；在非空双标记下用 UI「清空日志 → 确认删除日志」只清内核文件与画面、面板标记在文件与 API 中均保留（实测 `KF=0 PF=1`）；UI 点击 `飞牛` 风格使 `data-ui-style` 与计算圆角（16px→12px）/背景色变化且整页刷新后保留，切回 `Miuix` 正常；`GET /app/qwenpaw/web/` 带 `Accept: text/html` 在内核未就绪时返回 503 `text/html` 等待页（`Retry-After: 5`），普通 `fetch`（`Accept: */*`）按 `html_entry` 契约返回空体 503。桌面同时显示 `QwenPaw` 与 `QwenPaw控制台` 两个入口图标。
  - **全新安装覆盖说明**：1.8.2 全新外壳的应用中心签名安装与首装引导/日志/端口/风格等完整 Gateway UI 检查在首版构建（`05d5ef5d…`）的干净 VM1 上通过；当前送审签名包（`47c4fc3f…`）与上述完成 VM4 升级验收的包（`a797b444…`）的 **musl 监督者 SHA-256 完全相同**（`d6af8a26…789f`），`platform.rs`、载荷补丁与 `app.tgz` 内后端/载荷文件未变，差异仅为 `web/src` 三轮移动端样式与概览按钮模板/文案及测试；非升级安装向导行为已由最终 GNU 与包内 musl 二进制的 98 场景黑盒（含非升级对照断言）及 VM4 上平台全新安装 1.8.0 链路覆盖。未把首版 VM1 或 `a797b444…` 的截图标注为 `47c4fc3f…` 的安装截图。
- **送审状态与未覆盖/限制**：
  - **开发者中心在线提交未执行（送审未完成）**：`fnpack` 仅有 `build/cert/create`（无上传/送审子命令）；Kimi WebBridge 守护进程虽在运行，但浏览器扩展未连接（`extension_connected:false`），本机也未发现已登录 `https://developer.fnnas.com` 的浏览器配置文件或 DevTools 调试端口，无法取得开发者账号登录态或执行开发者中心表单上传。按 AGENTS 纪律不自动 commit/push/tag，托管 CI 五个独立作业与 `candidate` 未在远端运行。
  - **本环境单 UID 映射限制未过的多 UID 门禁（未计为通过）**：外层 user namespace `uid_map` 仅映射单个 UID（`0→939`），`test-callback-ownership.py` 的 22 个子项在 `os.chown` 返回 `EINVAL` 或切换 UID `preexec_fn` 返回 `EPERM` 处报错；CI 的 root `GatewayUDSTests.test_disconnected_configuration_retains_gate_until_rollback` 在 `prepare_service_ownership` `os.chown` 处 `EINVAL`（`CLEANUP ... live=[]`，`test-gateway-uds.py --permission-only` 已通过）；Gateway Playwright E2E（`npm run test:e2e:gateway`，补齐 Rust PATH 后运行）在进入浏览器断言前 fixture 失败并报告 `could not verify the final Web proxy port`（其清理报告 `rootRemoved:true`、6 项清理检查列出，`web-gateway-e2e-retry.log`）。送审/发布前须在多 UID 环境（如 GitHub 托管 CI）补齐这些门禁；本地相邻覆盖已包括非 root 权限拒绝、包内 musl 非 root Gateway 对等方 403 拒绝、Rust Gateway 单测及真实 fnOS Gateway 下鉴权/CSRF 检查。
  - **平台与外部链路未覆盖**：无 `/dev/kvm` 的 TCG VM 内未做完整内核在线安装与真实对话（既有实测 TCG `import qwenpaw` 超 30s 探针上限；本轮内核完整安装/升级/回滚已在原生 CPU 断网命名空间用最终包内程序与载荷完成），实体 NAS 硬件、**用户实体手机 App 内嵌 WebView 实装新 UI（本轮移动端修复已在本地 Chromium `FNAppType` UA 移动视口与包内 HTML 上实测，尚未安装到用户实体手机）**、外层 HTTPS 反代、在线模型推理、语音通话与长稳未覆盖。本机 RSA 验签与 `signatureStatus=verified` 通过不代替开发者中心对证书注销状态、账号与应用归属的联网审核。

### 移动端 UI 修复与包级复验（用户真机截图对比反馈后）

- **用户反馈与根因复现**：用户对比 QwenPaw 与 Kimi Code 手机端概览截图指出差距明显（按钮两侧竖线、底栏窄且「授权与备份」折行并遮挡下方表单、卡片桃色聚焦外框、顶部区域滚出视野等）。本地以 `headless_shell`（`chromium_headless_shell-1194`）在 390px `FNAppType` UA 下完整复现（`build/validation/mobile-ui-fix-182/repro-before.log`、`shots/before-*.png`）：
  1. `fnos-console-ui` 的 `miuix.css` 给移动端 `.btn-sm` 设置 `border-block: 3px solid transparent; background-clip: padding-box`，而 `local.css` 又只给左右设了有色 `border-color`，叠加成只剩两侧竖线的「断裂」按钮（实测停止按钮上下 3px 透明、左右 1px 红边）。
  2. 移动端 `--nav-inset: 36px` 让底栏内缩只剩 `318px`，`local.css` 的 `.section-nav a { padding: 0 14px }` 覆盖后每项文字区仅约 `42px`，导致「授权与备份」折成两行、底栏膨胀至 `87px` 且 `bottom` 抬升 `36px`；`body` 底距仅 `86px`，滚到底最后一个可见控件与底栏**重叠 37px**；窄胶囊两侧缝隙还透出下方表单文字/箭头。顶部 `<header>` 经核实为向下滚动后正常滚出视口（非隐藏或 SDK 隐藏）。
- **修复内容**（均在 `web/`，Rust 与载荷零改动）：
  - `web/src/styles/local.css` / `theme.css`：移动端 `section[tabindex="-1"]` 去掉 `:focus-visible` 外框；Miuix 底栏改为近全宽悬浮玻璃胶囊（`left/right: 12px`、`bottom: 12px` + 安全区、半透明 `--miuix-mobile-nav-bg` + `backdrop-filter`），导航项 `padding: 4px 2px`、正常字号单行；飞牛底栏保持 `left/right/bottom: 0` 贴底通栏；两种风格的 `body` 底 padding 与 `scroll-padding-bottom` 均加大到底栏高度之上。状态卡与版本卡操作区改为等宽 flex 按钮（Miuix 统一 `1px solid transparent` 四边一致、`14px` 圆角，`background-clip: border-box`），新增仅移动端运行中可见的全宽主按钮「进入对话」（`href="/app/qwenpaw/web/"`，复用 `panel.openConsole`，桌面隐藏、不带 `data-web-console` 以免与顶栏入口重复定位），「运行中」改为状态色小胶囊，指标格移动端去掉小图标并放大等宽数值。
  - `OverviewSection.vue`、`zh-CN.ts`/`en.ts`（`overview.openChat`）、`web/test/ui-1.2-behavior.test.mjs`（新增 6 项测试：miuix/fnos × 360/390 的导航单行与滚到底不遮挡、主 CTA 位置与按钮四边边框一致与聚焦无外框与打开行为、桌面 CTA 隐藏）。
- **第一轮包级复验**：`npm run typecheck` rc=0；`STRICT_CI=1 npm test` **382 通过 / 0 失败 / 0 跳过 / 0 取消**；`check-panel-budget.mjs` 通过（数值见上节）。对第一轮候选包 `e577c06e…`（现已被 `47c4fc3f…` 取代）解出的 `app.tgz` → `www/index.html` 直接跑 Playwright 移动视口断言（`build/validation/mobile-ui-fix-182/verify-pkg-html.mjs`，日志 `pkg-html-verify.log`、结果 `pkg-html-verify-results.json`）：Miuix/飞牛 × 360/390 × 深浅色共 **8/8 全过**——Miuix 底栏 `336×62`（360px 屏）/`366×62`（390px 屏）、距底 `12px`，飞牛底栏 `360/390×61`、距底 `0`；四项导航标签文本行数均为 1 且字高 `≤20px`；滚到页面最底后最后一个可见交互控件与底栏上沿净间距 Miuix **39px**、飞牛 **30px**（`>=8px` 断言通过）；所有服务与版本操作按钮上下左右 border-width 四值相等（Miuix 均为 `1px`）；`.overview-web-cta` 可见、文案「进入对话」、`text-decoration-line: none`、独占首行且在重启/停止上方、重启与停止等宽同 `y`；点击分区导航后 `#overview`/`#configuration` `outlineStyle` 均为 `none`；`scrollWidth <= innerWidth` 无横向溢出、`pageerror` 为 0，首屏顶部 `<header>` 正常可见。包内 HTML 截图 `shots/pkg-html-390-miuix-top.png`、`pkg-html-390-miuix-bottom.png` 已人工查看（沙箱 `headless_shell` 字体回退导致数字呈衬线且汉字度量重叠为本地字体环境问题，用户真机字体正常）。

### 移动端 UI 第二轮修复（全页面审计后，含第二轮候选包 `488a5481…`，已被 `47c4fc3f…` 取代）

- **用户反馈与根因**：用户安装第一轮包后反馈「还有好多地方 UI 都不对」（配置页行距过大、`移除绑定` 仍是两侧竖线、底栏半透明把下方文字透出）。全页面几何/样式审计（`build/validation/mobile-ui-fix-182/audit-all-pages.mjs`，结果 `audit-all-pages.json`、`audit-shots/`）量化出三类系统性缺陷：
  1. **断裂按钮不止概览页**：共享层 `miuix.css` 移动端给 `.btn`/`.btn-sm`/`.btn-xs` 加 `border-block: 3px/6px solid transparent` 扩触控区，本项目 `local.css` 的 `.card .btn-danger-ghost { border-color: var(--danger-border) }` 等只给左右设了有色边框，叠加后配置、日志、授权页共 20 余个按钮呈 `6px/1px/6px/1px` 或 `3px/1px/3px/1px` 的竖线状（`移除绑定` 最明显）。
  2. **设置行距过大**：Miuix `.info-row` 为 `padding: 11px 0` 且 `.settings-group { gap: 8px }`，分段控件行实测 74px、端口行 66px（行距 74–82px），与 Miuix 常规 48–56px 行高不符。
  3. **底栏透字**：构建管线（lightningcss）只保留 `-webkit-backdrop-filter`、丢弃未加前缀的 `backdrop-filter`，而 Chromium 与飞牛 WebView 不认该前缀（本地 `CSS.supports('-webkit-backdrop-filter: blur(1px)') === false`），模糊从未生效，半透明底把下方文字直接透出。**根因定位证据**：`debug-nav-blur.mjs`（`computedBackdrop: "none"`、样式表中 `.section-nav` 无 `backdrop-filter` 规则）。
- **修复内容**（仅 `web/`，Rust 与载荷零改动）：
  - `web/src/styles/local.css`：Miuix 移动端所有按钮变体（`.btn/.btn-sm/.btn-xs/.btn-block/.icon-button/.log-level-btn/.btn-secondary`）统一 `border-color: transparent`（保留共享层上下透明边框的触控区做法，不再出现有色侧边），`.btn-danger-ghost` 改 `background: var(--danger-bg); color: var(--danger-text)`；两种风格 `.info-row { padding: 4px 0 }`、`.settings-group { gap: 4px }`、`.settings-group + .settings-group { padding-top: 12px }`；`.btn/.btn-outline/.btn-sm/.btn-xs`、目录操作按钮与 `#exportLogsBtn` 补齐 `min-height: 44px`；Miuix 移动端底栏改 `background: var(--card-bg)` + `1px solid var(--hairline)` + `var(--shadow-pop)`（去掉无效的 `@supports` 模糊块）。
  - `web/src/styles/theme.css`：删除已不再使用的 `--miuix-mobile-nav-bg`（明暗各一）。
  - **撤销项**：曾尝试 `header { flex-wrap: nowrap }` + 标题省略号让顶栏强制单行，实测破坏既有「360px 与 200% 字号不横向溢出」无障碍用例（`i18n: English mobile header fits all sections…`、`brand title … at 200 percent text size`），已回退；顶栏在窄屏/大字号下允许换行是既定无障碍行为，用户真机 400px 下本就单行。
  - `web/test/ui-1.2-behavior.test.mjs`：新增 8 项测试——四页（概览/配置/授权与备份/日志，日志页先展开筛选工具）逐按钮断言「四边边框颜色一致且非部分边有边框、宽度 ≥44px 时高度 ≥44px、Miuix 危险按钮保留浅红底」；两种风格断言底栏背景不透明且无横向溢出；两种风格断言配置页设置行高 ≤64px、间距 ≤8px。
- **第二轮候选包复验**：`npm run typecheck` rc=0；`STRICT_CI=1 npm test` **390 通过 / 0 失败 / 0 跳过 / 0 取消**；`check-panel-budget.mjs` 通过（`indexRaw` 407,544/460,800 等，见上节）。对第二轮候选包 `488a5481…`（现已被 `47c4fc3f…` 取代）的 `app.tgz` → `www/index.html` 跑四页 × 两种风格断言（`verify-pkg-html-all.mjs`，日志 `pkg2-html-verify.log`、结果 `pkg2-html-verify-results.json`）**8/8 全过**：底栏 Miuix `366×62`、飞牛 `390×61`，两者背景 alpha 均为 1（不透明）；四项导航标签单行；每页全部可见按钮（概览 9、配置 12、授权 12、日志 8）边框颜色四边一致、无部分边边框、宽度 ≥44px 者高度均 ≥44px，Miuix 危险按钮保留浅红底；配置页最大行高 Miuix 60px / 飞牛 58px；概览/配置/授权滚到底净间距 Miuix **39px**、飞牛 **30px**；无横向溢出、`pageerror` 为 0；概览「进入对话」可见、`href=/app/qwenpaw/web/`、`text-decoration-line: none`。截图 `shots/pkg2-{miuix,fnos}-{overview,configuration,authorization,logs}-{top,bottom}.png` 已人工查看。
- **验证边界与证据复用**：第二轮包 `488a5481…` 与完成真机升级/保留验收的包 `a797b444…` 的 musl 监督者 SHA-256 逐字节一致（`d6af8a26…789f`），后端 Rust 测试、98 场景平台回调、15 组 API、7 个 SIGKILL 恢复、185 包实装/升级/回滚及 VM4 真机升级保留结论对该二进制继续有效；前端变更已由 390 项严格测试和包内 HTML 四页实测覆盖。**尚未在用户实体手机上安装本 FPK 验证内嵌 WebView 观感**，送审前建议作者装机复核一次。

### 移动端 UI 第三轮修复（全页面排查后，含最终送审包 `47c4fc3f…`）

- **排查范围与方法**：用户要求「排查还存在的其他问题」。以 `audit-remaining.mjs`（两种风格 × 深浅主题 × 中英文 × 320/390/430 × 四页 × 运行/停止/未安装/安装中状态 × 关于/确认/重置密码弹窗 × 横屏 × 200% 字号）与修正算法后的 `audit-remaining-2.mjs`（对比度按祖先合成半透明背景、复选框按关联 label 计触控面积）交叉核对：原始 900 条记录中确认 8 类真实问题，其余为误报（对比度算法未按主题合成、固定底栏遮挡属预期）或环境限制（授权目录弹窗需 fnOS SDK 桥）。
- **已修复（8 类）**：
  1. **深色主按钮对比度 2.86:1**（白字配 `#d98448`）→ Miuix 深色 `--on-primary` 改 `#291505`，实测 **6.10:1**（飞牛深色 8.10:1）。
  2. **英文导航标签折行**（`Access & Backup` 在 320/390 折成两行）→ 新增 `nav.authorizationShort`（英文 `Auth & Backup`，中文不变）仅用于底栏标签，页面标题与 `document.title` 仍用完整文案；导航链接加 `overflow-wrap: anywhere`。390px 中英文均单行；320px 英文仍换行但不裁切（空间不足时的既定降级）。
  3. **320px 日志页横向溢出 32–48px** → `.log-tools-content` 轨道改 `minmax(0, 1fr)`、工具行 `min-width: 0`；实测 320px `docScrollWidth == 320`、无越界元素。
  4. **未安装态「去部署版本安装」与面板同为 `--token-bg`** → Miuix 下改 `background: var(--card-bg)`。
  5. **安装中同屏两个「查看进度」** → 移动端隐藏 `#installRunningTip`，只保留概览卡入口（同步把一处移动端测试的点击目标改为 `#overviewRunningInstall`）。
  6. **触控目标不足 44px**：`main summary`（本机环境 28px、离线恢复 21px、筛选与管理 34px）、`#preinstallBackup` 标签（21px）、日志「自动滚底」标签（34px）、日志级别按钮（英文 `All` 宽 34px）、关于弹窗「复制群号」（28×28）与「关闭」（62×38/34）、重置密码输入框（40px）→ 统一补到 44px，复选框本体 18→22px。
  7. **日志正文可读性**：Miuix 浅色 `--log-info` 0.52→0.68、`--log-warn` `#9c6d1d`→`#8a611a`，飞牛浅色 `--log-warn` `#ad6800`→`#96590a`；移动端日志字号 11.5px→12px。实测 INFO/WARN 均 ≥4.5:1。
  8. **临界 muted 文字（约 4.48:1）** → Miuix 浅色 `--text-muted` 0.54→0.58、飞牛浅色 `#6e7681`→`#636b76`。
- **撤销与取舍**：曾尝试「导航列宽按内容自适应」(`minmax(min-content, auto)`) 让英文长标签不折行，实测在 200% 字号与 195px 视口下会把其他列挤到裁切或宽度不足 44px，破坏既有无障碍用例，已回退为等宽列 + 短标签 + 允许断词。
- **回归与包级复验**：`npm run typecheck` rc=0；`STRICT_CI=1 npm test` **400 通过 / 0 失败 / 0 跳过**（新增 10 项：英文导航 320/390 × 两种风格、深色主按钮对比度、320px 日志对比度/字号/无溢出、单一进度入口、summary/复选框标签/弹窗控件 44px、未安装引导按钮可辨识）。最终送审包 `47c4fc3f…` 的 `www/index.html` 复验（`verify-pkg-html-all.mjs`，日志 `pkg3-html-verify.log`、结果 `pkg3-html-verify-results.json`）**14 项全过**：四页 × 两种风格（按钮边框颜色一致与 44px、summary ≥44px、底栏不透明、导航单行不裁切、配置行 ≤64px、CTA、滚到底净间距 39/30px、日志行 ≥4.5:1 且 ≥12px）、英文导航单行、深色主按钮 6.10/8.10、320px 日志无溢出。修复后全页面排查（`remaining-findings-r4.log`）仅剩三类预期项：固定底栏在当前滚动位置遮挡下方内容（滚到底净间距已验证）、320px 英文导航标签换行、授权目录弹窗需 fnOS SDK 桥。
- **验证边界**：最终包 `47c4fc3f…` 与完成真机升级验收的包 `a797b444…` 的 musl 监督者 SHA-256 仍逐字节一致（`d6af8a26…789f`），后端与载荷证据继续有效；**尚未在用户实体手机上安装本 FPK**。

### 送审提交指引（已废止：仅保留历史记录，禁止上传 1.8.2 旧包或照此代办）

> **【已废止操作，严禁执行】** 本节原题「送审提交指引（供作者在开发者中心操作，或连接已登录浏览器扩展后代办）」及其下列上传、粘贴 334 字日志、审核说明与在线代办步骤**全部已废止**。不得据此在开发者中心创建 `1.8.2` 版本，不得上传 `build/candidates/1.8.2-signed/qwenpaw-1.8.2-x86.fpk`（SHA-256 `47c4fc3f…`），也不得粘贴 334 字旧日志。以下编号项仅作当时历史存档；1.8.3 正式送审须待新包构建、签名、审计与真机验收完成后另行形成指引。

1. **（已废止，禁止执行）** 打开飞牛开发者平台 `https://developer.fnnas.com`（应用 `QwenPaw` / 标识 `qwenpaw`，维护者 `yaozy2020`），创建新版本 `1.8.2`，上传 `build/candidates/1.8.2-signed/qwenpaw-1.8.2-x86.fpk`（SHA-256 `47c4fc3f052fa178c5cc908918e175fc19b151509e378b5081a91fed845d0c10`）。**切勿上传** `attempt1-superseded-port-pref/`、`superseded-before-mobile-ui/`、`superseded-before-mobile-ui-2/`、`superseded-before-mobile-ui-3/` 或任何 `-debug.fpk`。
2. **（已废止，禁止粘贴）** 更新日志粘贴上方 334 字 `manifest changelog` 全文（或应用详情更新日志栏对应的 `README.md` `### 1.8.2 更新日志` 段落，发布批次为合并 1.8.1 的 1.8.2，勿混入已发布 1.8.0 历史）。
3. **（已废止）** 审核说明可粘贴下方「端口监听声明（IPv6 新规送审说明，可直接粘贴）」全文，并按需附：本包最低 fnOS `1.2.1200`、平台依赖 `nodejs_v24:python312`、第三方部署外壳声明（与上游无隶属）、内核按需从所选 HTTPS PyPI 源安装、桌面入口仅经 fnOS 统一网关 UDS、管理端口动态回环且不公网暴露（已在 fnOS 1.2.1202 虚拟机实测全新安装与 UI 升级通过）。
4. **（已废止，禁止据此代办）** 若希望由 agent 在线代办提交：请先在本机 Kimi 浏览器扩展中连接 WebBridge 并登录 `https://developer.fnnas.com` 开发者账号（确认 `http://127.0.0.1:10086/status` 中 `extension_connected:true`），再明确授权提交；提交成功后以开发者中心实际记录为准更新本表状态为「已送审」（送审不等于已上架发布）。

## 1.8.2 版本合并与本地验证批次（2026-12-26，未构建 FPK、未签名、未送审、未发布）

- 版本与日志：`manifest` 版本由未发布的 `1.8.1` 推进为正式形态 `1.8.2`，经 `scripts/sync-version.py` 同步 README badge、`supervisor/Cargo.toml` 与 `Cargo.lock` 并 `--check` 通过；`AUDIT_REPORT.md` 已重生成。1.8.1 不再单列日志，`manifest changelog` 与 README `### 1.8.2 更新日志` 只保留一段合并精简说明（覆盖 `2.3.1.post1` 基线与移除旧 Beta 随包适配、Miuix/飞牛双风格与首装引导、日志来源切换、端口契约优化），保留 README `### 1.8.0 更新日志` 原文与「1.8.0 已上架（2026-12-19 确认）」事实。`manifest desc` 风格标签统一为「Miuix/飞牛双风格」，README 功能列表日志项同步内核/面板日志来源切换。`docs/management-contract-inventory.md` 顶部工作树指称更新为 1.8.2。
- 代码基线：基于已合入本地 UI 提交 `5a364d7`、M5 端口与报错合并 `4a02952`、M6 日志来源切换合并 `72648e5`、M7 UI 修复合并 `12f9a0e` 的分支。内核基线 `patches/verified-version` 仍为 `2.3.1.post1`，`patches/retained-versions` 未改。本轮只改版本、日志、文档及 `platform.rs` 非 1.8.0 迁移目标单测数组（补入 `"1.8.2"`），未运行 `build.sh`、未打包 FPK、未签名、未 push/tag。
- 1.8.0 一次性换源与端口契约实测：1.8.2 二进制下 `pending_upgrade_mirror` 对目标 `1.8.2` 返回 `None`（单测通过）；`test-platform-callbacks.py` 按 manifest 版本进入非 1.8.0 分支，验证空源升级不写 `pip-mirror`、交接/重装升级保留已选下载源且不生成 `pip-mirror-1.8.0` 标记，显式固定内核端口偏好在未传 `wizard_port` 时保留、占用回退如实提示，全部通过。
- 已执行本地验证（均在 worktree `wt-8` 内完成，临时文件与缓存放于 `build/validation/rel182/`，证据日志在 `build/validation/rel182/logs/`）：
  - Rust（工具链 1.99.1，全程 `--locked --offline`，共享注册表仅软链读取）：`cargo fmt --all -- --check`、`cargo build --release --locked --offline --bins`、`cargo clippy --locked --offline --all-targets -- -D warnings` 全部 rc=0。普通 release 二进制 SHA-256：`qwenpaw-supervisor` 为 `a6edf1de05058a52a74a9dd41aff00521b6a4da73322ddf6290555298799dca5`，`qwenpaw-test-runtime` 为 `7808c9c8c06c6c50e3c0f900373db6f650ec29570304a3def664a0fb68a5936a`。
  - Rust 单测：非 root（user+mount+私有 net 命名空间、共享宿主 PID 命名空间使 session/pgid > 1、内层 euid 1000）`cargo test --locked --offline` 主程序 537 项通过（跳过下述 1 项 root 专属用例）、test-runtime 15 项通过，0 失败、0 忽略；`gateway::tests::real_uds_sse_quota_keeps_status_and_authenticated_readiness_available` 在内层 euid 0 隔离命名空间单独通过（1 项）。合计主程序 538 项与 test-runtime 15 项全部通过。
  - 前端（内层 euid 1000，`PLAYWRIGHT_CHROMIUM_EXECUTABLE` 指向 `build/playwright-browsers/chromium_headless_shell-1194/chrome-linux/headless_shell`）：`npm run typecheck` rc=0；`STRICT_CI=1 npm test` 376 项通过、0 失败、0 跳过、0 取消。`npm run test:e2e:gateway` 单次确认仍在 `browser-gateway.py` 阶段因 `OSError: [Errno 22] Invalid argument`（单 UID 映射命名空间无法 `chown` 到内层 1000）失败退出，webServer 未启动、未进入浏览器断言（其清理核对项全部通过，含源码哈希未变、端口关闭与哨兵存活）。
  - 普通 release 黑盒（内层 euid 1000、user+mount 命名空间，显式传 `QWENPAW_TEST_SUP_BIN`/`QWENPAW_TEST_RUNTIME_BIN` 为上述 release 二进制绝对路径）：`test-supervisor-api.py` 15 组 PASS（rc=0，含端口错误码拆分、`GET /port/check` 预检与占用回退）；`test-config-callback.sh` 27 项 OK 全过（ALL CHECKS PASSED）；`test-platform-callbacks.py` 97 个场景通过（rc=0）。
  - 静态门禁：`scripts/preflight.sh`、`sync-version.py --check`、`gen-audit.py --check`、`STRICT_CI=1 scripts/lint.sh` 全部 rc=0；`lint.sh` 使用预置且 SHA-256 与钉值 `f35ae15a…` 一致的 shellcheck 0.10.0 缓存副本离线通过，未触发 curl 下载。
- 未覆盖与限制：上述结果均为源码与本地普通 release 二进制验证，不替代 1.8.2 FPK 构建审计、签名验签及真机安装/升级验收。1.8.2 未构建调试或签名 FPK、未送审、未发布、未做真实 NAS/手机/外层 HTTPS 验收；`test-gateway-uds.py` 多 UID 夹具与 Gateway Playwright E2E 受本环境单 UID user namespace 限制未跑通，送审前须在 CI 或满足多 UID 的环境补齐。

## 性能方案落地批次（2026-12-26，未构建 FPK、未签名、未送审、未发布）

依据 `build/validation/perf-explore-1.8.1/` 的 M1–M4 调查报告，逐项按当前工作树独立核对后只落地低风险项，其余按结论延后或否决。M1 关于「JS 每请求强制 identity 并重复解压重压缩」的描述在当前基线不成立：三版随包适配均为 `native_base_path=true`，此时 `rewrite_paths=false`、`rewrite_kind` 恒为 `None`，真实代价只在 `/`、`/login`、`/console`、`*.html` 入口页。

已落地（工作树未提交）：

- **TCP_NODELAY**：`main.rs` 与 `gateway/web_proxy_manager.rs` 的 `axum::serve` 加 `.tcp_nodelay(true)`；`gateway.rs` 两个上游 `HttpConnector` 加 `set_nodelay(true)`（hyper-util 默认显式关闭）。
- **动态 gzip 阈值**：`gateway.rs` 新增 `dynamic_compression_predicate()`（`SizeAbove(1024)` + gRPC/图片/SSE 排除，与 tower-http 0.6.11 `DefaultPredicate` 仅阈值不同），用于独立反代 TCP 入口与挂载 Console 转发；已带 `Content-Encoding` 的响应仍由框架无条件跳过。
- **版本列表**：`version.rs::build_version_list` 改为一次解析 + 单趟排序（发布时间降序、同值版本降序、保持原始键序），并新增与旧两趟实现逐字段对比的等价性测试（含 `2.3.1` 与 `v2.3.1` 等版本并列及截断）。
- **更新说明客户端复用**：`release_notes.rs` 以 `OnceLock` 复用固定配置 blocking client，并加 Send/Sync 编译期断言。`platform.rs` 内核版本探针**保持每次新建**——探针失败会阻断自动重装，不冒复用陈旧连接的风险；`version_index`（每次传不同超时）与 `project_dirs`（每次传不同 socket 与超时）同样保持原样。
- **benchmark 工具**：`scripts/benchmark-performance.py` 新增 `--connection-mode {close,keep-alive}`（按工作线程池化、每请求最多重连一次且仅在复用连接零字节失败时、业务失败不重试、`incomplete_body` 不入池）、`--min-requests`、0.1ms 延迟直方图，以及 `reconnects`/`effective_rps_cap`/`throughput_capped` 上报；`scripts/test-benchmark-performance.py` 由 25 项增至 33 项，并接入 CI `validate`。
- **面板字节预算门禁**：新增 `scripts/check-panel-budget.mjs` 与 9 项单测，接入 `build.sh`（`build.mjs` 之后硬失败）与 CI（`validate` 的 `node --test`、`web` job 门禁）。当前 `web/dist` 实测 `index.html` 400,384 B / gzip9 122,689 B / brotli11 104,031 B / 内联 CSS 68,634 B、`auth-callback.html` 11,876 B，均在预算内。
- **更新日志**：`manifest changelog` 与 README `### 1.8.2 更新日志` 增补响应性能一句，`AUDIT_REPORT.md` 已重生成。

已执行验证（证据在 `build/validation/perf-land-182/logs/`）：

| 层次 | 结果 |
|---|---|
| Rust | `cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings`、release 构建通过；隔离命名空间内主程序 538 项通过 + 1 项环境前置失败、test-runtime 15 项、root 专属 SSE 1 项通过 |
| 黑盒 | `test-supervisor-api.py`、`test-platform-callbacks.py` 通过（使用本轮 release 二进制） |
| 脚本 | benchmark 单测 33 项、面板预算单测 9 项与门禁本身通过 |
| 仓库门禁 | `preflight.sh`、`gen-audit.py --check`、`sync-version.py --check`、`STRICT_CI=1 lint.sh` 通过 |

环境前置失败项：`service::tests::check_identity_accepts_cmdline_when_another_users_exe_is_unreadable` 需要存在「其他用户且 `/proc/<pid>/exe` 不可读」的进程，本隔离命名空间内没有；同一环境改用内层 root 复跑通过，且本轮改动未触及 `service.rs`，不计为通过。

未覆盖与限制：未复测任何性能数字（40ms 停顿、FPK 体积、NAS 耗时估算均沿用 M1–M3 的实测或模拟值）；未构建 FPK、未签名、未送审；`test-gateway-uds.py` 多 UID 夹具与 Gateway Playwright E2E 仍受本环境单 UID 限制未跑。

延后（需独立批次或前置条件）：静态控制台 ETag/304 与缓存、`needs_identity` 与 `rewrite_kind` 统一、immutable 资产改写与压缩结果缓存（同一批代理改动，需新测试）；M3 推荐 1（清单裁剪 + 升级预检与全量物化解耦，需把全量源校验重锚到 `InstallPlan::prepare`/`apply` 并补成对测试）；M3 推荐 2（方案 A-1，FPK 约 −44%，需新增纯 Rust brotli 解码依赖与真实离线安装复测）；CI test-hooks 与普通 release 共享 target（须先解决产物覆盖顺序与摘要记录）；`opt-level` 由 `z` 改 `s`（需真机 A/B）；上游连接池合并与公网门禁开销（合并双探测属跨内核补丁，须安全评审）；UDS keep-alive 与 lstat 缓存。

否决/禁止：`opt-level=3`（+1.5 MB FPK、+30% 编译）、thin LTO + `codegen-units=16`、根包 override、`panic=abort`（安装事务依赖 `catch_unwind`）、动态 `compression-br`、tokio feature 精简、M3 列出的 5 项伪优化。

## 2.3.1.post1 适配与旧 Beta 随包兼容移除（2026-12-25，未签名、未送审、未发布）

本轮由用户明确要求适配 PyPI 新发布的 `2.3.1.post1` 并移除旧 Beta（`2.3.1b2`、`2.3.1b3`）随包兼容。外壳开发版本沿用未发布的 `1.8.1`，未执行签名、送审、发布或真机安装，未操作真实 NAS 服务、用户数据或凭据。Docker daemon 未运行且未启动，全部运行时与实装测试在本机隔离的 user/PID/mount/network 命名空间内完成，内核运行期断网、安装包经命名空间内本地 HTTPS 索引提供。

- 上游事实：`v2.3.1.post1` tag 提交为 `4f833b729b179b76714ddff5bd1fcb6385bdf652`；PyPI 官方 wheel SHA-256 为 `26a5a02ab9103dd40986559d7dbdc0e4c6c750f15ca89b43999286c793d97a9c`（sdist 为 `04e73eaf1ca7cec0b002d3a5e4b75050195a3dbb7d87606bfa330114d4b4dca9`）。上游 PR #8719 已于 2026-12-16 合入（merge commit `3a4a7d18c2eda10411d48f613993de63b0cc3c99`，合入时 PR 头 `963152d6798185fa3427990bbff40db06714bbfb`），正式基线因此不再重复叠加 PR #8719。旧 `2.3.1` 适配所用的 PR 头 `d2d01dfc…` 早于最终合入头。
- 基线与保留集：`patches/verified-version` 改为 `2.3.1.post1`；`patches/retained-versions` 改为 `2.3.0.post1`、`2.3.1`（沿用 `2.3.1` 接替 `2.3.0.post1` 时保留旧正式钉的先例，`2.3.0` 既有兼容路径不动）。`SOURCE_COMMITS` 删除 b2/b3、加入 `2.3.1.post1`。删除 b2/b3 载荷目录、源码补丁、`shared_console.py`、`patches/console-2.3.1-legacy/` 与 `shipping_payloads()` 的 Beta Console 组合；三版各自使用本版独立构建 Console。版本列表中 beta 仍不推荐、不预选，手动选择只走非随包依赖解析（只锁引导安装器，不宣称依赖全锁），不进 `adapted_versions`；`overview.previewPatch` 标签随之清理。
- `entry_login::compatible`：当前三版（`2.3.1.post1`、`2.3.0.post1`、`2.3.1`）继续比对完整三文件字节；不再随包的早期文件组合改为 6 个显式 SHA-256 三元组，只在字节匹配失败时用于识别**已安装**的完整文件集，避免旧实例外壳升级后因私有入口迁移记录被拒启动。这些摘要从不选择、修复或安装载荷，跨版本混合与未知改动仍拒绝（已用穷举组合与原判定核对等价）。
- `2.3.1.post1` 源码补丁 `patches/qwenpaw-2.3.1.post1-base-path-source.patch` 只含 40 个 fnOS 差异文件（`console/` 前端与测试、`app/` 6 个私有 Python 文件及 4 份依赖文件），不含已上游化的 PR #8719；SHA-256 为 `7ec58924621cd0b5e1646d4c4d0e07b2e5ff251791d8f063d9618d35fa64eb92`。由 `prepare-base-path-source.py --version 2.3.1.post1` 从 tag `git archive` 重放到干净源码 `diff -rq` 零差异。两个 3-way 冲突仅在 `console/src/api/request.ts` 与 `routers/auth.py` 的 import 行，已同时保留上游（`isTauri`、`deployment_type`/`platform_origin`）与 fnOS 逻辑。载荷清单 925 个文件（仅 11 个非 Console 文件，含规范化重打包的 `official_channels/voice-0.1.4.zip`）、1,815 条删除记录，manifest 486,881 字节、SHA-256 `473609db2ae67496e74233194431ff2dd715d8c6a869b626ba412e20a174460c`，逻辑载荷合计 55,062,568 字节；因 PR #8719 已在基线内，post1 清单不写 `upstream_pr` 字段，`gen-audit.py` 按已合入基线生成说明。
- 原生 `base_path.py` 与上游官方文件一致（SHA-256 `829cdd3e…`），未重复入载荷。隔离静态运行器新增同哈希固定夹具 `scripts/testdata/console-static/app/base_path.py`，仅在载荷未覆盖 `base_path.py` 时使用；`test-console-static.py` 与 `test-entry-migration.py` 同步支持“载荷覆盖则用载荷、否则用官方 wheel 原文件”。
- 依赖锁：`requirements.lock` 共 185 个精确包钉与全量哈希；`tree-sitter`（`0.27.0`）与 `tree-sitter-bash`（`0.25.1`）在 `2.3.1` 中已是传递依赖钉，post1 提升为直接依赖后版本不变。`constraints.txt` 按锁内包顺序逐行导出，`bootstrap.lock` 仍为 `pip==26.2.2` 与 `uv==0.13.12`（与原锁字节一致）。
- 未签名调试包：`build/validation/compat-231-post1/fpk-final/qwenpaw-1.8.1-x86-debug.fpk`，49,630,584 字节，SHA-256 `c4dc48e72bed3cb2abc173fd5161768630cee4a2202daf380690fcbfb56a1bf5`。连续两次 `FPK_MODE=debug` 构建产物及包内 musl 静态监督者逐字节一致（包内二进制 5,280,488 字节，SHA-256 `b6a72caecfcb4f6d871b39fc1a3e60c4b87c087dac345afd6c5f081a5b8661d7`）。fnpack 1.3.4（SHA-256 `f1c8579c…` 匹配钉值）打包，`audit-fpk.sh` 全过：包内恰好三版载荷（文件数分别为 925、1,165、967），解压后各低于 64 MiB，gzip/Brotli 兄弟文件还原一致，无 test-hooks 标记。
- 本轮已执行验证（非历史结果）：
  - 源码与载荷：`prepare-base-path-source.py` + `build-base-path-patch.py` 从干净 tag 生成载荷；`check-console-payload.mjs` 对源载荷及 `test-shipping-console.py` 从暂存 `console-sha256` 对象与 gzip 还原出的三版逻辑目录全部通过；`test-shipping-console.py` 2 项、`test-console-static-runner.py` 7 项、`test-base-path-source.py` 5 项、`test-rate-limiter.py` 9 项通过。
  - Console（本机 fnOS Node 22.24.0，符合上游 `.nvmrc` 22.23.4 同主版本；`package.json`/`package-lock.json` 保持官方 post1 未改）：`npm ci` 后 `npm run build`（tsc、Vite、monaco CSS、预压缩、首包预算）通过；全量 Vitest 745 个测试文件全过，9,991 项通过 + 2 项预期失败、0 意外失败。`run-console-static-tests.py --all-shipping` 三版各 34 项通过、0 跳过、各提取 38 个页面实例。
  - 管理台 Web：在按 `package-lock.json` 全新 `npm ci` 的隔离副本中 `typecheck`、`npm run build`、`STRICT_CI=1 npm test` 全部通过（350 项通过、0 跳过；浏览器使用 `PLAYWRIGHT_CHROMIUM_EXECUTABLE` 指向 `build/playwright-browsers` 的 `headless_shell`，因沙箱无 `/sys` 完整 Chrome crashpad `SIGTRAP` 且 `/usr/bin/chromium` 包装脚本缺 `/etc/chromium.d`）。
  - Rust（工具链 1.99.1，`cargo fmt --check` 通过）：非 root（命名空间内 euid 65534）`cargo test --locked` 主程序 522 项 + 测试运行时 15 项全过（该用例跳过唯一硬要求 euid 0 的 SSE 用例），该 SSE 用例在独立 euid 0 用户/PID/mount/net 命名空间单独通过；严格 `cargo clippy --locked --all-targets -- -D warnings` 通过。
  - 运行时黑盒（GNU 普通 release 监督者 `721e9b61…`、测试运行时 `7808c9c8…`，各自独立命名空间）：`test-supervisor-api.py` 14 组通过；`test-runtime-venv-contract.py` 通过；`test-locked-install.py` 对三版共 9 项 `LOCKED_INSTALL_PASS`（真实 `uv 0.13.12`/`pip 26.2.2`、两轮安装、缓存隔离、未知缓存修改拒绝与恢复）；`test-platform-callbacks.py` 92 个场景通过；`test-gateway-uds.py --permission-only` 非 root 权限拒绝用例通过。
  - 入口与浏览器原生鉴权（`test-entry-migration.py`，本脚本使用 `test-hooks` 构建 + `QWENPAW_ENABLE_CRASH_POINT=1` + `QWENPAW_TEST_GATEWAY_PEER_EXE` 作为非 root Gateway 对等可执行文件凭据；该构建不进 FPK）：`2.3.1.post1` 与 `2.3.1` 双版均跑满全部 14 组 PASS，含 Chromium 浏览器迁移、密码恢复、预览 Cookie、深链刷新、迟到 401 竞态、38 页原生反代与重启持久化。脚本顺带修正了旧基线 `2.3.1` 对照同样失败的三处旧假设（硬编码 `python3.11` 路径改为真实 venv、裸 `/`/未挂载路径期望对齐 `BasePathMiddleware` 契约、连续测试重启前在旧监督者停净后清除测试限次计数），未放宽生产断言。普通 FPK musl 生产二进制另行实测拒绝非 root Gateway UDS 对等方（403）。
  - 真实官方内核离线实装（同一 FPK `c4dc48e7…` 内 musl 二进制与包内 `sha256-gzip-v1` 暂存载荷，隔离断网命名空间 + 本地 HTTPS 索引）：真实 pip 哈希引导 + 真实 uv `--require-hashes` 安装全部 185 个锁定依赖（含本地构建 `alibabacloud-tea`、`proxy-tools` 两个 sdist）。实测 `2.3.1` 实装（967 文件、2,793 删除项、标记与缓存核对）→ init-token 无头回环注册 403、带头 200、重复 403、公网预注册失败关闭 503 → 聊天创建与改名 → 升级 `2.3.1.post1`（925 文件、1,815 删除项全核对、精确版本与重启健康）→ 账号/改名聊天/用户数据文件保留 → `deployment_type`/`platform_origin` 字段核对 → 预览 Cookie `HttpOnly`/`SameSite=Strict`/base-path Path 与作用域拒绝（业务 API 带预览 Cookie 401、预览路由非 401）与 `DELETE /api/hub/pawapps/sessions` 返回 204 → 私有 UDS 密码重置 200、旧密码与旧令牌均 401 → 桌面绑定迁移、内核重启新 PID 后原登录与私有 UDS 二次重置可用、前缀 `<base href>` 恰好一次且无双重前缀 → 篡改包内 `console/index.html.gz` 对象后重装按预期失败（报 `压缩载荷超限或含尾随数据`），回滚保留环境、版本钉、账号与数据哨兵，无 staging 残留、`recovery_required` 为假，监督者以 0 退出。归档日志在 `build/validation/compat-231-post1/logs/real-kernel-final-pass.log` 与 `final-real-kernel-*.log`。
  - 仓库门禁：`gen-audit.py --check`、`sync-version.py --check`、`preflight.sh`、`STRICT_CI=1 lint.sh`（含钉住哈希 shellcheck 0.10.0）、`build.sh` 内嵌 preflight 与 `audit-fpk.sh` 通过。
- 未覆盖与限制：
  - `test-gateway-uds.py` 的 `GatewayUDSTests` 类与 `web` 的 `test:e2e:gateway`（`scripts/browser-gateway.py`）未能在本环境完成：两者夹具设计为客户端 root（UID 0）与内核/服务内层 UID 1000 两个不同 UID，需 `chown(…, 1000, 1000)` / `setpriv --reuid 1000`，而本沙箱外层 user namespace 的 `uid_map` 仅映射单个宿主 UID（`0 → 939`），子命名空间无法映射第二个内层 UID，内核返回 `EINVAL`。已跑相邻覆盖（非 root 权限拒绝、生产 FPK Gateway 非 root 对等方 403、Rust Gateway 单测、独立反代与私有原生入口实装链路），但不替代多 UID/特权隔离环境的完整 Gateway UDS 与 Gateway E2E 门禁，送审/发布前须在 CI 或满足多 UID 前置的环境补齐。
  - 真实 FPK 测试内核运行于隔离回环命名空间，外网模型发现失败回退静态目录属预期离线现象；未验证在线模型推理、真实语音通话、Chrome 扩展安装器、Data 插件、真实手机 App、外层 HTTPS 反代或 fnOS 应用中心安装/升级回调真机链路。未进行本机签名或验签（本轮未要求签名）。


## 端口监听声明（IPv6 新规送审说明，可直接粘贴）

> 本应用默认不监听任何 IPv6 端口。桌面入口经飞牛统一网关（Unix Socket）接入；管理回环 HTTP 与 QwenPaw 内核服务均仅绑定 IPv4 回环 `127.0.0.1`（内核以 `--host 127.0.0.1` 启动）。可选的独立 Web 反代默认仅绑定 IPv4 回环，须由用户在控制台显式开启内网开放后才绑定 `0.0.0.0`（仅 IPv4），任何状态下均不监听 IPv6。若用户在应用之外自行修改配置或系统网络设置导致出现 IPv6 监听，属于用户自身行为，非本应用默认行为，相关后果由用户自行承担。

本声明仅说明默认监听行为；FPK `manifest` 保持 `checkport=false`、不声明固定 `service_port`，包版本号不因声明调整而变化。

## 1.8.0 健康检查诊断签名包（2026-12-18）

- 当前正式签名包为 `build/validation/health-diagnostics-signed-20261218/fpk/qwenpaw-1.8.0-x86.fpk`，40,332,870 字节，SHA-256 为 `f373d27f7a3a9c3cf7d6e48eddc6f5c5eb111a784a0952c270f0812b02c00c64`。构建基于 `main` 的 `62977c4` 和当前工作树中的载荷、文档修改。fnpack 1.3.4 本机签名，证书 DER SHA-256 为 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838`；未送审或发布。
- 首次构建因当前 PATH 缺少 `x86_64-linux-musl-gcc` 在编译阶段停止，未生成 FPK。随后沿用既有本地 musl specs、隔离 HOME 和离线 Cargo 配置复跑成功，未改变产品源码或降低静态链接要求。包内两份监督者 SHA-256 均为 `971ce1cf613cb694697de0eb59bffbb82c6d0649ff9b6348b5974b154b6f31ed`，无 PT_INTERP，使用 musl 静态链接。
- 构建内 preflight、白名单与归档审计、RSA-SHA256 验签通过，独立 `audit-fpk.sh` 再次全部通过。四版载荷逐项核验，管理 HTML 与本轮构建一致。产物摘要见 `package-evidence.json`，构建和独立审计见 `build-signed-retry.log`、`audit-signed-independent.log`。
- 从最终包提取的监督者通过真实 HTTP 安装、venv 和本地索引契约。失败任务实际返回 `health_timeout`、检查地址、30 轮、15.1 秒及连接拒绝详情，回滚后旧版本和用户数据保持可用，测试进程与端口已清理。记录见 `package-runtime-contract.log`。本轮未重新执行虚拟 fnOS、实体 NAS、手机、托管 CI 或应用中心验收。

## 1.8.0 健康检查明确诊断（2026-12-17，工作树）

- 安装、手动启动、配置重启和升级检查共用分类健康诊断。最终错误包含检查地址、已尝试轮次、耗时及最后一次失败详情，区分连接、请求写入、响应读取、HTTP 状态、JSON、`version` 字段缺失和版本不一致；安装仍返回 `health_timeout` 并按原事务回滚。状态行和版本值限制长度并去除控制字符，响应正文不进入错误消息。
- 两项新增 Rust 回归在旧实现上分别只有“健康检查未通过”，修复后连接与协议分类断言通过。相关 7 项健康检查和 6 项内核期限测试通过，Rust 格式、全目标严格 Clippy、仓库 preflight、严格 lint、审计一致性及差异空白检查通过。
- 普通 release 经真实 HTTP 安装、venv 和本地索引契约验证通过。非启动版本的最终安装错误实际包含 `health_timeout`、检查地址、30 轮、耗时和连接拒绝详情，回滚后旧版本及用户数据保持可用。验证使用 `build/validation/health-diagnostics.xkuNHDMB/target/release/qwenpaw-supervisor`，SHA-256 为 `b2060a0dd324832ca525685aeefcb61141aa30aebc54d4027af33d499d1ddef3`；临时 Socket 使用指向工作区临时目录的短路径，测试进程与端口已清理。
- 宿主全量 Rust 为 500/523 通过、23 项失败，失败仍是当前 UID 1000 下要求 root、`/proc/.../cwd` 路径断言及运行时工具/环境差异；本轮健康检查相关用例均通过。上述结果属于源码验证，新签名包及包内复验见上节。

## 1.8.0 post1 登录清理修复与正式签名包（2026-12-17）

- 当前正式签名包为 `build/validation/post1-pawapps-fix-20261217/fpk/qwenpaw-1.8.0-x86.fpk`，40,329,240 字节，SHA-256 为 `dbaf0c7ba5901dc0187f02bf08b93810180054196cecfa00ed495c1f78dae0ce`。fnpack 1.3.4 本机签名，构建审计及独立 RSA-SHA256 验签通过。证书 DER SHA-256 为 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838`。尚未送审、发布或提交本轮修改。
- 本轮补齐 `2.3.0.post1` Console 的 PawApps 清理。同步保存新 Token 后序列化清理并读取完整响应体，登录及注册等待清理结束后导航，清理失败仍不阻断登录。源码补丁 SHA-256 为 `f9286b840dab8d53efc3a24e411e5d152843c407d9ff713ff3c30b3afc8874cb`。38 个后端文件与前序载荷逐项同摘要，内核版本钉保持不变。管理 HTML 和两份监督程序均与前序正式包同摘要，新包增加 46,698 字节。
- 两项新增回归在旧实现上失败，修复后定向 26 项通过。post1 的 Vite 契约测试原先错误采用 2.3.1 的断言，本轮按 post1 现有的 `__qpBase`、`__qpBaseUrl` 和 `renderBuiltUrl` 校正期望，未改变生产路径处理。完整 Console 693 个测试文件通过，8,956 项通过及 2 项既有预期失败，退出码为 0。五个变更文件的 ESLint、Prettier、生产构建、源码补丁检查、出货 Console 检查、载荷完整性、preflight、主仓严格 lint、审计一致性及差异空白检查均通过。
- fnOS 1.2.1202 独立虚拟机通过真实应用中心手动安装已发布 1.7.3 原签名包，其 SHA-256 为 `4d73a9349a44012c1469ace49373dd4390ec652e851bf6c1f2f3245abbd9ecd8`，部署 post1 并创建原生账号及聊天。旧版在业务检查通过的同时复现 PawApps `ERR_ABORTED`。随后经应用中心手动升级到本节精确签名包，外壳显示 1.8.0，原 post1 无需手动补装，原账号和升级前聊天读回正常，新建、改名、历史、刷新、模型设置页及预览凭证检查通过。
- 升级后的真实 Chromium 严格检查退出码为 0。清理依次观察到 DELETE 请求、204、`requestfinished` 和页面导航，无清理取消。每次等待网络空闲后连续刷新 10 次，聊天及输入框均正常，共记录 2,027 个静态资源 200 响应，无同源请求失败、HTTP 错误或脚本异常。隔离策略阻止了 45 次外部请求，外部服务未计入同源验收范围。
- 升级前将下载源设为阿里云并刷新读回，升级后读回腾讯云。升级后手动改选阿里云、刷新读回，再改腾讯云并刷新读回，确认本次迁移后仍允许自由选源。安装后的 1,165 个适配文件均与新清单同摘要，两份监督程序均为 `3649190f8b5a30133eb05713877eb9ba7e1ba68297d5e30216de9b34114a5f14`，受管内核进程的 `TRIM_*` 和 `wizard_*` 变量为 0。
- 保留两项测试工具失败。首次上传前脚本因应用中心显示“启用”而等待“打开”超时，核验服务、管理 API 及版本钉均正常后继续正式上传，未重启服务或绕过业务检查。首次升级后检查完成业务验证，但新增刷新用例等待不存在的 `.tiptap` 元素超时，按 post1 实际输入框结构修正选择器后完整复跑。原失败分别见 `vm/logs/upgrade180.log` 和 `vm/logs/after180.log`，最终严格结果见 `vm/logs/after180-final.log`。
- 证据根为 `build/validation/post1-pawapps-fix-20261217/`，包摘要见 `package-evidence.json`，源码和完整 Console 结果见 `green-final.log`、`console-full-final.log`，签名审计见 `build-signed.log`、`audit-signed.log`，安装内容核对见 `vm/logs/installed-package-verification.log`。虚拟机 ACPI 请求未完成关机，随后通过已核验身份的回环 SSH 执行 guest `systemctl poweroff` 正常关机，QEMU 进程及 pidfile 均已消失。两次记录分别见 `vm/logs/stop.log`、`stop-guest.log`。原始底盘保持停止且未修改。
- 历史首次静态资源 403 的拒绝层仍待证据，本轮未复现，不能据此宣称根因已修复。前序宿主全量 Rust 的 23 项环境、权限及路径失败保留在下节，本轮 Rust 源码和出货程序未变，未重跑该全套检查。商店渠道按用户确认不单独验收，尚未覆盖托管 CI、实体 NAS 与手机、外层 HTTPS、在线模型、语音及长期稳定性。

## 前序 1.8.0 更新日志修订后的正式签名包（2026-12-17）

- 前序正式签名包：`build/validation/release180-notes-20261217/fpk/qwenpaw-1.8.0-x86.fpk`，40,282,542 字节，SHA-256 `38d9e0c08c552887e8e11f75fd34a0c8fca9b0a7ea63075cd0791676a71e6f41`。fnpack 1.3.4 本机签名，证书 DER SHA-256 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838`。
- 更新日志已按对外发布说明整理，删除内部迭代事项，并说明腾讯云默认源、升级时统一迁移至腾讯云、升级后仍可由用户选择其他源。包内 manifest 版本、平台及更新日志与当前源码核对一致。
- 构建内 preflight、白名单与归档审计、RSA-SHA256 验签、独立 `audit-fpk.sh`、校验摘要、两份静态 musl 监督者及四版适配载荷审计通过。相较旧 `recover180/release`（40,280,720 字节，SHA-256 `89d22d0560c66241e0caabcb9d3e7886653b959231d98a519da06e319b1acc14`），新包增加 1,822 字节；监督者摘要从 `dd45a24961ae6836da211747fe8d0b458746ae37daf4172aa7fc9b928cc26967` 更新为 `3649190f8b5a30133eb05713877eb9ba7e1ba68297d5e30216de9b34114a5f14`。
- 精确包内监督者的 8 项镜像解析、API、安全和升级策略 Rust 测试通过。以该包提取的 supervisor 运行平台升级回调，验证旧阿里云配置升级迁移至腾讯云、升级后切换 PyPI 官方源、重复回调保留用户选择，1 个场景通过。记录见 `cargo-mirror-tests.log`、`package-upgrade-mirror.log`。
- 主机全量 Rust 测试为 498/521 通过、23 项失败；失败包含 `/proc/.../cwd` 路径断言差异、要求 root 的隔离用例（当前 UID 1000）及运行时工具/环境差异。此最终包已在隔离 fnOS 1.2.1202 虚拟机从已发布 1.7.3 手动升级验收：应用中心完成升级并显示“打开”，外壳为 1.8.0、内核仍钉在 `2.3.0.post1`；原账号及升级前哨兵聊天可读回，新建/改名/历史、模型设置页通过，HTTP 错误为 0。向导提示本次升级统一切换腾讯云且以后可换源；升级后默认显示腾讯云，腾讯云→阿里云及阿里云→腾讯云切换均在刷新后持久化。严格浏览器检查仍以失败码结束：PawApps 会话清理 `DELETE /app/qwenpaw/web/api/hub/pawapps/sessions` 被浏览器记录 `net::ERR_ABORTED`，同时观察到响应 204 且完整读取响应体；未放宽失败判定。VM 证据位于 `build/validation/release180-notes-20261217/vm/logs/final-before.log`、`final-upgrade.log`、`final-after.log`、`final-mirror-aliyun.log`、`final-mirror-tencent.log` 及同目录截图。未送审。构建与测试证据位于 `build/validation/release180-notes-20261217/`。

## 1.8.0 飞牛入口静态资源恢复和登录跳转（2026-12-17）

以下验证对应更新日志精简前的签名包 `build/validation/recover180/release/qwenpaw-1.8.0-x86.fpk`，40,280,720 字节，SHA-256 为 `89d22d0560c66241e0caabcb9d3e7886653b959231d98a519da06e319b1acc14`。fnpack 1.3.4 本机签名，包内证书与 `group180/release` 相同。构建审计和独立 RSA-SHA256 验签通过。相比 `group180/release` 增加 72,380 字节。`recover180/release-control/` 为本轮初版对照包，未包含登录重复跳转及自定义 API 修正。未送审、未发布。下列证据均相对 `build/validation/recover180/logs/`。

- 修复飞牛挂载页面不带同源会话复查、把 13 字节错误文本当作可用脚本，以及重复导航把 `/login` 嵌套进登录目标的问题。保留自定义 API 基址、独立入口原有行为和服务端鉴权。具体范围见[管理契约](management-contract-inventory.md)。历史首次 403 的拒绝层仍未确定。启动时出现的一次 503 等待页单独保留，尚未触发故障注入，不计入就绪后验证。
- `2.3.1` 源码补丁 SHA-256 为 `a284f5c8f404303ef145ee4046ff29f9ab493f7e4499239349293832bde59936`，从上游锁定基线无模糊回放后逐文件一致。共享入口 `index-CfXF0WFu.js`、`ThemeContext-B_3NgYL0.js`、`i18n-BH_pAcbD.js` 的摘要分别与正式版及两个 Beta 的成品清单一致。`post1` 沿用独立载荷。四版迁移清单可识别上轮签名包全部 4,040 个文件。见 `second-migration.log`、`second-shared.log`、`second-payload.json`、`second-release.log`、`second-verify.log`、`second-delivery.log`。
- 定向用例在旧实现上分别复现默认路径复查失败、自定义 API 被覆盖和嵌套登录目标。初次全量检查发现自定义基址回归，第二次运行期间新增的三项导航用例在修正前失败。最终源码完整运行 725 个文件，9,575 项通过，2 项既有预期失败。六个变更文件的 ESLint、Prettier、生产构建、主仓预检和严格 lint 通过。见 `red.log`、`custom-red.log`、`nav-red.log`、`nav-green.log`、`full-final.log`、`build-v2.log`、`second-preflight.log` 和 `second-lint.log`。
- fnOS 1.2.1202 干净副本通过应用中心手动安装已发布 1.7.3 签名原包，装好 `2.3.1b3`，注册原生账号，选择阿里云并刷新读回。手动升级至上述签名包后原版本钉仍运行，控制台读回腾讯云。改选清华大学镜像源后刷新读回，选回腾讯云，再手动升级内核至 `2.3.1`。同一受理序号与实例确认 `done`、运行中和实际版本一致。见 `second-before.log`、`second-aliyun.log`、`second-upgrade.log`、`second-tencent.log`、`second-choose.log`、`second-reselect.log`、`second-kernel.log`。
- Chromium 141 走真实飞牛挂载路径，最终七组均用原账号登录，PawApps 清理依次观察到 204、`requestfinished` 和页面导航。等待网络空闲后正常刷新，`2.3.1b3` 5 次、`2.3.1` 20 次，含首开分别记录 557、1,937 次静态响应，无同源请求失败、HTTP 错误或脚本异常。隔离策略分别阻止 15、51 次外部请求。见 `browser-2.3.1b3-normal-ThemeContext-1797455014213.json` 和 `normal-result.log`。
- 独立故障组在浏览器模拟指定脚本首次返回 403，后续复查和自动导航走真实网络。`2.3.1b3` 主题脚本、`2.3.1` 主题脚本及 i18n 均经三轮核验后约 2.1 秒自动重载一次，脚本两次复查及重载后的内容均与成品摘要一致，聊天请求成功，编辑器恢复。见 `browser-2.3.1b3-once-ThemeContext-1797455005317.json`、`browser-2.3.1-once-ThemeContext-1797455111730.json` 和 `browser-2.3.1-once-i18n-1797455104544.json`。保留前期观测失败记录，最终按响应阶段采集摘要，含 Chromium 标为 XHR 的复查。
- `2.3.1` 另两组模拟持续 403 和首次 403 后持续返回 HTTP 200、13 字节 `invalid token`。分别记录为 `denied` 和 `unavailable`，约 30 秒超时，均未自动重载。仅指定故障资源出现预期的加载失败，其他同源请求未见异常。见 `persistent-result.log`、`invalid-result.log`。测试副本均已关闭，见 `second-stop.log`。未测试商店渠道、实体设备、手机、外层 HTTPS、在线推理或托管 CI。

## 1.8.0 默认腾讯云与升级后自由选源（2026-12-17，前序对照）

本节记录前序包 `build/validation/group180/release/qwenpaw-1.8.0-x86.fpk`，未送审。以下相对路径均从 `build/validation/group180/` 起算。`signed/`、`tencent-signed/`、`final-signed/` 是更早的对照物料。

- 成品 40,208,340 字节，SHA-256 为 `0e0b9a2a22e7c2bb48a8f29f00aca358b7e4c9138173a500be91e4f5f8e90a2d`。相比原 `signed-lifecycle` 的 61,081,525 字节，减少 20,873,185 字节（34.17%）。fnpack 1.3.4 本机签名，构建与独立审计均通过 RSA-SHA256 验签，证书 DER 摘要与本机一致。详见 `logs/build-release.log`、`logs/audit-release.log`。
- 安装向导和控制台首项均为腾讯云。升级至外壳 1.8.0 时，按原版本钉恢复或更新适配所需下载统一使用腾讯云，成功后将旧源（含自定义）一次性替换为腾讯云。升级后可立即更换。重复回调、保留数据重装和后续版本尊重用户选择。前端未读到下载源时省略该字段，管理层优先使用已保存配置，配置缺失才用腾讯云。显式选择 PyPI 仍有效。
- 两份监督程序 SHA-256 均为 `dd45a24961ae6836da211747fe8d0b458746ae37daf4172aa7fc9b928cc26967`。与 `final-signed/` 比对仅管理首页及其 `.gz`、`.br` 变更。`logs/compare-release.log` 对照确认，44 个隔离升级场景使用的二进制与本包完全一致，含 pip、uv 实际取源、预检和下载失败保留旧源、重复升级及保留数据重装。见 `logs/final-upgrade-callbacks.log`。受影响的 Rust 测试 80 项、测试运行时 15 项、前端 343 项通过，未跳过。详见 `logs/default-green.log`、`logs/test-runtime-unit.log`、`logs/source-web-ci.log`。
- 交付包在 fnOS 1.2.1202 独立副本上实测。应用中心手动安装 1.7.3 签名原包，使用腾讯云装好 2.3.1b3 后在控制台改回阿里云并刷新读回。应用中心手动更新至 `release/` 包后，控制台读回腾讯云，`2.3.1b3` 仍在运行，无需手动补装。改选清华大学镜像源后刷新与整机重启均读回清华。通过飞牛选择器新建并绑定中文目录，重启后授权及工作区接口均返回 200，`issues=[]`，该目录只绑定一次。见 `vm/logs/src-aliyun.log`、`src-upgrade.log`、`src-select.log`、`src-picker-create.log` 和 `src-reboot*.log`。按本轮确认的验收口径，1.7.3 签名原包手动原地升级至 1.8.0 并完成功能验证即为升级验收通过。商店渠道不单独测试。
- 应用中心出现「打开」后约 0.4 秒首次访问 `/app/qwenpaw/web/` 返回 Gateway 的 503 等待页。约 12 秒后版本及鉴权接口可访问。原脚本将首次访问判为失败，保留原始记录。验收时将启动期短暂显示该等待页视为正常，业务接口及就绪后的 503 仍按异常处理。就绪后独立浏览器重新进入，原账号登录、旧会话、新建改名、刷新、历史、模型页和预览凭证均通过，375 次资源成功响应，未观察到 HTTP 错误或同源取消。入口为 `index-DVnt5W32.js`，PawApps 清理依次观察到 204、`requestfinished` 和页面导航。这次升级后检查未见静态资源 403。后续独立复测在另一个脚本上复现，详见下节。保留 `vm/logs/src-upgrade.log` 和 `vm/logs/src-after.log`，未放宽浏览器失败判定。
- 交付包在另一独立副本全新安装，安装向导和控制台都显示腾讯云，实际安装请求的 `mirror` 为 `https://mirrors.cloud.tencent.com/pypi/simple`。未改源即装好推荐内核 `2.3.1`，精确版本与受理序号一致，注册、登录、会话、改名、历史、模型、预览验证通过，PawApps 204 后观察到 `requestfinished`，无同源请求失败。随后手动依次改选 PyPI 官方源、阿里云和腾讯云，分别刷新读回成功。证据位于 `vm/logs/ins-*.log`、`vm/screenshots/ins-default-fresh-wizard.png` 和 `vm/screenshots/ins-default-fresh-source.png`。
- 在 `final-signed/` 对照轮，升级后立即打开 Web 同样命中 503 等待页，就绪后旧版账号、会话和模型页通过。新装默认腾讯云并成功部署 2.3.1。证据位于 `vm/logs/fin-*.log` 和 `vm/logs/new-install.log`。本轮测试副本均已关闭。未覆盖托管 CI、生产硬件与手机、外层 HTTPS、在线推理、语音和长稳。

### 1.8.0 静态脚本偶发 403 排查（2026-12-17，首次拒绝来源待确认）

在 fnOS 1.2.1202 的独立副本、内核 2.3.1、Chromium 141 中，交付签名包也出现了脚本 403。两次都在登录后刷新时导致模块加载异常和编辑器就绪超时。升级验收通过，静态资源异常单独跟踪。以下诊断证据位于 `build/validation/theme403/logs/`，时间均为 UTC+8。

| 包和时间 | 脚本 | 飞牛 Nginx 记录 | 正常 Brotli 响应长度 |
|---|---|---|---:|
| `console-share-exp-20261216/split` 实验包，12 月 16 日 23:01:28 | `ThemeContext-CRvKESxM.js` | 403，177 字节，紧接着同路径 200，13 字节 | 3,231 字节 |
| `group180/release` 签名包，12 月 17 日 02:33:02 | `i18n-BH_pAcbD.js` | 403，177 字节，紧接着同路径 200，13 字节 | 91,347 字节 |

- **原始 403**。签名包的 PawApps 清理已收到 204 并完成。关闭缓存后，编辑器和静态请求就绪即刷新，第 14 次失败。浏览器收到 `Server: nginx`、`Content-Type: text/html`、`Content-Encoding: gzip`，随后中止脚本，未取到错误正文。同轮主题脚本 15 次均与包内哈希一致。见 `now-normal.json`、`now-platform.json`、`now-app.json`。旧记录见 `nginx.json`、`history.json` 及 `build/validation/console-share-exp-20261216/vm/logs/split-login-ready.json`。
- **后续诊断**。两个包的 Console 在模块失败后以 `credentials: "omit"` 复查资源并轮询版本。分别在浏览器本地中断一次主题脚本，两包的复查及随后三次版本查询均收到 HTTP 200 和 13 字节的 `invalid token`。签名包自然复现时，15 次版本查询也得到了相同正文。该结果不能证明脚本已恢复，亦无法证明首次请求因凭据失效被拒绝。见 `old-control-open.json`、`now-control-open.json`、`correlation.json`。早期 `old-control.json` 在登录后等会话超时，未触发断载。
- **定位范围**。两包 2.3.1、b2、b3 的入口、主题脚本及签名包出错的 i18n 脚本均核对了清单哈希和 gzip、Brotli 解压内容。两台副本的监督者日志没有 `[Gateway] forbidden:`，Rust 的 `/assets/` GET 不走业务接口会话预检，显式拒绝返回 JSON。内核日志未逐条记录 HTTP 请求。两次均优先排查飞牛外层，现有 Nginx 访问日志没有上游状态，不能仅凭响应头确定拒绝发生在哪一层。见 `packages.json`、`platform.json`、`now-platform.json`。
- **刷新对照**。旧包快速刷新 20 次都可见四条会话，记录了 PawApps 取消及其他在途请求取消。签名包开启浏览器响应采集后，无缓存快速刷新 20 次有 3 次 fetch 取消，默认缓存快速刷新 20 次有 14 次 fetch 取消，均未再见 403。无缓存且每次等待网络空闲再刷新，20 次全部通过，无请求失败、HTTP 错误或脚本异常。各组独立记录，保留原始失败。见 `old-normal.json`、`now-normal-cdp.json`、`now-normal-cached.json`、`now-normal-cdp-idle.json`。
- **新标签页对照**。签名包使用同一浏览器上下文，禁用缓存后首开和后续 20 次新标签页均可见原会话及编辑器。1,937 次静态响应未见 403，无同源请求失败。隔离策略阻止了 61 次外部请求，全网络检查仍为失败。见 `tabs.json`、`tabs-scope.json`。两个诊断副本均已关机。

下一次复现时需保留首次 403 的脱敏正文、请求关联编号及平台可提供的上游状态，区分外层拒绝和上游转发。浏览器的响应阶段采集已在 `build/validation/theme403/observe.cjs` 和 `tabs.cjs` 中准备好，启用后暂未重现 403。本节排查时未修改生产鉴权、重试逻辑或签名包。后续同源复查和响应内容校验已在本页 `recover180` 交付记录中单独验证。

## 1.8.0 PawApps 登录清理修复（已纳入本轮签名包）

- 根因是登录/注册保存新 Token 后未等待 PawApps Cookie 清理就整页跳转。`setAuthToken` 现返回序列化清理的 Promise，并读取完整响应体；登录和注册等待它结束后再导航，失败仍不阻断登录。修复位于 `patches/qwenpaw-2.3.1-base-path-source.patch`，SHA-256 为 `cdf55a96e829f43441c25233ddd12f2c79211833a1f484c86cb8253450c48647`，从正式 tag 回放与修复源一致。两个共享 Console 的 Beta 由现有组装规则取得对应资源。
- 证据位于 `build/validation/login-cleanup-20261216/`。响应流和导航两个新增用例均在旧实现上失败，修复后相关 17 项通过；完整 Console 724 个文件、9,559 项通过及 2 项既有预期失败，生产构建和四个变更文件的 ESLint/Prettier 通过。全量 ESLint 另有 241 个既存错误，未在本轮修改相关文件。
- 原版在受控延迟下先请求 `/os`，随后取消清理；修复版依次观察到 204、`requestfinished` 和 `/os` 请求，没有清理取消。后续 12 次刷新无 HTTP 错误或脚本异常；在途 `verify`、`preview-session` 等 API 可随刷新取消。四版静态/鉴权各 34 项、共享清单、载荷引用、preflight、严格 lint、差异空白及审计一致性检查通过。
- 单次 ThemeContext 403 在本轮及 `group180` 的首次加载加五次刷新中均未复现，响应来源和正文仍缺证据，未据此增加重试或改变鉴权。`group180/signed/` 早期对照包不包含此修复。`group180/tencent-signed/` 与 `group180/final-signed/` 均包含修复，实测见本轮记录。

## 1.8.0 Console 分组复用与签名对照包（2026-12-17）

以下为加入一次性换源和登录清理修复前的对照物料。

本轮目录为 `build/validation/group180/`。`2.3.0.post1` 继续使用本版 Console。`2.3.1b2` 与 `2.3.1b3` 使用 `2.3.1` 的静态资源和兼容旧版子路径变量的入口。每版沿用自身后端、依赖锁和迁移校验值，推荐版本仍为 `2.3.1`。`scripts/shipping_patch.py --stage` 组装最终清单，审计报告和包审计均按组装结果核对。两个 Beta 的原始适配保留作校验输入。

| 物料（相对本轮目录） | 字节 | SHA-256 |
|---|---:|---|
| `signed/qwenpaw-1.8.0-x86.fpk` | 40,177,438 | `9bedb7d318a14072a76fb1177508c2952e2cbb465960c9c28a1da6138739972a` |
| `out/qwenpaw-1.8.0-x86-debug.fpk` | 40,069,011 | `373568ae6972bb01bd9349c6cc827c5d2fe888bb49f155f087514270a4be6a66` |

- 相比下方 `signed-lifecycle` 签名包减少 20,904,087 字节（34.22%）。fnpack 1.3.4 本机签名，构建内审计与独立包审计均通过 RSA-SHA256 验签，证书摘要与本机一致。两包的 19 个外层运行文件和 1,424 个应用文件逐项核对，内容与文件权限一致。两份监督者的 SHA-256 均为 `a3e9ed141245b1e0355bbdb20639beba19f4c5ba987184cec5e83c17e2f9f5d1`。两包各自的 `app.tgz` 校验值正确，manifest 其余内容相同。签名包保留 fnpack 生成的目录与 `app.tgz` 权限 0700，调试包对应为 0755 和 0644。详见 `logs/compare-signed.log` 和 `logs/audit-signed.log`。
- 升级起点均为应用中心手动安装的 `build/candidates/1.7.3-signed/qwenpaw-1.7.3-x86.fpk`，SHA-256 为 `4d73a9349a44012c1469ace49373dd4390ec652e851bf6c1f2f3245abbd9ecd8`。新签名包的清单覆盖旧包 post1 的 1,165 个文件和两个 Beta 各 955 个文件的摘要。商店分发的 1.7.3 无法由本地包直接覆盖，历史记录见下文。升级验收采用手动安装原签名包的路径。
- 调试包在 fnOS 1.2.1202 独立虚拟机上完成手动升级。向导点「下一步」后已开始更新，自动化多等了一个确认按钮而超时，未重复提交。重新打开后管理首页摘要正确，内核保持 `2.3.0.post1`，无需补装。后续依次手动切换 `2.3.1b2`、`2.3.1b3`、`2.3.1`，按同一监督者实例和序号 1、2、3 确认每次任务 `done` 并读回精确版本。四版完成账号、旧会话、创建和改名、历史、刷新、模型设置与预览凭证检查。见 `vm/logs/raw-*.log`。
- `2.3.1` 新浏览器登录及连续五次刷新均读回五条会话，编辑器正常，主题脚本六次均返回 200 和 JavaScript 类型。此前实验的单次 403 没有复现，原因未确定。首次登录的 PawApps 请求返回 204 后，Chromium 141 仍记录 `net::ERR_ABORTED`，严格浏览器检查因此失败。页面内 `fetch` 观察结果为 `204` 和 `ok=true`，独立回环对照也复现了事件差异。保留 `vm/logs/refresh.log`、`vm/screenshots/raw-refresh-five.png` 和 `vm/no-content.cjs`，未放宽失败判定。

- 签名对照包在独立副本中从手动安装的 1.7.3 升级。旧版使用阿里云部署 b3 首次超时，换腾讯云后成功。升级后仍为 `2.3.1b3`，入口从 `index-B4efIuja.js` 变为 `index-B54Aoyha.js`。原账号、旧会话、创建改名、刷新、模型和预览通过，首登清理取消仍触发严格失败。桌面选择器新建的中文目录刷新后在两侧各有一条记录。窄屏移除再绑定的截图显示成功，但脚本等待额外的检查请求超时，未完成最后一次接口核对。详见 `vm/logs/signed-*.log`、`vm/logs/picker-create.log`。
- `tencent-signed/` 过渡包验证了阿里云迁移、刷新与整机重启保留清华源。启动后立即打开 Web 首次命中 Gateway 的 503 等待页，版本与鉴权接口就绪后，独立浏览器验证登录和旧会话通过。整机重启时，桌面可用后立即打开控制台一度返回 Not Found。应用路由恢复后读回清华源和原目录绑定。相关证据位于 `vm/logs/tx-*.log`。保留首次失败记录。

## 1.8.0 虚拟 fnOS 生命周期验证（2026-12-16）

- 本轮物料为 `build/validation/fnos-vm.p8JOF6xx/artifacts/fpk/qwenpaw-1.8.0-x86-debug.fpk`，60,952,664 字节，SHA-256 为 `23f6af8ef7f3f354f340cbfbef5e0c0ac9148d422c5e928450d7c10c72efd637`。当前工作树以 `FPK_MODE=debug` 构建，构建内审计及独立 `audit-fpk.sh` 均通过；两份包内监督者 SHA-256 均为 `ec8b1e1c1e570513fbb3f45ea14e097412e9df12ce75e3ecd59a1d743bac7121`。本包未签名。
- 新建 QEMU/KVM 虚拟机，2 vCPU、4 GiB 内存、80 GB 系统盘及 40 GB 数据盘，Btrfs Basic。官方 fnOS 1.2.1202 ISO 按下载页 MD5 校验通过。虚拟机使用用户态 NAT 和宿主机回环转发，不连接真实 NAS 应用或用户数据。`clean-base` 与 `fpk-test-complete` 快照均已保留，最终虚拟机处于停止状态。
- 真实应用中心安装 1.7.3 签名包及 Node.js 24.22.3、Python 3.12.4，随后通过 Gateway UI 实装 2.3.0.post1。创建原生账号和聊天哨兵后，经正式手动更新界面升级到本轮 1.8.0，应用中心、manifest 和两份程序摘要一致，原内核版本、账号、聊天、Gateway 和独立入口鉴权均保留。
- 应用中心停止/启动及整机重启均恢复 `running` 和实际服务。带安装前备份升级至 2.3.1，精确 HTTP 版本与聊天读回通过；私有备份为应用用户所有的 0600 文件。环境自检识别受管 Python/pip/uv 与飞牛 Node.js，授权目录查询返回 200，内核进程的 `TRIM_*` 和 `wizard_*` 变量均为 0。独立入口匿名业务 API 返回 401，原生登录与 Bearer 校验通过。
- 保留数据卸载后 target 和运行环境清理，配置、版本钉、缓存、日志及备份保留；重装 1.8.0 按原版本钉恢复 2.3.1 和聊天。受支持回退链为保留数据卸载 1.8.0、安装兼容该内核的 1.7.4 签名包、验证数据，再经正式更新界面升回 1.8.0，全部通过。
- 完整删除使用 `wizard_keep_data=remove`，应用文件内容清除，飞牛仅保留空目录占位，无残留进程，依赖套件与范围外哨兵保留。随后全新安装 1.8.0 和 2.3.1，并创建全新的原生账号与聊天数据，最终状态为 `running`。
- 阿里云低速下载阶段执行过一次应用中心停止/启动，首装恢复为未安装、空闲、`recovery_required=false` 且无 staging 遗留；换用腾讯云后安装成功。`appcenter-cli install-fpk` 对已有应用只返回已安装，未记作升级；正式升级均使用应用中心更新任务。
- 证据、截图、ISO、FPK 与虚拟机磁盘位于 `build/validation/fnos-vm.p8JOF6xx/`。本轮是虚拟 fnOS 的真实应用中心生命周期验证，不代替新包签名、真实硬件、手机 App、外层 HTTPS、在线模型、语音或长稳验收。

## 1.8.0 架构调整与飞牛平台核对

- 进程发现与启停分开加锁，成功的空结果最多复用 2 秒。启停或端口改变后丢弃旧扫描，发现失败保留进程身份。鉴权展示缓存封装代次、等待和失效，同值保存不再丢掉有效探测。公网转发继续实时检查。
- 测试工具由 `api/mod.rs` 归并到 `api/test_support.rs`，保留端口预留与清理逻辑。安装前备份显式设置并核验 0600，权限设置失败也清理本次临时文件。
- [飞牛更新日志](https://developer.fnnas.com/docs/update-log/)确认 fnpack 1.3.4、fnOS 1.2.1200 的多端口及向导变量和 `TRIM_SYS_TIMEZONE`，飞牛 App 1.36.0 起可配置 `feature.app`。本版沿用统一网关双入口，未新增移动容器配置。依据 [Manifest 端口规则](https://developer.fnnas.com/docs/core-concepts/manifest/)保留 `checkport=false`，不声明固定 `service_port`，避免平台预检阻断自动避让。
- [用户向导字段表](https://developer.fnnas.com/docs/core-concepts/wizard/)仍未列出 `file`。既有本机语法证据见下节。[环境变量](https://developer.fnnas.com/docs/core-concepts/environment-variables/)明确区分 `TRIM_DATA_SHARE_PATHS` 和 `TRIM_DATA_ACCESSIBLE_PATHS`。安装回调、初始化和控制台复查按两类范围核验，缺失共享根时仍回退到应用数据目录的父目录。选择动作本身不授予权限。真机反馈只确认选择文件夹后触发范围错误，具体回传格式、授权范围和 ACL 仍待复测。

### 1.8.0 安装和升级后的首次目录授权（历史签名包 signed-lifecycle）

- 交付 `build/validation/release-1.8.0-signed-lifecycle/qwenpaw-1.8.0-x86.fpk`，61,081,525 字节，SHA-256 为 `52ada1c16d9fb1c6ff731ee8d5e63fd3bbcdef77b747812329a24529cc0a73b4`。fnpack 1.3.4，本机签名、构建内审计、独立 RSA-SHA256 验签和摘要校验通过。与 `signed-grants-final` 对照，2,177 个普通文件路径与权限一致，变更限于 `manifest`、授权回调页、首页和两种压缩副本、两份监督者。两份监督者 SHA-256 均为 `6b3f67183af7c99cba64b8f3575a621da7fb1ee1585f83671695ce75d9b9e10a`。
- fnOS 1.2.1202 独立覆盖盘复现旧 `signed-grants-final` 的问题。飞牛应用设置已有读写授权，控制台目录接口外层 HTTP 200，但两个飞牛查询都返回 HTTP 401，选择器报 1003103。等任务结束，在飞牛应用中心停用再启用 QwenPaw，查询、手动绑定和重载恢复。应用中心拒绝同号直接覆盖。仅改安装交接的 `signed-start` 验证了重装，但从 1.7.4 正式更新仍复现 401，不作交付。
- 修复安装和升级回调提前启动的管理服务沿用到正式运行的问题。完成原有事务后按实例身份停止临时服务，由飞牛正式启动。保留数据重装时在正常自启动前复查向导选择，空外壳延至首次部署。遵循[飞牛调用方式](https://developer.fnnas.com/api/calling/)，未读取或留存平台鉴权值做对比，不能据此推断平台内部凭据变更细节。
- 最终包实测从 1.7.4 签名包经应用中心更新至 1.8.0，内核保持 2.3.1，两个原工作区记录保留。首次授权查询无错误，系统选择器选取「蜡笔小新」后实时列表读回对应路径。随后保留数据重装，在向导选择「终版向导」，自动启动后工作区已有三项。移除新增绑定后可从「飞牛已授权，尚未绑定」直接绑定，选择器重选无重复，重载后仍有三项。两条路径均未手动停启。保留工作区记录不代表飞牛在卸载后保留了所有旧授权。
- 最终签名包目录内的 `verify-wizard.log`、`verify-grants.log`、`mobile-signed-smoke.log`、`web-signed-smoke.log`、`paired-signed.log` 共 43 项通过，授权接口与工作区联测使用测试替身。另有升级筛选 44 项，首次 43 项通过，1 项受隔离目录的 Unix Socket 路径长度限制，使用隔离挂载内的短目录重跑原用例通过，见 `callback-upgrades.log` 和 `upgrade-short-root.log`。前端 342 项无跳过，类型检查通过。相关 Rust 59 项含补齐进程条件后单独通过的 1 项，升级调整后复测受影响的 37 项，格式和严格 Clippy 通过。源码测试日志在 `build/validation/grants.TkQJ1Yf7/handoff/`。

- 从 `clean-base` 单独导出新副本后，经应用中心安装依赖及最终签名包，安装向导选择「我的文件 / 蜡笔小新」，以默认腾讯云镜像实际部署 2.3.1。首次打开「授权与备份」已绑定 `/vol1/1000/蜡笔小新`，实时查询返回同一路径且 `issues=[]`。系统选择器重选、重载后仍只有一项。三种路径的 Gateway 首页摘要均与包内首页一致。
- 证据在 `build/validation/fpk-vm.AeMP8XoF/`，包括 `baseline-174.png`、`final-upgrade.png`、`final-picker-upgrade.png`、`final-retained.png`、`final-reload.png`、`clean-wizard.png`、`clean-autobind.png` 和 `clean-reload.png`。`logs/final-*.txt` 和 `logs/clean-*.txt` 是界面读回与最近三次授权响应，跨版本切换时以末项为准。测试浏览器与两台副本均已关闭，仅清理本次创建的临时测试盘，原虚拟机与快照未变更。上述自动化实测在虚拟 fnOS 桌面完成，未覆盖托管 CI、外层 HTTPS、在线模型、语音及长期稳定性。未送审或发布。
- 2026-12-16 用户在飞牛手机 App 反馈，重装最新包后已能正确显示授权目录。截图中「授权与备份」列出 4 个已绑定目录，包含此前缺失的「蜡笔小新」，并显示「目录已绑定到工作区」。本次确认重装后的目录显示与绑定结果，未区分向导自动绑定和手动绑定，也未验证手机端直接升级。

### 1.7.3 商店渠道的历史记录（不列入 1.8.0 验收）

- 2026-12-16 在 fnOS 1.2.1202 的 `clean-base` 独立副本中，从应用中心安装开发者 yao2020 的正式 1.7.3，默认阿里云源部署内核 `2.3.0.post1`。应用中心详情仅显示已安装 1.7.3，没有可用的更新入口。
- 旧版从控制台选择个人目录「蜡笔小新」返回 `access_denied`。通过飞牛「应用设置 → 可访问文件」显式添加该目录读写权限后再次选择，仍返回 `access_denied`。
- 对现有商店安装使用本地最终签名包 `build/validation/release-1.8.0-signed-lifecycle/qwenpaw-1.8.0-x86.fpk`（SHA-256 `52ada1c16d9fb1c6ff731ee8d5e63fd3bbcdef77b747812329a24529cc0a73b4`）执行应用中心手动安装时，平台提示「请先卸载应用中心版本的 QwenPaw 后再进行手动安装」。保留了原商店安装。此次未进行商店渠道升级，后续按手动原地升级结果验收。
- 隔离测试虚拟机已正常关机，原始虚拟机与快照未变。截图、交互读回和包摘要保存在 `build/validation/store173.lR0eD55I/`，主要证据为 `installed-173.png`、`installed-update-entry.png`、`before-picker.png`、`before-granted.png`、`upload-state.png`、`store-search-qwenpaw.png` 与 `logs/flow-22.txt`、`logs/flow-28.txt`、`logs/flow-35.txt`。

### 1.8.0 个人授权查询与启动目录记录（历史签名包，保留对照）

- `build/validation/release-1.8.0-signed-grants-final/qwenpaw-1.8.0-x86.fpk` 共 61,078,503 字节，SHA-256 为 `b93403fc71549e663cfff7f28a556a672e3d48539dfa88cd7bbae1ab118bab85`。沿用原签名证书和 fnpack 1.3.4。构建和独立审计均通过 RSA-SHA256 验签及摘要校验。与下方 `signed-bind` 对照，2,177 个普通文件路径和权限一致，内容变更限于两份监督者、`manifest`、控制台首页和两种压缩副本、授权回调页。两份监督者 SHA-256 均为 `662a80fb96553db1634d40b7701148dd044fb615ea5cef17599aa018dd4ff219`。临时 `signed-grants` 仅用于文案校对，`signed-grants-final` 已由上面的 `signed-lifecycle` 取代。
- 旧包在本机接口持续 503 时无法列出启动时已授权的目录，隔离复现见 `build/validation/grants.TkQJ1Yf7/paired-old.log`。新包在已验证的管理员网关下同时查询共享授权及当前用户授权。共享查询失败时单独显示仍可读写的启动记录，临时故障时经明确确认再复查。成功的空列表优先，明确拒绝时不从启动记录写入。[飞牛 1003103](https://developer.fnnas.com/api/error-codes/) 表示应用权限校验失败。选择器失败不自动重试，页面保留旧绑定。真实设备上查询失败和选择器报错是否同因仍待验证。
- `build/validation/grants.TkQJ1Yf7/` 留有构建输入摘要和测试日志。定向 Rust 159 项中首次 157 项通过，另外两项按隔离短路径和网关身份要求分别复测通过。另在源码副本验证 Gateway 传入当前用户 UID、共享为空而个人目录可见。严格前端 341 项通过，无跳过。类型、格式、严格 Clippy、预检、严格 lint 和审计清单检查通过。包含工作树中已有的 Python 环境隔离调整，字节一致的监督者通过本机虚拟环境契约测试，详见 `build/validation/release-1.8.0-signed-grants/venv-contract.log`。
- 最终包隔离验证共 41 项，覆盖安装向导 9 项、模拟授权及保留配置 4 项、双语页面 14 项、包内页面与监督者联测 14 项。证据在最终签名包目录的 `verify-wizard.log`、`verify-grants.log`、`mobile-signed-smoke.log`、`web-signed-smoke.log`、`paired-signed.log`。飞牛授权和工作区接口使用测试替身。未在真实 NAS 或手机 App 验收本签名包，未送审或发布。

### 1.8.0 已授权目录绑定复查（历史签名包，保留对照）

- `build/validation/release-1.8.0-signed-bind/qwenpaw-1.8.0-x86.fpk` 共 61,064,961 字节，SHA-256 为 `0102780688ef020e371477f6105ae5e48c5da6bbfc62f4f0a518117e85c2891c`。沿用原证书和 fnpack 1.3.4。独立审计、RSA-SHA256 验签和摘要检查通过。与下方 `signed-folders` 包相比，2,177 个普通文件的路径和权限一致，变化限于两份监督者、`manifest`、控制台首页与两种压缩副本。包内监督者 SHA-256 为 `c0c6e056cae262d9fc3ba0659565fa94f5fea2457a6d6d66ab4ffe0c4aeb7349`。
- 真机截图确认上一包能列出未绑定目录，点击绑定后在保存前的 `/authorized-dirs/check` 收到范围错误。在隔离环境中让授权查询第二次返回 503，或模拟转发的路径内容发生变化，旧包均出现同样的提示。真实设备的触发原因仍未确认。新包在点击时复查同一份可读写目录列表，精确匹配后才合并写回。查询短暂故障限再读一次，明确撤权和拒绝不重试，有实时授权接口时查询失败不采用旧快照。无平台令牌时仍支持环境授权路径。保留腾讯云默认源和原有配置。
- `build/validation/bind.7A0w151l/` 留有旧包对照及源码验证记录。定向 Rust 36 项、严格前端 337 项通过。类型检查、Rust 格式、严格 Clippy、预检、严格 lint 和审计清单检查通过。签名包隔离验证包括 9 项安装向导、4 项模拟本机授权、14 项中英文页面及 9 项包内页面与监督者联测。联测使用实际管理接口和临时文件夹，飞牛服务和工作区接口由测试程序模拟。覆盖保留两项后追加第三项并重新加载、短暂或持续 503、撤权、只读、拒绝、空格差异和环境授权。证据见签名目录的 `paired-signed.log`、`verify-wizard.log`、`verify-grants.log`、`mobile-signed-smoke.log` 与 `web-signed-smoke.log`。尚未在真实 fnOS 设备上复测本包，未送审或发布。

### 1.8.0 飞牛授权目录与腾讯源（历史签名包，保留对照）

- `build/validation/release-1.8.0-signed-folders/qwenpaw-1.8.0-x86.fpk` 共 61,064,482 字节，SHA-256 为 `1ee6c71eab129842b6d6b9fd2ce795ba09fe3e493a07e265797c63cd6a669e98`。沿用原证书和官方 Linux amd64 fnpack 1.3.4，独立审计、RSA-SHA256 验签和摘要检查通过。展开后 2,177 个普通文件路径和权限不变，变化限于两份监督者、`manifest`、安装和升级向导、控制台首页及两种压缩副本。见同目录 `build-signed.log`、`audit-signed.log` 和 `compare-signed.log`。
- 真机反馈确认安装向导所选文件夹出现在飞牛「可访问文件」中，获读写权限，控制台仍显示两个原有工作目录。上版仅显示内核绑定列表，回调时授权尚未就绪会丢弃选择。截图未提供向导值编码和授权生效时间。现保留可解析的外部目录选择，在初始化时按[飞牛共享授权查询](https://developer.fnnas.com/api/authorization/shared-access/)及实际权限复查。未取得实时列表时可用平台授权变量。控制台可直接绑定已授权的可读写目录。升级不会猜测旧选择，不批量导入或自动重新绑定。新安装默认腾讯云，已有源沿用。
- `build/validation/sync.icyFJzKe/` 保留源码验证记录。定向 Rust 39 项、严格前端 337 项通过。类型检查、Rust 格式、全目标严格 Clippy、预检、严格 lint 和清单检查通过。包内监督者 SHA-256 为 `807ee7e3f16262ac636bee6bdb4e32b06bee751352fa33e720eeffec75b7d2c1`。隔离回调 9 项、模拟本机飞牛接口 4 项、360 px Chromium 包内中英文页面 14 项通过。涵盖授权和权限延后生效、撤权、已保存源和旧目录保留、默认镜像落盘、直接绑定、拒绝、取消和 503。见 `verify-wizard.log`、`verify-grants.log`、`mobile-signed-smoke.log` 和 `web-signed-smoke.log`。未在真实飞牛 App、NAS 或腾讯云镜像上完成验收，未送审或发布。

### 1.8.0 安装向导修正版（历史签名包，保留对照）

- `build/validation/release-1.8.0-signed-wizardfix/qwenpaw-1.8.0-x86.fpk` 共 61,042,279 字节，SHA-256 为 `c741395f6a90416fc7c9dee19c3f6e01f50974dc25ee61f5d4e8c0816e565838`。与上版同名，按目录和摘要区分。官方 Linux amd64 fnpack 1.3.4 签名，独立审计、RSA-SHA256 验签及摘要检查通过。证书与上版一致。展开后 2,177 个普通文件的路径与权限不变，仅两份监督者、`manifest`、`wizard/install`、控制台首页及两种压缩副本有变化。详见 `build-signed.log`、`audit-signed.log`、`compare-signed.log`。
- 在上版宿主授权包的回调中复现「目录不在允许的数据共享范围」。传入有效用户授权根和不传时均返回 1。1.8.0 本次修订新增 `TRIM_DATA_ACCESSIBLE_PATHS` 作为管理服务接收的第七项平台变量，内核仍不继承。未通过范围或读写检查的可选目录不绑定，清除旧暂存并记录提示，应用继续安装。控制台「授权与备份」说明如何补授权。保留此前 503 及宿主授权修复。
- `build/validation/wizard.sLyj9UsB` 下保留本轮源码测试证据。定向 Rust 11 项、普通 release 平台回调 16 项和严格前端 335 项通过。首次只读场景所在卷在 0550 下仍允许实际写入，已增加前置检查，并用独立用户、PID、挂载及网络命名空间和满足容量预检的临时卷验证。Rust 格式、全目标严格 Clippy、前端类型检查、预检、严格 lint、审计清单和差异空白检查通过。
- 从本包提取未改写的 `cmd/install_callback` 和监督者（SHA-256 为 `ef02b4b05853e0199b8b7dcb872460a24d11def6022ec877ac678391f4ddd568`）。隔离环境搭配测试运行时，向导 8 项均通过，覆盖已授权、越界、授权缺失、只读、部署前撤权、合并旧配置、首次部署和升级保留选择。包内首页在 360 px Chromium 模拟手机 SDK、Web 和中英文提示 12 项通过。见 `verify-wizard.log`、`mobile-signed-smoke.log` 和 `web-signed-smoke.log`。未在真机安装本包，未送审或发布。

### 1.8.0 宿主授权修正版（历史签名包，保留对照）

- 宿主授权修正版 `build/validation/release-1.8.0-signed-hostauth/qwenpaw-1.8.0-x86.fpk` 共 61,039,240 字节，SHA-256 为 `16eb1ce181c9325bf1131e5cceb902d0026343d485508b6a5cb9144c2b5502cd`。基于 `2692c0d` 和本地未提交修改，保留此前目录 503 修正，增加飞牛 App 和桌面 SDK 直接授权。与前一包同版本同文件名，按目录和摘要区分。
- 官方 Linux amd64 fnpack 1.3.4 签名，包内审计、独立审计及 RSA-SHA256 验签通过，证书 DER SHA-256 为 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838`，与本机证书、前一包一致。见 `build-signed.log`、`audit-signed.log` 和 `compare-signed.log`。对比目录修正版，排除签名元数据并展开 `app.tgz` 后 2,177 个普通文件的路径和权限一致，仅 `manifest`、管理台首页及两种压缩副本、`auth-callback.html` 有变化。
- 使用包内首页在 360 px Chromium 模拟移动端 SDK 和 Web 接口。中英文选择、重新授权、拒绝和空结果 6 项通过，另有中英文未安装、停止和空 503 共 6 项通过。见 `mobile-signed-smoke.log` 和 `web-signed-smoke.log`。当前修正版未在真实 App、fnOS 或 Gateway 验收，未送审或发布。

### 1.8.0 目录修正版（前一签名包，保留对照）

- 目录修正版 `build/validation/release-1.8.0-signed-dirfix/qwenpaw-1.8.0-x86.fpk` 共 61,039,034 字节，SHA-256 为 `4566e28b5c0f0fff69c26058be3ad9ea163a73245ebeb6f75c3e204275d02d6a`。基于 `2692c0d` 和本地未提交修改，含下文目录绑定 503 修正与中英文提示。文件名与前一包相同，按目录和摘要区分。使用官方 Linux amd64 fnpack 1.3.4，保留原始签名包、`.sha256` 和 `.fnpack.json`。
- 构建内审计及独立签名包审计均通过。RSA-SHA256 验签通过，证书 DER SHA-256 为 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838`，与本机证书和前一签名包一致。见同目录 `build-signed.log` 和 `audit-signed.log`。
- 与前一签名包逐项对比，展开 `app.tgz` 并排除签名元数据后，2,177 个普通文件的路径和权限一致。仅 `manifest` 更新说明及归档校验值、管理台 `index.html` 及其 gzip 和 Brotli 副本变化。两份监督者、四版补丁、向导和桌面入口均未改变。见 `compare-signed.log`。
- 直接使用新包解出的管理台首页，在 360 px Chromium 中模拟接口，中文和英文的未安装、已停止、运行时选目录遇空 503 共 6 项通过。前两种状态未请求目录接口，第三种刷新后只读取列表。见 `web-signed-smoke.log`。未在真实 fnOS、手机或 Gateway 上验收，未送审或发布。

### 1.8.0 文案修正版（历史签名包，保留对照）

- `build/validation/release-1.8.0-signed-copyfix/qwenpaw-1.8.0-x86.fpk` 共 61,035,126 字节，SHA-256 为 `69299ab80ea9c0a45ce517ff7e6e4d5c8acd6502f044ddf2c8fbe6c455d7ccd8`。基于 `2692c0d` 及本地未提交修改，使用官方 Linux amd64 fnpack 1.3.4，保留签名后原始字节。同目录的 `.sha256` 和 `.fnpack.json` 已核对。
- 构建内审计和独立 `FPK_MODE=signed` 审计均通过。RSA-SHA256 验签通过，证书 DER SHA-256 为 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838`，与本机指定证书和 1.7.4 签名包一致。已核对四版补丁、目录向导、桌面双入口及两份静态监督者。详见 `build-signed.log` 和 `audit-signed.log`。
- 对比下文环境修正版，分别核验 `app.tgz` 校验值，排除签名元数据并展开归档后，2,177 个普通文件路径和权限一致。仅 `manifest` 更新说明、管理台首页及其 gzip 和 Brotli 副本有变化。首页逐项比对后仅两条中英文 FAQ 有变化，明确两个 Beta 可手动选择，不推荐、不预选。两份监督者 SHA-256 均为 `4ea14ebf11616c8f4b74b0e2b2093b2190808cd4d4407ec52f5ff2148529c54f`。详见 `compare-signed.log`。
- 反代状态读取失败可重试，日志支持级别筛选，无日志和筛选结果为空时分别提示。修订后管理台严格测试 321 项通过，无跳过，使用 Playwright Chromium 1194 headless shell。类型检查、前端构建、版本同步检查、preflight、严格 lint、审计清单检查和差异空白检查通过。
- 下文的隔离回调、API 和安装回归使用环境修正版。此签名包未在真实 fnOS 应用中心安装、升级或卸载，未复测 Gateway 端到端、手机或外层 HTTPS。证书注销状态、账号和应用归属待平台联网核验。未送审或发布。

### 手机目录授权 access_denied 反馈

- 用户报告安装新版后，在飞牛 App 的「飞牛目录授权」页收到 `access_denied`。前一包的 `micro_app` 与 `trim.file.userAccess` 已声明。截图显示网页授权未完成，无法判定具体账号、目录或平台拒绝原因。它发生在所选目录提交至工作区之前。
- 对照飞牛[调用方式](https://developer.fnnas.com/api/calling/)与[用户个人授权](https://developer.fnnas.com/api/authorization/user-access/)，复现移动端 SDK 已就绪时旧页面仍打开网页授权。修订后移动端与就绪的桌面宿主调用 `pickUserFile` 和 `authorizeUserFile`。保留独立网页授权及无宿主的内嵌页兼容，拒绝后不自动重试。未增加权限范围。
- `build/validation/dir-auth.Pqr8MNG4/` 保留复现及回归记录。模拟 Flutter、桌面及网页回调，新增 5 项测试。完整前端测试 335 项通过、无跳过，类型检查、严格 lint 和清单检查通过。需真机记录 App 和 fnOS 版本、账号类型、新增或重新授权、是否出现选择器及错误码，无需提供私人路径。

### 目录绑定 503 反馈（已纳入 1.8.0 目录修正版）

- 反馈描述先安装内核失败，再授权目录并看到两条相同的非 JSON 503。缺少版本、下载源、安装错误和输出，无法归因首次安装失败。普通安装无需先授权个人目录。安装向导可选共享工作目录的校验与管理台绑定分开。
- 在 Chromium 中模拟工作区接口返回空 503，复现了重复报错。修订后，管理台在内核运行前提示下一步，不读取项目列表或打开目录选择器。运行中遇到无详情的 503 只提示一次。保存结果不明时引导刷新核对，保留上游给出的具体错误。内核变化后丢弃旧列表，恢复授权只处理页面加载时已存在且仍有效的回调，在提交前清除匹配项。
- `build/validation/dir503.66ULK5TZ/` 保留复现、复测、360 px 中英文截图及隔离构建。严格前端测试 330 项通过，零跳过。类型检查、隔离前端构建、审计清单、preflight 和严格 lint 通过。ShellCheck 下载超时后使用工作区缓存中与脚本锁定哈希一致的 0.10.0。源码验证完成后另行构建上方 1.8.0 目录修正版，前一签名包的 SHA-256 复核一致。

### 1.8.0 回调环境修正版（未签名对照包）

- 使用 `build/validation/release-1.8.0-envfix/qwenpaw-1.8.0-x86-debug.fpk`，共 60,921,562 字节，SHA256 为 `f2f6791e5552cfd4dc4297804ccfed3eacb09ec1494020b487d244b048c1406a`。同目录的 `.sha256` 和 `.fnpack.json` 已核对。版本仍为 1.8.0，使用官方 fnpack 1.3.4 无签名构建。下节初版仅留作对照。
- 用户反馈 1.7.2 升级到 1.7.3 后 Shell 中出现 `TRIM_APP_STATUS=UPGRADE` 等变量。本地在初版 1.8.0 模拟环境复现两条路径。普通安装测试继承宿主升级状态，误入升级预检。显式升级从回调经服务、模拟内核向 `/bin/sh` 传递了 13 项平台和向导变量。复现记录见 `build/validation/arch.KwWXC0IA/trim-before.log` 和 `upgrade-inherit-before.log`。无法据此归因既有父 Shell 或独立 SSH 会话。
- `child_process.rs` 按子进程用途限制环境继承，保留回调本身的升级与卸载判断。管理服务接收平台目录、授权范围和端口参数，本次新增 `TRIM_API_TOKEN` 仅用于本机授权查询，受管程序不继承 `TRIM_*`、`wizard_*`。已经运行的进程需重新启动才会获得新环境。平台回调和管理 API 测试使用独立环境，清理时用工作目录、venv、HOME 和测试目录识别内核，保留 PID、启动时间与可执行文件核验。
- 通过预检、严格 lint、构建内及独立 FPK 审计，核对版本、目录向导、双入口及控制台。包内 `cmd` 和 `app/bin` 两份监督者 SHA256 均为 `4ea14ebf11616c8f4b74b0e2b2093b2190808cd4d4407ec52f5ff2148529c54f`。搭配普通测试运行时 `51c5e7f776e72999ec30280dc47b2bacf8bf818a6e67709afffe68c93dcd26b7`，向宿主测试环境注入模拟升级状态、日志、向导和未知变量，在隔离 PID、网络及挂载下通过平台回调 83 项、管理 API 14 组。显式升级后服务保留 6 项，模拟内核及其真实子 Shell 各 0 项。记录见 `build/validation/envfix.HAm785Up/` 中的 `package-platform.log`、`package-api.log` 和 `package-inherit.log`。
- 本次 1.8.0 源码通过全目标严格 Clippy、主程序 511 项和测试运行时 15 项 Rust 测试。普通 release 监督者 `f513d76d5b57473792a7230dbfb622b87b6d86fccda07f06cf705ad81f84f6fc` 通过生命周期竞争（120 次并发 CLI 调用）和配置回调。独立 test-hooks 监督者 `d2b44189da247f4eb14c69bdad6693582f9ca03c36a6c74b236fef52e6d507e0` 通过 7 个 SIGKILL 事务恢复场景，仅用于测试。
- 包内监督者通过离线真实 venv 与 pip 回归。测试 wheel 的 init/app 和 uv 测试适配器在检测到平台或向导变量时会直接报错。另以真实 uv 验证 2.3.1、2.3.0.post1、2.3.1b2、2.3.1b3 四组锁定安装场景，每组覆盖两轮安装、缓存异常拒绝和环境恢复。日志为 `package-runtime-venv-contract.log` 和 `package-locked-install.log`。测试使用本地索引和测试载荷。
- 未操作真实 NAS 服务和用户数据，未进行真机升级、Gateway 浏览器端到端复测、签名或送审。初版记录中的浏览器测试限制仍适用。

### 1.8.0 初版交付物和验证范围（已由上节修正版取代）

- `build/validation/release-1.8.0/qwenpaw-1.8.0-x86-debug.fpk` 共 60,919,025 字节。SHA256 为 `3bdb9321ad541c39d4e88f08a0fecb1363ec189c7a9adfa32c386314d8d064ec`。同目录保留 `.sha256` 与 `.fnpack.json`。官方 Linux amd64 fnpack 1.3.4 的 SHA256 为 `f1c8579c161b4dea79cbe193343a32a52b238a77312c73ade7672880408a0269`。使用 `FPK_MODE=debug` 和 `--nosign`，仅供本地验证。
- `manifest`、README、Cargo 和锁文件版本一致。预检、严格 lint、生成清单、构建内审计、独立 `audit-fpk.sh` 和 SHA256 旁车回读均通过。核对包内目录控件、双入口、回调和控制台版本徽标，HTML 与构建输出逐字节相同。`cmd` 和 `app/bin` 中的监督者与 musl release 一致，SHA256 为 `99d5c256d35cd11089abf079b58d1e4a2ec7feac4b387ca5f51919af8c8fe75d`。
- 1.7.5 阶段通过 Rust fmt 和严格 Clippy。主程序同一测试文件分环境运行，普通 UID 离线容器 509 项、独立用户命名空间身份用例 2 项，合计 511 项。另有测试运行时 15 项。Web 类型检查、构建和严格测试 321 项通过，无跳过。浏览器用 Playwright Chromium 1194 headless shell。
- 1.8.0 取包内监督者配合 1.7.5 普通 release 测试运行时，后者 SHA256 为 `0b1b082a061dbbc9d8766ccf7e673e8d986b7875947e3d1fb75466589c2f7af1`。在隔离 PID、网络及挂载下以普通用户运行，临时文件系统上限为 9 GiB。管理 API 14 组和平台回调 83 项全部通过，包含首次部署、保留数据合并工作目录、启动前拒绝越界目录、配置恢复和进程清理。证据为 `complete-api.log` 和 `complete-platform.log`。这些回调使用模拟平台目录与测试运行时，未操作真实 NAS 服务。
- 对回环 `/status` 启用 JSON 校验，16 个并发客户端，每轮 200 次，间隔 1.2 秒，共 6 轮。内核运行和停止各 1,200 次，均为 HTTP 200，P50 / P95 / P99 各为 3 / 4 / 5 毫秒。该结果来自测试运行时，无旧版对照，不推算真机提升比例。
- 1.7.5 的 Chromium Gateway 端到端启动在切换测试目录属主时返回 `EINVAL`，单 UID 映射不支持测试所需的 UID 1000，未执行页面断言。WebKit 未运行。尚未进行本次 FPK 的真机安装、桌面及 App 验收、签名、送审或发布。构建与测试记录保留在 `build/validation/arch.KwWXC0IA/`。

## 1.7.5 安装向导工作目录

- `wizard/install` 新增 `wizard_project_dir`，使用 fnOS 1.2.1200 起支持的 `type=file`、`directory=true` 文件夹控件；留空不配置目录。官方向导文档尚未列出该控件，本机平台实现已确认语法。
- Rust 安装回调将共享范围内的真实可读写目录以 0600 暂存到 `install-project-dir`。首次内核部署初始化完成后，以及保留数据重装的初始化检查中，重新校验并合并默认 Agent 的 `project_dirs` 和旧 `project_dir`；保留已有目录、主目录顺序、标签和其他字段。成功落盘后清除暂存，失败则报告并保留待重试。
- 本版继续使用 2.3.1 正式基线和 PR #8719 头 `d2d01dfc656270eccb4cc4b84b0674698736d5fc`，不改动既有内核载荷。目录功能已纳入 1.8.0 签名包。

## 1.7.4 QwenPaw 2.3.1 正式版适配

- 正式基线为 GitHub `v2.3.1` 提交 `48ed7eb7d51e12642b46d2e293d85363af9b828b` 和 PyPI 官方 wheel，wheel SHA-256 为 `d48e85847e11d6d9e92140abd088f51ab771c49507f2586becc05c96b2363341`。上游 PR #8719 仍开放，最新头为 `d2d01dfc656270eccb4cc4b84b0674698736d5fc`；通过 Git 树合并叠加到正式 tag，仅使用正式 tag 与该 PR 头，不额外选取其他主线提交。
- 沿用经回放核验的 26 个 fnOS 前后端差异，合并后重新构建 Console、生成源码补丁与完整载荷。正式版与 Beta3 的 118 条依赖声明一致，沿用其依赖版本集合，仅更新 QwenPaw 自身版本及 wheel 摘要。
- `patches/verified-version` 切换为 `2.3.1`，`patches/retained-versions` 保留 `2.3.0.post1`、`2.3.1b2`、`2.3.1b3`。外壳升级保留内核版本钉；Beta 不推荐、不预选。最终源码补丁 SHA-256 为 `a3af23318f2fbcab5f7487296799468a59d12409d0d32f2bd5afff317e400195`，载荷清单含 967 个文件和 1,803 条删除记录，逐文件摘要及干净 tag 重放一致。
- 最新合并源码的 Node 22 Console 全量测试为 724 个文件、9,557 项通过及 2 项预期失败；PR 后端与 CLI 专项为 262 项通过、4 项既有条件跳过。四版静态与鉴权回归各 34 项，管理台 281 项通过。Rust 普通环境 496 项和测试运行时 15 项通过，root/固定端口两项在隔离用户及网络命名空间通过；格式、严格 Clippy、preflight、严格 lint、版本和文件审计通过。
- 未签名调试包为 `build/validation/compat-231/output-latest/qwenpaw-1.7.4-x86-debug.fpk`，60,880,955 字节，SHA-256 `b062ba43a1bbf3b54b3f17092f2bef337ab7ba7849c6c8af07a667d49cfb7539`。包内管理程序 SHA-256 为 `e00dc8845569ed951f82fb1c183975674965a95b4520241517dee0a1747899fc`，FPK 白名单、权限、压缩、四版载荷及 musl 静态链接审计通过。
- 使用上述包内程序和载荷在离线容器中实际安装 `2.3.1`，全部 967 个文件及 1,803 条删除记录核对通过；精确 HTTP 版本、Gateway 深链、独立端口匿名拒绝、管理员首次注册、原生登录、桌面绑定、聊天创建及绑定后重启通过。损坏 `index.html.gz` 后重装按预期失败，原环境、版本钉、账号与数据保留。平台回调 80 项和真实 venv 契约通过。
- 正式签名包为 `build/candidates/1.7.4-signed/qwenpaw-1.7.4-x86.fpk`，60,992,864 字节，SHA-256 `a70ef0f77cc7f3df7f47cafadfe6ca7b927f9ed5b8ed0eed5adacbf1ab6fe549`。使用 fnpack 1.3.4，RSA-SHA256 本地验签及 SHA-256 旁车通过；证书 DER SHA-256 为 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838`。排除签名元数据并展开 `app.tgz` 后，2,177 个应用文件的内容和权限与上述已验证调试包一致。
- 直接使用上述签名包内程序再次离线实装 `2.3.1`，精确版本、967 个文件、1,803 条删除记录、注册登录、桌面绑定、聊天、重启及损坏载荷回滚全部通过；记录位于 `build/validation/compat-231/tmp/real-fvjuw3cb/`。
- 本版已在本机完成签名和本地验签，未送审，尚未在真实 NAS、手机、外层 HTTPS 反代、在线模型或语音场景验收。上述容器和源码结果不代替对应真机门禁；平台对证书注销状态、账号和应用归属的联网校验另由真机确认。

## 1.7.3 正式签名包

- `build/candidates/1.7.3-signed/qwenpaw-1.7.3-x86.fpk`，48,493,809 字节，SHA-256 `4d73a9349a44012c1469ace49373dd4390ec652e851bf6c1f2f3245abbd9ecd8`。fnpack 1.3.4，基于 `a98e791` 的工作树，含下文所列三份未跟踪源码。格式、版本同步、preflight、严格 lint、整包审计、RSA-SHA256 验签和摘要校验通过。证书 DER SHA-256 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838` 与本机指定证书及 1.7.2 正式包一致。
- 对照含自检的调试包，分别核验归档校验值，排除签名元数据并展开 `app.tgz` 后，1,743 个文件的路径和权限一致，1,741 个内容一致。两份管理程序的 SHA-256 均为 `1fadfefc668442236b114c253bf5cbe1c8fbcfa1a27993eca3b160fdaf95f642`，与正式编译结果一致。Rust 二进制含 Cargo 依赖目录，使用同一源码快照和调试包原 Cargo 路径复编后，逐字节复现调试包程序。
- 直接使用签名包内程序，在离线容器中验证健康升级、相同补丁下的启动保护和 post1 补丁更新，三项通过。记录见 `build/validation/release173/logs/`。下文的两条低内存直升测试使用调试包。用户已确认 1.7.3 送审，以上摘要对应本地留存的签名包。

### 1.7.3 真机环境验证（用户反馈）

- QwenPaw 主进程、Shell 和 GitHub MCP 均继承 `PATH`，可直接调用 `node`、`npm` 和 `npx`，Node 调用 Python 成功。实测 Node.js 24.22.3、npm/npx 11.19.1、Python 3.12.4、Git 2.39.5、SSH 9.2p1。FFmpeg 和 uv 仅确认能解析路径。未找到 pnpm，按可选工具处理。
- Shell 的 `venv/bin` 重复一次，未影响使用。对照 `2.3.0.post1`，`agents/tools/shell.py` 调用 `utils/shell_normalization.py` 再次前置解释器目录。GitHub MCP 未继承 `LD_LIBRARY_PATH`，符合 `mcp 1.30.0` 在 Linux 上启动 stdio 子进程时的默认继承列表。未报告动态库加载错误。
- 反馈未提供实装包摘要或升级起点，仅记录环境注入的实际运行结果。

## 1.7.3 飞牛运行环境

- `init` 和 `app` 共用命令构造，子进程默认优先找到受管 Python 环境和飞牛 Node.js 24。自动识别已安装的 Git、Go、Rust、Java、PHP 套件，缺少时继续使用其余可用路径。系统多架构动态库目录排在套件库之前，避免系统命令改用 Python 套件内的 OpenSSL。没有新增后台任务、自动下载或全局配置。
- 1.7.2 包内程序在隔离回调里启动的普通 Shell 选中 `/usr/bin/python3`，`VIRTUAL_ENV` 为空。1.7.3 同一用例选中受管 venv。上游部分 Shell 已自行调整 Python 路径，主动重设环境的插件仍以各自规则为准。安装、探测、升级事务和内核版本钉沿用原逻辑。
- 初次实测发现 1.6.6 直升时，健康内核因补丁变化而重建环境也会记录“运行环境缺损”。新增回调断言在原程序上复现。现按已有检查结果分别记录“保留内核版本，更新适配补丁”和“运行环境缺损”，两类对照用例通过，未改动事务与重试次数。
- 部署版本卡片新增折叠的「本机环境」，仅展开或手动刷新才调用 `GET /kernel/environment`。通过包内程序测试，安装前约 0.51 秒，Python 和 pip 来自飞牛套件，安装后约 0.51 秒，Python、pip 和 uv 来自受管环境。两次均识别飞牛 Node.js 24。未授权、安装中、重复请求分别返回 401、409、429。短命令包装脚本通过 exec 更换程序时，超时回收前重新核验未回收子进程的启动时间、进程组、会话和可执行文件，已验证超时进程退出。
- 本地调试包 `build/candidates/1.7.3-debug/qwenpaw-1.7.3-x86-debug.fpk`，48,375,100 字节，SHA-256 `d42aa0bd1f25f3b7dbb708bf19d03f5ec8592e7cbed915e7c42cbc11b412a9cb`。基于 `a98e791` 工作树，含未提交的 `supervisor/src/storage.rs`、`supervisor/src/runtime/environment.rs` 和 `web/src/views/EnvironmentCheck.vue`。包内两份管理程序与 musl release 一致，SHA-256 `b8d9684050c68d44f7cc4c332c145b56235776297458e19035d0c8eed64a4042`。
- Rust 513 项，前端 281 项（含 Chromium 按需检测、请求失败和手机端重试），格式、严格 Clippy、前端类型检查、preflight、严格 lint、审计与整包摘要均通过。英文暗色桌面视图使用包内页面与实际自检响应回放验证。含自检的包复测健康升级回调，先前 78 项平台回调完整结果仅适用于增加自检前的包。

### 1.7.3 调试包隔离验证

本机离线 Docker，真实内核 `2.3.0.post1`，只读挂载飞牛 Python 3.12 和 Node.js 22、24。全新安装在 `init` 和 `app` 启动时通过测试专用的 `sitecustomize` 实际调用子命令。`python`、`python3`、`pip`、`uv` 均来自受管环境，Python 3.12.4 可加载 SSL 和 SQLite。`node`、`npm`、`npx` 均来自 Node.js 24.22.3 套件。其他可选套件仅验证模拟目录和测试命令。测试探针未进入调试包。

| 直升起点 | 安装与升级回调合计耗时 | 环境处理 | 新内核启动次数 |
|---|---|---|---|
| 1.6.6 | 29.68 秒 | 更新适配补丁，创建一次临时环境，pip、uv 各执行一次，切换后清理 | 1 |
| 1.6.8 | 7.68 秒 | 复用原环境，无临时环境，未执行 pip 或 uv | 1 |

升级阶段限 2 核、512 MiB、禁用交换空间。两组均从旧版运行状态开始，验证实际 HTTP 版本、Web 首页和入口脚本、用户数据哨兵、工具路径及停服结果。各额外执行两次升级回调，无重复启动、临时环境残留或 OOM。1.6.6 触及容器内存上限。记录见 `build/validation/173/logs/` 下的 `probe-checkenv`、`check166-upgrade` 和 `check168-upgrade`。未在应用中心执行真实升级，未覆盖整机负载或长期运行。

## 1.7.2 正式签名包

- `build/candidates/1.7.2-signed/qwenpaw-1.7.2-x86.fpk`，48,454,487 字节，SHA-256 `d832d3d2d1b98d21f0751a79767a7dfe5d77b13a40f6711ccd427482100034da`。使用 fnpack 1.3.4 和 `a98e791` 上的当前工作树，含未提交的 `supervisor/src/storage.rs`。已通过 preflight、严格 lint、格式检查、文件审计、RSA-SHA256 验签和整包摘要校验。证书 DER SHA-256 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838` 与本机证书一致。
- 对照 1.7.2-6，剔除签名元数据并展开 `app.tgz` 后，1,743 个文件的路径和权限一致。仅 manifest、管理台首页及其 gzip、Brotli 副本有差异。首页替换版本号后内容相同，两份预压缩文件解压验证一致。两份管理程序均与真机测试版逐字节相同，SHA-256 `7a83fdddc467fe6af5630b31d84e245bd255af2f36201ff01a21dff24ed2dc1c`。正式包内程序通过补丁相同、补丁变化两项回调回归，含重复升级和配置日志截短。未在真实 NAS 安装正式版，未送审。

### 正式包隔离直升验证

本机使用三个签名包解出的程序和入口，旧版分别核对历史 SHA-256。离线 Docker，2 核、512 MiB、禁用交换空间，Python 3.12.4、Node 24.22.3、实际内核 `2.3.0.post1`。下列时间只含新安装及升级回调。记录在 `build/validation/release172/logs/from166-upgrade` 和 `from168-upgrade`。

| 起点 | 回调耗时 | 环境处理 | 新内核服务启动次数 |
|---|---|---|---|
| 1.6.6 | 29.64 秒 | 补丁变化，建立 1 份临时环境，pip、uv 各执行 1 次，切换后完成清理 | 1 |
| 1.6.8 | 7.15 秒 | 补丁相同，复用原环境，未创建临时环境，未执行 pip 或 uv | 1 |

两组均从运行中的旧服务起步，经过向导、停服、保留卸载、新安装和升级，再执行 `main start/status` 并重复两次升级回调。实际 HTTP 版本、首页和入口脚本、补丁指纹、版本钉、数据哨兵及停服检查通过。重复回调未重启服务，均无临时环境残留。1.6.6 路径触及容器内存上限，两组 `oom` 和 `oom_kill` 计数均为 0。此结果不覆盖应用中心的调度与整机负载。

### 判断升级是否正常

- 旧服务应先退出。新服务启动期间会有短时版本检查进程。补丁相同且环境完整时可复用原环境，补丁变化时按原版本建立临时环境并切换。启动和安装期间写日志、临时占用空间属预期，重点核对实际版本就绪、旧进程退出、临时环境收尾，以及再次收到相同回调时是否复用就绪服务。
- `restart` 命令注册、限次记录或单行“运行环境缺损”均不足以判断重启循环。需要结合触发操作、进程身份、安装事务和实际服务响应。停服报错即使没有阻断升级也应单独保留。无新操作却反复退出再拉起、无法就绪、临时副本持续堆积或日志失控增长应按异常调查。

## 1.7.2-6 配置与升级回调日志

- 真机测试用签名包 `build/candidates/1.7.2-6-signed/qwenpaw-1.7.2-6-x86.fpk`，48,454,693 字节，SHA-256 `62a90becd210517723f8d32eeadd2670c73481faee19b6a7a1c9f9949226a243`。RSA-SHA256 验签、文件审计、本机证书指纹比对与整包摘要校验通过。包内两份监督者与 musl 构建结果一致，SHA-256 `7a83fdddc467fe6af5630b31d84e245bd255af2f36201ff01a21dff24ed2dc1c`。用户已在本机升级，未送审。
- 1.7.2-5 安装回调向 10 MiB 和 12 MiB 的 `qwenpaw-config.log` 继续追加。1.7.2-6 每次尝试写入后复用运行日志逻辑，单文件超过 10 MiB 原地保留最近约 128 KiB，管理服务未启动时也生效。三次独立配置错误在跨过阈值后各保留 131,129 字节、原文件 inode、近期输出、退出码 1 及向导报错。平台临时错误文件和上游独立日志不由此逻辑截短。
- 签名包内监督者搭配普通测试运行时通过 78 项隔离回调，包含补丁相同及待更新两条路径。Rust 492 + 15 + 2、严格 Clippy、preflight、严格 lint 与版本检查通过。

### 2026-12-14 本机升级复核

两次升级后，已安装的 manifest、10 个 cmd 文件、管理程序和控制台首页均与上述签名包一致。内核 HTTP 版本均为 `2.3.1b3`，与保存的版本一致，首页和入口脚本均返回 200。表内耗时仅覆盖升级回调。当前终端未独立核验应用中心任务终态和桌面入口。

| 起始外壳版本及依据 | 升级回调 | 旧内核退出后记录的新服务 PID | 结果 |
|---|---|---|---|
| 1.6.6，用户明确确认 | 10:08:11–10:08:34，23 秒 | 2327587 | 升级完成，服务就绪 |
| 按测试顺序推定为 1.6.8，日志未记录旧版本，待确认 | 10:15:39–10:16:01，22 秒 | 2335574 | 升级完成，服务就绪 |

- 两轮旧内核停服时各有 3 条 `Failed to stop channel`，随后均记录进程退出。各轮旧进程退出至首次验收采样之间，均有 1 条新服务启动和 1 条就绪记录。`Registered … restart` 表示注册命令。普通自启记录来自 10:01:13 的另一轮升级，不能用于统计这两轮 Python 启动次数。两次自动安装记录分别为 10:08:14 和 10:15:42。
- 两个本地旧签名包均未携带 `2.3.1b3` 补丁，两轮回调均提示补丁待更新，最终环境的补丁指纹与新包一致。`platform.rs` 中补丁更新和缺损恢复共用 `RuntimePlan::Repair`，均写入“运行环境缺损”。单凭这行日志无法判定旧环境损坏。两轮真机均走补丁更新路径，补丁相同的复用路径由隔离回调验证。
- 10:18:35 与 10:26:03 两次采样中，管理进程和内核 PID 相同，配置、内核、管理、安装四个日志大小均未变化，未见 `.venv.*` 残留。配置日志仅 6,326 字节，截短由隔离回归验证。本机未复现原故障机报告的循环重启和约 100 GB 占用，增长来源及其与 OOM 的先后关系仍未确认。

## 1.7.2-5 升级与首次启动验收

- 2026-12-14 真机测试用签名包 `build/candidates/1.7.2-5-signed/qwenpaw-1.7.2-5-x86.fpk`，48,454,758 字节，SHA-256 `91e511db81277b5eb647f952c5b66c1d6ef9a4fb2e4ced22dba686cb5d92509a`。fnpack 1.3.4，来自 `a98e791` 上的当前工作树，含未提交的 `supervisor/src/storage.rs`。包审计、RSA-SHA256 验签和本机证书 DER 指纹 `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838` 核对通过。扣除签名元数据和归档校验值，1,743 项文件内容及权限与下述调试包一致。1.6.6、1.6.8 经应用中心直升此签名包均待平台验收，未送审。
- 本机只读核验发现已安装版本从 1.7.0 变为 1.7.2-5，本会话未执行此次安装。实际 manifest、10 个 cmd 入口、管理程序与控制台首页与签名包匹配。2026-12-14 02:32:11 至 02:32:15 记录升级开始及完成。内核 `2.3.1b3` 与版本钉一致，内核 HTTP 版本、首页与主 JS 均返回 200。进程已连续运行超过 6 分钟，自动启动记录 1 次，无临时环境残留。当前终端无应用中心 RPC 权限，`main status` 能识别管理服务，网关探测因调用用户与套接字属主不同返回 1，未验证桌面入口及应用中心任务终态。
- 使用三个签名包，本机容器隔离，2 核、512 MiB、无交换空间，Python 3.12.4、Node 24.22.3、内核 `2.3.0.post1`。1.6.6 样本旧启动遇 PID 复用，签名包向导清除失效登记后，从停机现场升级耗时 30.18 秒，副本恢复运行后升级耗时 28.20 秒。1.6.8 运行中升级耗时 6.66 秒。计时范围为新安装和升级回调。三组均通过 `main start/status`、两次重复升级、HTTP 版本、首页、主 JS、版本钉及数据哨兵检查。新管理进程、内核各启动一次，无 OOM 和临时环境残留。脱敏测试记录在 `build/validation/172i/logs/`。

- 本轮只验 1.6.6、1.6.8 直升，旧版 24 小时观测已按用户要求提前停止。两个旧包在模拟残留 PID 被复用时，直接停服均返回 1；先运行候选向导清理失效登记后均成功，保留该兼容处理。
- 1.7.2-4 注入无效初装日志级别后，补丁相同与变更的升级均在安装回调提前失败。1.7.2-5 识别适配升级后跳过初装设置及重复停服和权限处理，统一交给升级回调。撤回常驻磁盘轮询和低空间自动停服。保留安装、启动空间检查、启动限次与日志截短。
- `build/validation/172g/output/qwenpaw-1.7.2-5-x86-debug.fpk`，未签名，48,334,274 字节，SHA-256 `8c1c88b67a393652eff94f6d1a7c8b33511c81a02d548898f4c874d64776e5fb`。包内 cmd、bin 与 musl 构建产物一致，监督者 SHA-256 `75a5bc9d8e2e4eda611f610512f4e10c314d7f5ffcd944f5cdded1bdf565c24d`。Rust 492 + 15 + 2、严格 Clippy、preflight、严格 lint、包审计和 78 项平台回调通过。ShellCheck 下载超时后使用经项目钉住的 SHA-256 校验的本地 v0.10.0 补验。
- 离线容器、2 核、512 MiB、禁用交换空间、fnOS Python 3.12、真实内核 `2.3.0.post1`。运行中和已停机两种起点依次走新向导、旧停服与保留卸载、新安装与升级、`main start/status` 和两次重复升级。1.6.6 安装与升级回调共 32.66 / 32.41 秒，仅建一次临时环境；1.6.8 为 7.20 / 9.21 秒，复用原环境。四组新管理服务、内核均各启动一次，网关、实际 HTTP 版本、版本钉、共享数据哨兵检查通过，均无 OOM 或临时环境残留。待在专用 NAS 应用中心核对真实回调顺序与超时；现场故障原因仍缺日志。

## 1.7.2-4 重复回调与安装中缓存保护

- 最终未签名调试包 `build/validation/172f/output/qwenpaw-1.7.2-4-x86-debug.fpk`，48,338,673 字节，SHA-256 `88983878db9fe1fc355fe7715a093f2eca948af87f9094436e883a1c60316fb8`。cmd、bin 与 musl 构建结果一致，监督者 SHA-256 `cc9c5054d414bb4e8be12373dbb0b6596f9a6ca41148cadb86b0cf3650095578`。审计、清单、入口内容和权限校验通过。Rust 492 + 15 + 2、严格 Clippy、Web 类型检查与 280 项测试、preflight、严格 lint 通过。包内监督者搭配普通测试运行时（SHA-256 `0ad8a432f0756c7e5ffb82911d16d9146462fc820ea7f41cf59ae189fecd8b80`）通过 78 项平台回调。
- 首包第二次候选升级仍替换管理进程：候选 cmd 直接查询网关时，可执行文件身份与已安装目标不同。改由目标 `service status` 确认网关就绪，复用前核对管理进程、目标文件、版本钉和补丁，复用后核验内核实际版本、PID 和端口。已补候选路径回归并重建。
- 最终包实测：离线 Docker、两核、禁用交换空间、fnOS Python 3.12 和真实内核 `2.3.0.post1`。1.6.8 → 1.7.2-4 在 384 MiB 下连续执行 50 次升级回调，每次实际版本可读；新管理进程和内核各启动 1 次，0 次 staging、pip、uv，采样匿名内存峰值 353 MiB，停止后所测日志共 84,746 字节。另在 512 MiB 注入 28 秒启动延迟，35.74 秒回调成功（就绪等待由 25 秒调到 45 秒）。1.6.6 在 512 MiB 下按原版本钉更新补丁，1 次 staging、1 次内核启动，回调耗时 29.56 秒。以上样本均无 OOM、无临时环境残留，版本钉和共享数据哨兵保留。
- 1.6.6、2 GiB：uv 运行时注入 17 GiB 稀疏文件，缓存合计估算 24,020 MiB，安装失败并恢复原环境及服务，移除注入后重试成功。16 GiB 为安装前、运行中约每 30 秒和 pip、uv 步骤成功时的检查阈值。本次验证步骤结束复查，未实际写满磁盘。
- 1.7.0 运行中退出容器，新容器中候选 `upgrade_init` 先取得两把既有锁并清理失效登记，旧停服命令复用原 PID 35 时成功退出。管理服务和网关就绪，因异常关停记录保留，内核暂停自启，**升级回调返回 1，手动启动后恢复**。暂缓送审，专用 NAS 需核对应用中心向导与旧停服顺序、超时重试、回调失败后的回滚和手动恢复入口。现场 100 GB 增长来源仍待核实。1.7.2-3 的 24 小时观测另行进行，首小时 1 个管理进程、1 次内核启动，无 OOM，实际分配增量 720,896 字节。

## 1.7.2-3 低内存升级与安装保护

- 调试包 `build/validation/172d/output/qwenpaw-1.7.2-3-x86-debug.fpk`，48,334,843 字节，SHA-256 `4473b12a62d9171b8be68d8f04cee0466dc7ff9ff02aab5467e384fd4a573e31`，未签名。cmd、bin 及 musl 构建结果一致，监督者 SHA-256 `9f6b64dd9c68d3307c4e7fa774c98fbc32323015b3573ea521f0fd975b5a3679`。审计、清单、入口内容与权限及 SHA 校验通过。
- 状态页和正在运行的升级检查改读包元数据。升级复用现有内核时，缺版本钉或版本不符即阻断，要求启动时先确认实际 HTTP 版本、PID、端口。未分类探测失败不自动重装。完整回调首次发现缺钉误放行和运行中版本不一致时未触发 pip 注入；已前置版本钉校验，并分开验证运行中拒绝误装与停机后明确缺损时的安装失败回滚。两项单独复测及最终包 77 项回调通过。Rust 492 + 15 + 2、严格 Clippy、Web 类型检查与 280 项测试、preflight 和严格 lint 通过。
- 隔离环境：离线 Docker，两核，fnOS Python 3.12、真实 2.3.0.post1，安装回调和升级回调依次执行。512 MiB 禁用交换空间，1.6.8 直升只拉起一次内核，无完整导入探测重叠、pip/uv 或 staging，venv 目录 inode 保持；回调结束即读到实际版本。1.6.6 直升因补丁差异创建一次 staging，启动一次，收尾清理完成。两者 OOM 和 oom_kill 均为 0；含旧服务启动的全程采样匿名内存峰值分别为 359、354 MiB。检查了版本钉、补丁指纹和共享数据哨兵。
- 2 GiB 下 1.6.8 直升一次启动，随后主动重复 5 次升级回调，前两次各拉起一次，后三次暂停并返回非零，手动启动恢复。旧 PID 9 被采样线程占用时首次启动成功，线程存活。1.6.6 升级在 uv 活动且存在事务记录时中断容器，新容器清理 staging，保留旧环境和版本钉，暂停自启，重试升级成功。
- 受理前空间不足（2032/6144 MiB、8176/9217 MiB）和 17 GiB 稀疏缓存均阻断，未执行 pip。16 GiB 是受管缓存预检门槛，非实时配额。pip、uv 使用 staging 内 0700 临时目录。调试包覆盖管理进程中断前后的日志截短。
- 结论：可进入专用测试 NAS 的应用中心验收，暂缓送审。待核对平台回调与重试顺序、整机重启、业务数据及分目录用量；尚未复现现场无限重启和 100 GB 增长。

## 1.6.8 直升追加验证（1.7.2-2 低内存验收未通过）

收到 1.6.8 → 1.7.0 也会卡死的反馈。本轮在隔离容器中使用本地 FPK、2 核、fnOS Python 3.12、正式内核 `2.3.0.post1` 和离线依赖，模拟旧版启动、升级向导、旧停服、卸载保留、新安装、新升级和启动回调。没有操作真实应用中心或故障机。1.6.8 包 SHA-256 `7acd853fcf74a13b26c7afa0712e76bf101e47f71e6558b9e099e6d354bf551e`，完整物料摘要和本地日志见 `build/validation/172c/logs/`。

- `compare-old170`、`compare-new172`、`solo`：1.6.8、1.7.0 和 1.7.2-2 的 post1 补丁清单指纹相同。2 GiB 下，双回调升级从旧服务停止后分别采样到 5 次（安装 3、升级 2）、1 次内核启动，均无 staging、pip/uv 或 OOM。1.7.0 仅走升级回调也启动 2 次。`repeat-old`、`repeat-fixed` 各连续执行 5 次回调，旧包启动 10 次，新包前 3 次各启动 1 次，随后暂停，仍有短时 Python 探测。手动恢复成功。重复回调由测试主动发起。
- `direct-fresh170`、`direct-fresh172`：512 MiB、无交换空间的同源样本旧内核均已就绪，旧停服时 OOM 为零。升级回调中内核启动与两份 `import qwenpaw` 探测重叠，两组均新增一次 `oom_kill`。1.7.0 报环境缺损并触发一次 staging 和 pip/uv，最终版本可读。1.7.2-2 没有重装，升级回调、管理状态和后续启动均返回 0，但内核进程已退出，35 秒内仍读不到实际版本。`restart-fresh172` 同一目录正常停服后重新启动成功。日志中的 `same_venv` 只比较解释器符号链接目标，不能判别环境是否替换，重装以实际进程、回调和 staging 观测为准。
- `control-limited`、`control-serial`、`control-regular`：同一新包在 512 MiB 下单测升级回调也有 OOM 杀进程，曾出现回调失败但稍后内核就绪。关闭普通自启，待回调检查结束再从管理入口启动，或只普通启动，均无 OOM。`low-768` 在 768 MiB 下单测回调正常。优先核查 `service.rs` 的就绪请求经 `/status` 触发显示版本探测与 `platform.rs` 调用 `runtime_health` 的重复导入，以及升级成功前的实际内核就绪条件。容器计数无法单独确认被杀的 PID。
- `live-cut`、`recover`：1.6.6 升 1.7.2-2 在 uv 活动且事务和 staging 存在时退出容器，新容器启动后清理临时环境、保留版本钉、暂停自启，重试升级成功。`collision` 人为让旧管理 PID 被采样线程占用，新包连续 3 次拒绝启动并保留登记，未拉起 Python。未验证真实重启时是否存在该冲突。
- `soak`：2 GiB 下运行 300.9 秒，150 次版本与状态检查，1 个内核，未发生 OOM。venv 与 uv 缓存文件数和已分配块不变，测试共享目录文件占用增加 704 KiB。未复现无限重启、100 GB 增长或整机卡死。建议暂缓送审，待降低探测并发、补足就绪判断后复验。

## 1.7.2-2 跨重启限次与磁盘压力整改

- 本地调试包 `build/validation/172b/output/qwenpaw-1.7.2-2-x86-debug.fpk`，48,323,424 字节，SHA-256 `9ccfc21aafe8d6567a6ebf947de5e208cf6d79ff4009e4d9dd1288412b1af79a`。包内两份监督者与 musl 产物一致：`52aa3413c79e6af4cc55dd006c561d8e44a4c245336810c185b0b6bd91eeaee0`。本地未签名。包审计、清单校验、入口权限与内容比对通过。
- 1.6.6 监督者 `a26959a9540051890cefbf45f96b651dc9223883ae98035ca496bfc0e48241eb` → 本包，隔离 2 CPU / 2 GiB、fnOS Python 3.12、离线 wheel 和缓存，依序执行旧卸载保留、新安装、新升级回调。`2.3.0.post1`、`2.3.1b2` 各采样到 1 次内核启动，补丁指纹、版本钉、实际 HTTP 版本及数据哨兵均符合预期。两组 cgroup `memory.events` 的 `max` 分别为 8022、6422，`oom`、`oom_kill` 均为 0。
- 包内程序配合原生测试运行时 `0ad8a432f0756c7e5ffb82911d16d9146462fc820ea7f41cf59ae189fecd8b80`，72 项平台回调模拟通过。旧版数据快照对新增的两份限次记录单独检查类型、属主、0600 权限、大小和时间戳。回滚停服时曾遇进程打开 stat 后退出导致 ESRCH，已复用 procfs 消失判定，原失败场景及全套回归通过。Rust 492 + 2 + 15 项、严格 Clippy、格式、preflight、严格 lint、版本及审计清单、Web 类型和 Chromium 前端 280 项通过。
- 限次测试：120 秒内第 4 次普通自动启动暂停，可手动启动；600 秒内第 3 次自动修复在受理前拒绝。模拟损坏和未来时间戳时暂停自启，写入 121 秒、601 秒前的历史后可再次尝试。
- 隔离磁盘测试：剩余 2032 MiB（要求 6144）和含 8 GiB 稀疏文件时剩余 8176 MiB（要求 9217）均在创建 staging 前拒绝。模拟健康旧内核补丁升级，安装过程中独立数据卷降至 440 MiB，任务中止，旧环境、版本钉和服务恢复，临时环境清理，释放空间后再升级成功。运行卷仅剩 96 MiB 时停止内核，管理服务仍响应。
- 真机待验：应用中心回调顺序、自动重试来源、重启后状态和卷占用变化。现场约 100 GB 增长及 OOM 的时间关系待目录占用和系统日志核对。当前限次与空间检查不提供缓存、备份和任意临时目录的总配额。

## 1.7.2-1 磁盘增长与升级误判整改

- 本地未签名调试包 `build/validation/172/output/qwenpaw-1.7.2-1-x86-debug.fpk`：48,311,434 字节，SHA-256 `af1944103f6749fc51462016455a21a5bf4dd942b73ce970829975addef0dfcc`；包内监督者 `b538bb044ab00b845072d7e88e9374b6613cdd5137a9fb6058edd6041a650ddb`。已核对包审计、清单和两个程序副本。
- 隔离 2 CPU / 2 GiB、真实 Python 3.12 离线模拟 1.6.6 → 1.7.2-1，post1、b2 各观察到一次内核启动，版本、数据哨兵、补丁指纹通过，OOM 计数均为零。包内程序通过 70 项平台回调；496 MiB 可用空间时拒绝安装，181 MiB 时管理可用、手动启动内核被阻止。12 MiB 输出触发原地日志回收，管理进程被强制结束后内核仍能写出，再次启动管理进程恢复回收。
- Rust 492 + 独立身份测试 2 + 测试运行时 15 项、严格 Clippy、preflight、严格 lint、审计清单、前端类型与 Playwright Chromium 前端 279 项及新增暂停提示用例通过。
- 待核：现场 Python 重启来源、约 100 GB 占用构成与内存事件时间线；需真实 fnOS 应用中心升级验收。定期截短仅覆盖管理服务在线期间的两个当前日志，备份、历史缓存及其他 Python 产生的文件没有总配额。

## 1.7.1 升级及异常重启整改

用户反馈另一台 NAS 从 1.6.6 升至 1.7.0 时应用中心卡在升级中，Python 高占用、整机失去响应；重启后再次启动也会复现。故障机日志和资源曲线待补，保持停用，勿在受影响设备反复复现。

- `build/validation/1.7.1/logs/`：包内 1.7.0 程序运行新增两个平台回归均失败，分别为补丁升级启动旧内核三次、新内核一次，以及异常退出后自动重启内核。1.7.1 两项通过。模拟中断使用隔离 PID 与已核验进程的 SIGKILL，验证管理就绪、内核暂停和正常停服后恢复自启动。
- 使用 1.6.6 本地签名包解出的程序、真实 Python 3.12、官方 wheel、离线缓存与独立数据，在 2 CPU、2 GiB、无外网容器中模拟旧卸载、新安装、新升级回调。`2.3.1b2` 直升 1.7.0 与 1.7.1 时，按进程及补丁标记分别采样到 4 次与 1 次内核启动。两组均完成，核对了版本钉、补丁指纹、服务实际版本和数据哨兵，OOM 计数均为 0。正式内核 `2.3.0.post1` 从 1.6.6 直升 1.7.1 也通过相同读回及单次启动检查。见 `direct-170.log`、`direct-171-b2.log`、`direct-171-post1.log`。整机卡死仍待定位，需补 fnOS 真机验收。
- 本地未签名调试包 `build/candidates/1.7.1-debug/qwenpaw-1.7.1-x86-debug.fpk`，SHA256 `6fc230c0fd4d759ee4b47183b967ec5483a44a7f354aab306293f4fdbcbfcfce`，两份管理程序 SHA256 `2e86d64c83053546e4f9f4bbc27833964f9f3fd194b74f0200e7ed616a86c63f`。包内程序 67 个平台回调场景通过，Rust 主程序 492+2 项、运行时 15 项通过。格式、严格 Clippy、preflight、严格 lint、版本及审计清单、FPK 审计通过。

### 1.7.1-1 第二轮验证

证据目录 `build/validation/1.7.1/round2/log/`。调试包 `build/candidates/1.7.1-1-debug/qwenpaw-1.7.1-1-x86-debug.fpk`，48,301,955 字节，SHA256 `5abaa8abc406fca825572ab794ba66a743885eaa5eedc15a5f1320dd6e6c16d4`。构建审计通过，解包核对了版本、更新日志、入口、资源池 1,591 份文件及两份管理程序，程序 SHA256 `c1775fae0b8cda54290a56e5ec11915e469611bd95b638e00290228af4e84035`。

- 1.7.0 管理服务异常退出后，旧包升级卸载回调清除了停止记录。`2.3.1b2` 补丁相同时，1.7.1 安装与升级回调各启动一次内核（`residual.log`、`red.log`）。1.7.1-1 对标记为升级且已固定随包适配版本的环境，统一由升级回调检查并启动。相同环境实测仅一次，版本、补丁及数据哨兵通过（`final-residual.log`）。旧记录已清除时，跨版本升级仍会启动内核。
- 从 1.6.6 直升 1.7.1-1：`2.3.0.post1` 在 1 GiB、`2.3.1b2` 在 2 GiB 且 NVMe 读写各限 64 MiB/s 条件下，分别观察到一次内核启动。两组均为 2 CPU、无交换空间、离线实装，核对版本钉、补丁、实际服务版本和数据哨兵。容器内存峰值（含页缓存）均触顶，OOM 和 OOM kill 均为 0，限速组 I/O 全阻塞累计 12.42 秒（`final-low.log`、`final-slow.log`）。真实机械盘及整机卡死待验证。
- 包内程序 68 个平台回调场景及 14 组管理 API 通过。Rust 监督者 492+2 项、原生测试运行时 15 项、格式与严格 Clippy 通过。
- 1 GiB 容器中模拟内核不监听并带 24 个 Python 子进程；另设容器任务上限 40，28 个 Python 子进程时触达上限。两组 `/status` 均成功 20/20，正常停服后核对进程树无残留（`final-child.log`、`final-quota.log`）。限额来自测试容器。独立 test-hooks 构建的 7 个 SIGKILL 事务恢复场景通过（`recovery-2.log`），断电恢复待真机验证。
- 真机验收条件：在单独的测试 NAS 记录 fnOS、CPU、内存、磁盘、内核版本与应用中心回调顺序；以最终签名、验签包检查 1.6.6 直升、1.7.0 异常残留升级、异常重启和正常停启，核对应用中心完成状态、控制台入口、实际内核版本与数据，留存进程数、CPU、内存、I/O 和系统日志。签名和设备操作须先获授权。

## 1.7.0 送审与验证

2026-12-13，用户先确认 1.7.0 已送审，随后确认已下架。下方签名包摘要来自本地验签记录，实际送审文件的摘要尚未单独核对。

提交 `3048e54` 保留 1.6.9 的三版载荷，优化安装、配置和升级向导，改进多实例停服、保留数据卸载及完整删除重试。正式基线仍为 `2.3.0.post1`，`2.3.1b2`、`2.3.1b3` 仅供手动预适配。更新摘要见 [README](../README.md#168170-更新汇总)。

- 无签名测试包 `build/candidates/1.7.0-debug/qwenpaw-1.7.0-x86-debug.fpk` 共 48,293,343 字节，SHA256 `ff759ebb1d1c57540475267d4e23eeff17e52d8d59601fb297a6c746042ac785`。包内两份 supervisor 与构建程序一致，SHA256 `3273e59557b9ce3e09aea1a3c1fe1f951191056639ea86aeceea794a4602985f`。已核对版本、更新日志、向导、回调、1,591 份共享资源及逐版清单合计 3,075 个文件。
- 首包快速重启时报告已停服，新实例却无法取得 `supervisor.lock`。隔离用例保留最后一个锁引用，证实旧逻辑提前返回成功。现已在正常停服剩余时限内等待锁释放，最多 2 秒。同一用例修复后通过。新包验证了短暂占锁后同一次重启成功、持续占锁时保留登记并拒绝启动，以及 60 轮并发启停和配置回调。
- 使用新包的管理程序及隔离测试运行时，65 个平台回调场景通过。新增场景验证了升级保留自定义下载源、保留数据卸载清除运行状态、重装按原版本启动，配置、记忆、账号文件和备份逐字节不变。14 组管理 API、虚拟环境及三版锁定安装通过。
- 使用包内程序、官方 wheel 和本地缓存离线实装 post1 → b3 → b2 → b3 → post1 及 b3 新装 → b2。逐次核对精确版本、补丁和删除清单、账号、会话及桌面绑定。两组重启和损坏共享资源后的回滚验证通过。三版 Chromium 入口及版本选择通过，Beta 未被推荐或预选。
- Rust 主程序 494 项、运行时辅助程序 15 项、管理台 279 项通过。格式、严格 Clippy、管理台类型检查与构建、端口范围、严格 lint、preflight 和 FPK 审计通过。验证目录为 `build/validation/1.7.0/`，首轮及未变更模块的记录在 `initial-logs/`，修复后记录在 `logs/`。
- 真机验证用签名包 `build/candidates/1.7.0-signed/qwenpaw-1.7.0-x86.fpk` 共 48,414,395 字节，SHA256 `190214d6caae2f7ed3b983dfe31ebc9fb4bdd6160950aa72f282a3a9b819add6`。官方 fnpack 1.3.4 构建，preflight、FPK 审计、RSA-SHA256 本地验签及校验旁车通过。开发者证书指纹与 1.6.8 签名包一致。排除签名元数据和 `app.tgz` 压缩层、分别校验 manifest 中的归档校验值后，1,743 个普通文件的内容和权限与本轮已测调试包一致。签名包保留 fnpack 原始归档属主、目录及 `app.tgz` 权限，与上一签名包一致。详见 `logs/build-signed.log` 和 `logs/compare-signed.log`。
- `main` 提交 `a98e791` 的[六项 CI](https://github.com/yaozy2020/QwenPaw-for-fnOS/actions/runs/49064547421)全部通过，含无签名候选包的构建、审计和上传。
- 尚无本版 fnOS 真机、手机客户端、外层 HTTPS 反代、在线模型和语音验收记录。证书注销状态、账号及应用归属由平台联网核验。

## 1.6.9 主线与预适配

正式版基线固定在 `2.3.0.post1`。只有正式发行版完成适配后才更新 `patches/verified-version`。`2.3.1b2` 和 `2.3.1b3` 仅列入 `patches/retained-versions`，保留精确版本恢复和手动安装。正式版跟进不计算 beta 进度。已装较高版本的实例不会预选降级目标。

三版沿用各自完整清单，保留 post1 和 b2 既有指纹。打包时按 SHA256 合并相同 Console 资源，同版 `.gz` 可还原的原件仅在安装时展开。共享目录无可写链接，内容必须与本版清单逐项匹配。下文 1.6.8 三版调试候选的基线和存储布局仅为实验历史。

### 1.6.9 本地打包与实装验证

- 首轮调试包 `build/candidates/1.6.9-debug/qwenpaw-1.6.9-x86-debug.fpk` 为 48,290,448 字节，SHA256 `fe484880a4f13ade6d059d2a6662405f03f716d2405d61edcb25fb5f0508685c`。两份 supervisor 的 SHA256 均为 `2d9513e0669884ea6f2a30809063c97e3e2fff89aeae49fe3d1a19e3dac237b7`。解包审计按各版清单还原并核对 3,075 个文件。
- 无外网隔离容器用包内程序、官方 wheel、各自依赖锁和本地缓存完成 post1 → b3 → b2 → b3 → post1 及 b3 新装 → b2。逐次核对精确版本、全部文件、删除清单、原生登录、桌面绑定和同一会话。两组重启通过。截断共用 gzip 后重装被拒绝，原环境、版本钉、绑定和数据保留。
- 502 项 Rust 检查、279 项管理台用例、三版各 34 项静态鉴权、64 个平台场景、14 组管理 API、锁安装与 venv 回归通过。日志位于 `build/validation/1.6.9/logs/`。未覆盖真机安装、手机、外层 TLS、在线模型和语音，隔离结果不能替代应用中心验收。

## 1.6.8 安全整改回归修复候选（已撤回）

本批沿用 1.6.7 最后一轮的两套适配载荷，未修改内核版本钉、认证记录或平台权限。以下为本轮新增：

- 升级向导 `upgrade_init` 在候选同目录和历史 target 两处均能复现普通应用账户执行 root 所有的 0755 程序返回 127；修复后接受 root 或调用者，root 调用仅接受 root。实际升级/卸载回调不增加 target 回退。归档属主不等于运行身份：调试包归一化为 0:0，1.6.6 签名包的两份程序归档为 1000:1001，不能据此推定解包后的属主。
- 旧兼容路径配置预检覆盖了公开主题 GET，修复前实际 401；仅恢复精确 GET 的读取，写入和其他配置仍验证。鉴权探针原来逐请求创建运行时与连接；现在在监督者异步运行时复用连接，关闭鉴权后下一次请求仍拒绝，不复用结果。
- 已验证的浏览器 HTTPS 请求经 HTTP 私有通道后缺预览 Cookie 的 Secure；现仅补强 `qwenpaw_preview`，不授信独立端口的转发头。管理与上游写请求拒绝同站不同源及重复的 Fetch Metadata，保留同源及缺元数据时的既有身份、来源和 CSRF 约束。

### 1.6.8 本地签名测试包

`build/candidates/1.6.8-signed/qwenpaw-1.6.8-x86.fpk`，63,779,574 字节，SHA256 `7acd853fcf74a13b26c7afa0712e76bf101e47f71e6558b9e099e6d354bf551e`。使用与下方小图标候选一致的官方 fnpack 1.3.4，重新构建并签名。preflight、包审计、RSA-SHA256 本地验签及 SHA256 旁车均通过，包内证书指纹与指定证书一致。排除签名元数据及 manifest 中的压缩包校验字段后，2154 个文件的内容和权限位与下方调试候选一致。仅供测试，尚未真机安装、送审或发布。

### 1.6.8 自适应回环端口与问题反馈

- 前一候选在管理端口和 `service_port` 都为 42015 时，内核实际回退到 18088，文件仍是 42015；只修正配置解析后，内核与独立 Web 同号仍可抢占入口。现先绑定管理与独立 Web，再确定内核端口并开始转发。内核自动模式、旧配置撞号及端口已占用均使用系统分配，记录实际值；下次空闲则复用。无需让外层反代跟随内核改端口。
- 应用简介及管理台「关于 → 常见问题处理」新增反馈 QQ 群 `464279226`，按钮只复制数字。无 Clipboard API 的内网 HTTP 可选区复制；失败时保留号码并提示手动复制。桌面中文键盘操作与 360px 英文提示已核对。管理台 276 项通过、无跳过；Rust 隔离测试 484 + root peer 1 + 辅助程序 15 项通过，类型检查、fmt、严格 Clippy、lint、版本和清单检查通过。

- 最终采用群号旁 15px 图标、28px 点击区域，成功时原位切换对勾，不移动 FAQ。独立隔离 Chromium 中用包内管理页在 `http://nas.test`（无 Clipboard API）中英文分别复制、粘贴，均为纯数字 `464279226`。
- 当前无签名包 `build/candidates/1.6.8-port-compact-debug/qwenpaw-1.6.8-x86-debug.fpk`，63,442,235 字节，SHA256 `68bfa593fcb0807ca9f12bd9302b76f5dde6a89e905a0c93ea2b8e70cc6bf7ed`。preflight、包审计和校验旁车通过。两份 supervisor SHA256 `9110a2ed548a61194cf4f137901d926fdeb5520f134a5df0806348db0a8e8555`，与缩小图标前通过 14 组 API 和 62 组平台回调的程序逐字节相同，双载荷无变化。
- 最终包在隔离环境使用真实鉴权模块和最小业务替身，post1 / beta2 各 14 组入口与 Chromium 验证通过。占住旧端口后内核分别从 32887 → 43641、39883 → 42207，独立反代保持 54129、33265；下次空闲重启复用。核对了配置页两类端口、状态与文件、Gateway 精确版本、原生登录与剪贴板。未在真机部署、未重测外层 TLS 或 WireGuard、未签名或发布。

### 1.6.8 内网 HTTP 兼容修订（历史候选）

- 明确范围：独立反代端口只提供 HTTP。内网直连用 `http://NAS内网地址:独立反代端口/`。需要 HTTPS 时用户自行在外层反向代理上配置 TLS 证书、保留外部 Host 与 Origin，以 HTTP 回源到独立反代端口，不指向内核或管理端口。未新增 TLS 监听、证书管理或公网端口映射。此约束不改变飞牛统一网关协议和安装源的 HTTPS 要求。
- 前一候选的实际 beta2 包在 `/models/` 复现 401。网关现仅对明确的页面读取规范化尾斜杠；未知页面、API、图片及写请求不扩大放行。修正前缀和哈希内连字符导致的资源缓存漏判，预览请求不再按 Console 文件扩展名改写。已编码的 `#` 和 `%` 在预览文件名中按数据处理；未改变上游文件访问策略，也不为未编码的 URL 片段补全文件名。
- 中英文配置页和确认框已说明 HTTP 与 TLS 的分工。已核对 390px Miuix 和桌面配置页，前端 274 项通过、无跳过；隔离 Rust 主程序 484 项和 root peer 专项 1 项、辅助程序 15 项通过。类型检查、严格 lint、fmt、全 target Clippy 通过。

- 上一无签名候选 `build/candidates/1.6.8-compat-debug/qwenpaw-1.6.8-x86-debug.fpk`，63,447,986 字节，SHA256 `1553aaaba8575c328b55a6d1bd4a9a5c8162ec63f36ab7683bb0d11eb420402b`；两份 supervisor SHA256 `faefa0da7f31415f8818641edaf3c52bab89e8a0061567c632aa6909e7331b82`。preflight、包内容审计和旁车通过，post1/beta2 清单与上一候选一致，载荷 1165/955 文件。两套静态鉴权各 34 项通过。包内程序通过 62 组隔离平台回调；管理 API 14 组使用本轮 release，与包内程序逐字节对照相同。
- 两套包内入口与 Chromium 各 12 组通过，包含非 localhost 的 HTTP 登录、受限 Cookie、分段预览、带尾斜杠书签与静态资源缓存。使用隔离网络、真实原生鉴权及最小业务替身，预览文件使用测试 FileResponse。未在真实 NAS 或用户外层 TLS 代理上测试，未签名、送审或发布。

### 1.6.8 首轮隔离复验（2026-12-12）

- 未签名调试包 `build/candidates/1.6.8-debug/qwenpaw-1.6.8-x86-debug.fpk`，63,448,304 字节，SHA256 `66b7f61ec43f12d9475ddf8178dd7eb09629403ceca14a9cdaa75802d4769728`。两份包内 musl supervisor 均为 `9c47c5a7dbeadeefb21d91ec69b40425abf3304b62bd2959d3a6c89f4901d3af`；另用未入包的 musl release 测试辅助程序 `0defd742f486c3f8f45602f91e165ccaf452decdb079a5c8be6a288ae3df2607`。构建、preflight、内容审计与校验旁车通过。两套载荷清单与 1.6.7 会话修订候选逐字节相同。调试包内 cmd 程序及升级向导归档均为 UID/GID 0:0、0755，未设置 setuid。
- Debian trixie 隔离 PID/网络，普通用户与 root 专项分开。Rust 主程序 480 + root peer/SSE 1、辅助程序 15 项通过；管理前端 274 项无跳过，类型、fmt、严格 Clippy/lint、包审计自测通过。测试先复现向导两处 127、主题 401、预览缺 Secure、同站异源写入未拒及连续探测重复建连。原停服夹具只中止监听，存量连接仍响应 409；改为等待连接关闭后原 503 断言和全套通过。
- 包内程序通过平台回调 62 组、管理 HTTP API 14 组；包内入口与源码相同，属主 6 组共 22 场景通过。首次平台夹具临时盘不足、API 缺 curl，调整隔离盘并只读挂载 curl 后分别全套重跑。双载荷在 Python 3.12 锁依赖下各 34 项静态/鉴权测试通过。包内 post1、beta2 各 10 组入口与 Chromium 测试通过，含 HTTP/HTTPS 请求上下文、预览 Cookie、失效会话与故障恢复；beta2 实际 JS Agent 模块通过。
- 浏览器测试使用真实鉴权模块及最小业务替身；协议头测试不等于外层 TLS 终止验证。未运行托管 CI、真机升级、手机或长稳验收，未签名、提交或发布。历史 63 字节 404 与无效 Agent 的原始写入点仍缺现场证据。

## 1.6.7 鉴权修复候选（历史）

用户要求推进 1.6.7 集中修复批次。本批次保留现有工作树及 1.6.6 不可变送审包；不操作真实 NAS 服务、配置和凭证，不自动提交、发布或部署。

- 纳入已复现的鉴权状态探针修复：HTTP 分块解析、转发门禁 2 秒总时限、未知状态与关闭/未注册的错误区分；保持实时检查和拒绝转发。
- 新修旧内核兼容会话校验：仅上游明确 401/403 按凭证拒绝处理，429/503 返回 503，其余异常状态/正文返回 502，超时 504。修复前新增预期在重定向用例实际得到 401；修复后同一 Bearer 在服务恢复后可继续访问，失败阶段业务零转发。
- 纳入下文已有 beta2 Agent 校验完整载荷，保持 post1 Console 与两套后端鉴权字节；沿用 1.6.6 页面/图片修复。原截图 Agent 写入来源仍未定位，不将所有 404 都归入该修复。
- 本轮定向测试：会话校验 10、状态/SSE 14、公网门禁状态切换 1 项通过，证据 `build/auth167-check/`。包级测试新增真实 auth 的慢响应/分块/临时不可用及原 Token 恢复场景。
- 版本说明只写 1.6.7 新增内容；1.6.6 仍保持独立送审状态，未假定两版合并发布。真机升级、外层 HTTPS、手机后台恢复与长稳仍须对最终签名物料验收。

### 1.6.7 初轮候选物料与验证（已被复核修订替代）

- 无签名 FPK：`build/candidates/1.6.7-debug/qwenpaw-1.6.7-x86-debug.fpk`，63,431,555 字节；SHA256 `e56b62a6527970e470204ba3d31b863f9328acf5d1cb384ee6aebfc0ca7c5b45`。
- 包内两份 supervisor SHA256 均为 `330295d795b789339fa9d485789aac6a669907d30ce9e4f5e6d39c159aa4afe4`。fnpack 1.3.4，musl 静态构建，post1 1165 文件、beta2 955 文件；完整内容/压缩/清单审计通过。此包不可作为已签名上架包。
- 包内浏览器：post1、beta2 各 6 组通过，覆盖 38 页面/图片、原生登录与深链刷新、绑定与密码恢复、错误 Token 拒绝及重启持久化。新增 500ms 健康探针、真实 HTTP 分块、临时 503 及恢复后同 Token verify=200 通过；注入仅在测试夹具，不进入载荷。日志 `post1-packaged-browser-final.log`、`beta2-packaged-browser.log`。
- beta2 包内 JS 模块复验通过：无效存储/setter/header 不污染 Agent 请求，非法写请求零发送，Token 与聊天映射保留，日志 `packaged-agent-browser.log`。
- 包内 HTTP API 既有 14 组全部通过，日志 `packaged-supervisor-api.log`；包含配置回滚、自动端口、权限拒绝、故障恢复及受管进程清理。
- Rust 主程序 476 项通过，另行 root peer/SSE 专项 1 项通过；runtime helper 15 项通过，无忽略。主套件与专项合计覆盖全部 477 项主程序测试。日志 `rust-container-complete.log`、`rust-root-peer.log`。
- 管理前端 273 项通过、无跳过，TypeScript 检查通过，日志 `web-container-headless.log`。两版包内静态/鉴权各 34 项通过，使用脚本钉住的 Python 3.12 依赖组合，日志 `static-{post1,beta2}.log`。
- 严格 lint、全 target Clippy、fmt、版本同步、diff 空白及审计报告一致性检查通过，构建自带 preflight 通过。未执行完整托管 CI、平台回调全套、真实 NAS 升级/安装或签名。

初始失败日志保留：宿主 Chromium SIGTRAP；容器缺浏览器配置/缓存、PID 1 名称不符、tmpfs 默认 noexec 和编译期源码路径缺失。修正测试环境后复跑通过。全量测试还发现旧异步测试直接调用同步快照，现按生产 HTTP/SSE 的 spawn_blocking 方式调用；该修改仅在 cfg(test)，不改变候选包生产代码。使用 ASCII 挂载、隔离网络/PID、普通 UID 与 root 专项分别执行，不放宽生产身份校验。浏览器仍以最小业务路由/lifespan 替身配合真实 auth，不表示完整聊天业务、真实手机和长稳验收。

### 1.6.7 复核修订

用户要求复核无遗漏后，确认并补齐三项：

1. 公网配置入口仍将未知鉴权状态折叠为 409 `web_proxy_auth_required`。新增断言修复前失败；现与转发入口共用完整状态，未知返回 503 `web_proxy_auth_unavailable`、中英文提示保留原配置；关闭/未注册保持 409。相关端口配置 5 项与中英文 UI 恢复测试通过。
2. 原故障测试使用浏览器原生 fetch，未覆盖真实 Console 请求封装和初始化失败重试。现从实际随包 JS 提取请求函数，检查探针 503 不清 Token、不跳登录；verify/preview-session 临时 503 后点击重试可用原 Token 恢复。两套内核复测通过。
3. CI 静态鉴权检查只运行默认 beta2。现从 `shipping_patch.py` 枚举每套载荷，各运行 34 项；YAML、Shell 语法及注入失败的阻断行为已核对，未冒称托管 CI 已运行。

| 复核范围 | 状态与证据 |
|---|---|
| 状态探针、代理预检与失败关闭 | 已检查；未知状态不放行，真实客户端故障恢复覆盖 |
| 公网配置与前端错误呈现 | 已修复；原端口/访问范围保留，不自动重放保存请求 |
| 原生登录、预览会话、深链刷新与 Token | 两套内核真实浏览器通过；测试使用真实 auth 与最小业务替身 |
| beta2 Agent 选择与写请求 | 沿用初轮包内模块验证；载荷字节未再修改 |
| 1.6.6 → 1.6.7 载荷兼容 | 逐文件核对旧摘要可替换/删除；post1 清单未变，beta2 新指纹不会被旧等价指纹跳过；非真机升级 |
| 平台回调与属主 | 最终修订候选 62/62 通过；薄回调与已测包逐字节一致，属主 5 组/10 场景通过 |
| 双载荷 CI 与包审计 | 修正 CI 漏测 post1；最终修订候选独立构建及内容审计通过 |
| 实际 NAS、手机、HTTPS、长稳 | 未执行；保持签名上架前验收项 |

该轮日志位于 `build/auth167-review/`；初轮 `build/auth167-check/` 和旧候选均保留。以下为第一次复核的历史候选，不含下节迟到 401 修复：

- FPK：`build/candidates/1.6.7-review-debug/qwenpaw-1.6.7-x86-debug.fpk`，63,431,856 字节。SHA256 `25f6351ef0cc48ec5d2c7643bf44886a76c5105202ac09fa282cee77ad63007f`。
- 两份包内 supervisor SHA256 均为 `92ae46e1d277499f3eb0068b77695f74d4115eeddd670e2a33b99c0c0b606d77`。两套载荷清单与初轮候选逐字节一致；本次生产变化仅为 Rust 配置错误分类、管理前端双语提示和本版更新说明。
- 最终包 post1/beta2 各 8 组通过：含新增配置接口未知状态零变更、故障时可关闭公网访问、恢复后可重开，以及真实请求封装/verify/preview 的 Token 保留与手动重试。日志 `{post1,beta2}-final-browser.log`。
- 最终包 HTTP API 14 组、平台回调 62 组全部通过，日志 `final-supervisor-api.log`、`final-platform-callbacks.log`，记录的二进制摘要对应本候选。包内薄回调与属主已测字节一致，未重复相同属主测试。
- 修订后 Rust 主程序 476 项加 root peer/SSE 1 项、runtime helper 15 项全部通过；管理前端 274 项、无跳过，类型检查通过。日志 `rust-complete.log`、`rust-root-peer.log`、`web-final.log`。两套载荷未变，沿用已核对的静态/鉴权各 34 项与 Agent 模块结果，不冒称本轮重跑。
- 最终 musl 构建/FPK 审计、严格 Clippy/lint、版本/审计一致性、Python 语法及差异空白检查通过。工作流 YAML 与新增 Shell 步骤的双载荷选择、失败退出已本地验证；actionlint 未安装、托管 CI 未执行。候选仍为无签名复验包，未送审、发布或操作真实 NAS。

### 1.6.7 第二次复核：会话修订候选（历史）

本次以 `build/candidates/1.6.7-session-debug/qwenpaw-1.6.7-x86-debug.fpk` 为准，替代前两份 1.6.7 复验包。无签名、未发布，63,449,479 字节，SHA256 `7508f758858c6e3e7920951506db5cb2fbee9e9dac9b965d5efb65750b13a7e3`；两份包内 musl supervisor 均为 `8c61fe5155082ae95b2a366c70ee59fab508ff2ff89d62fbbc3db39a491ec4e0`。证据目录 `build/auth167-deep-review/`。

- 旧包 post1、beta2 的真实请求模块均复现迟到 401 删除新 Token。两套 Console 从各自源码重建：401 只在实际请求凭证与当前会话一致时清理、跳转；Hub 复核请求 Token；verify 与 preview-session 结束时若会话已更换则提示重试。修复不重放原业务请求，也不改变服务端的凭证拒绝。
- 修复 beta2 文件预览 URL 仍携带 Token 的问题，补齐 post1 累计源码中缺少的预览会话、无查询凭证和运行时资源前缀适配。两套补丁的 Console 源码按固定版本零模糊重放对照，非 Console 各 38 个文件与前候选逐一相同；未据此宣称历史后端累计源码全量可重放。
- 两版清单指纹均变化。与 1.6.6、上一版 1.6.7 候选逐条比对，旧摘要均保留。post1 历史删除记录 8,202 项，先复现安装器数量拒绝，后同步 Rust 与 FPK 审计上限为 12,288；4 MiB 清单上限、路径与摘要校验、staging 限制不变。
- 源码定向 post1 123、beta2 152 项通过；静态/鉴权锁环境各 34 项，Rust 476 + 单独 root peer 1 + runtime 15 项通过。严格 Clippy/fmt、lint、审计自测、构建审计和旁车通过。beta2 首轮缺 SDK，补齐版本对应依赖后构建通过；保留构建工具原有 import.meta 和大 chunk 提示。静态无法证明的动态资源保留，未删减。fnpack 会规范化 manifest 引号、空格和 checksum，比较规范化字段、两套补丁清单与回调字节通过。
- 本次候选包的实际 supervisor 通过 62 组平台回调和 14 组管理 HTTP API 回归（`platform.log`、`api.log`），未执行真实 NAS 安装、升级或卸载。
- 包内 Chromium 各 9 组通过（`post1-browser.log`、`beta2-browser.log`），含实际请求封装、跨标签页替换 Token 后旧请求 401、登录与深链、仅凭限定路径的 HttpOnly/Strict Cookie 读取测试预览、无效 Token 拒绝、503 故障恢复及配置不变。最初的迟到 401 复现脚本与 beta2 Agent 模块复验均通过。测试采用真实 auth 与最小业务夹具，非真机聊天、手机、外层 HTTPS 或长稳验收；不能据此认定历史截图的唯一原因。未执行托管 CI 或签名上架。

## 1.6.6 送审物料

| 项目 | 值 |
|---|---|
| FPK | `build/candidates/1.6.6-signed/qwenpaw-1.6.6-x86.fpk` |
| 大小 | 63,720,483 字节 |
| FPK SHA256 | `5fb4380d0dccd4fafba0c65564945b1e1cb7e6d85169ed6079f9f332a6cec3d1` |
| 两份包内 musl supervisor SHA256 | `a26959a9540051890cefbf45f96b651dc9223883ae98035ca496bfc0e48241eb` |
| 证书 DER SHA256 | `8ec4ab4ca2869f5c77318376b3c55036daa7e963b92c70108bdabba52b804838` |
| 载荷 | post1 1165 个文件；beta2 955 个文件 |
| 工具与签名 | fnpack 1.3.4、RSA-SHA256；包内证书与本机签发原件逐字节一致 |

本机构建使用既有 musl 工具链，依赖未升级；签名仅引用仓库外文件，未复制或输出私钥。签名覆盖文件摘要、白名单/执行位、静态 ELF、无生产测试开关、两套载荷及压缩内容审计通过，SHA256 旁车核验通过。

### 401 根因与修复范围

用户截图的 `/settings/channels` 是 Console 页面，另有 qwenpaw.png、online.svg、Logo、头像 401。浏览器导航和图片加载不会自动带 localStorage Bearer。post1/beta2 的 fnos_native_proxy 访客分支漏了页面和图片例外，即使浏览器存有有效 token 也会触发。

正式 v1.6.0 同请求对照正常；回归在之后的 1.6.2 安全整改引入：载荷提交 `a9b0ac9` 将非 API 判断移到访客拒绝分支之后，`493bba9` 同步收紧 Rust 预检。引入提交当时版本字段尚未同步，不能归因成正式 1.6.0 已有缺陷。隔离对照只替换鉴权模块，旧版通过、引入版 5 类页面与 7 类图片变为 401、修复版通过；证据为 `build/proxy401-check/compare-*.log`。

1.6.6 两套载荷及 Rust 补齐完整内置页面与 7 个图片的 GET/HEAD；除明确页面外，仅接受 chat/settings/console 子路径及单段 apps id，不泛化放行未知插件页面。业务 API、未知路径及写请求仍须原生凭证。回归从实际前端提取 38 个页面实例，并检查 Python/Rust 规则一致，清单提取失败即失败。

旧 post1 元数据等价指纹不再跳过实际 auth 更新，按原内核版本经安装事务更新补丁。私有入口仅接受对应版本完整文件集合及已知历史 auth/entry 摘要，未知文件和跨版本混合拒绝。两版 auth 源码片段已从核验 wheel 零模糊重放并与载荷相同，不宣称整份累计上游源码补丁均重放。

`Not authenticated` 仅表示该请求未提取到凭证，不能据此认定 localStorage 已清空；`Invalid or expired token` 是验证失败。`getcookieload` 不在随包 Console 中，来源未确定；签名密钥正常持久化，未发现普通重启必然轮换的依据。

### 已执行验证与证据

以下为 1.6.6 构建/修复阶段已执行结果，不是本次文档清理重跑：

| 层次 | 结果与范围 | 证据位置 |
|---|---|---|
| 最终包内浏览器 | post1/beta2 各 6 组通过；真实原生 auth、中间件、私有 listener、静态路由及 Console；38 页面/图片、登录与深链刷新 Bearer verify=200、token 保留、origin 隔离、失效会话恢复、密码恢复和重启保留 | `build/package166-check/{post1,beta2}-packaged-browser.log` |
| 包内平台回调 | 62/62，包括自动/自定义/占用端口、实际健康、首次安装与回滚 | `build/package166-check/packaged-platform-callbacks-final.log` |
| 包内 HTTP API | 完整既有 14 组通过 | `build/package166-check/packaged-supervisor-api.log` |
| 包内薄回调属主 | 5 组、两类回调共 10 场景通过 | `build/package166-check/packaged-callback-ownership.log` |
| 管理前端 | 273 项、无跳过；类型检查通过 | `build/package166-check/web-tests-container.log`、`web-types.log` |
| 源码静态/鉴权 | post1/beta2 各 34 项通过，含实际页面清单及鉴权拒绝分支 | `build/proxy401-check/{post1,beta2}-full-routes.log` |
| Rust 定向 | 反代 12、入口兼容 5、补丁验证 26；严格 Clippy/fmt 通过 | `build/proxy401-check/` |
| 打包门禁 | 严格 lint、preflight、版本/审计一致性及包内容/验签通过 | `build/package166-check/` |

浏览器夹具对其他业务路由和大型 lifespan 使用最小替身，不是完整 QwenPaw 业务验收。静态回归使用 Python 3.12.4、FastAPI 0.165.1、Starlette 1.10.0、HTTPX 0.29.0 的既有隔离 venv，并非 CI 精确依赖组合；本轮打包未重跑全量 Rust 或完整 CI。

环境前置曾因宿主 Chromium SIGTRAP、root 身份及 PID 1/session 布局失败；最终用 ASCII 挂载、工作区 tmpfs、普通 UID、隔离 PID 1 reaper 和测试子进程 setsid 通过，未放宽生产身份或停止校验。原失败日志保留。工作树原有未跟踪 core 及其他修改保留，未入包。

## 12-12 双错误复核与未打包修复

用户反馈 1.6.6 升级后 `Agent 'undefined' not found` 和 `503 web_proxy_auth_required`。本轮仅操作工作区，未重测/调整真实 NAS 服务、凭证或配置，未修改上述送审物料。

- **代理已修源码**：`api/status.rs` 原探针 300ms 读取超时、手工 HTTP 解析不能解码 chunked；健康 500ms 响应及合法分块 JSON 均在旧实现回归失败。现用已有 HTTP 客户端、8 KiB 正文上限，禁重定向/环境代理；面板仍短时探测，公网门禁头与正文共用 2 秒总时限。`gateway.rs` 将未知状态区分为 503 `web_proxy_auth_unavailable`，附 Retry-After: 5；明确关闭/未注册仍为 `web_proxy_auth_required`，均 no-store。实时检查与拒绝转发保持，public 配置对整个独立 TCP listener 生效。
- **Agent 已修 beta2 载荷**：确认原初始值为 default；显式 JS undefined 请求头和已保存的字符串 undefined 均可产生错误头，截图原始写入点仍未确认。现从对应 beta2 源码补 `selectedAgent` 共用读取规则，初始化/持久化恢复/通用头同序校验，拒绝空值、非字符串和 undefined/null 字符串；非法 setter 保留原选择；显式非法头在 fetch 前拒绝，不把写请求换到默认 Agent。完整生产重建 955 文件载荷及压缩物，保留所有非 Console 字节与既有后端鉴权修复，清单带旧摘要与删除记录。源码补丁含回归，新增片段零模糊重放与测试源码一致。未改 post1 Console，未打包。
- **配置不作推断修改**：`trusted_proxies=[]` 本身不能解释两图，beta2 受管客户端 IP 优先从核验的私有 scope 读取；外层代理协议/IP 链路仍需独立核验。
- **本轮验证**：`build/dual-error-check/status-tests.log` 14 项通过；TCP 门禁、Agent 函数复现及全 target 严格 Clippy/fmt 通过。宿主扩展 Gateway 有路径过长/固定端口前置失败；短路径、隔离网络、普通 UID Debian 容器复测 115 项通过，另 4 项 Python 替身失败在补齐只读 libexpat 后定向复测通过。一项明确要求 root 的真实 peer/SSE 专项不满足前置，未称全量 Gateway 全绿。初始失败日志保留。未跑完整 CI、包构建或真机升级。

- **Agent 后续验证**：`build/agent-error-fix/` 中 store/读取/请求层 77 项通过，TypeScript 与完整生产构建、压缩/首屏检查通过；实际 Chromium bundle 模块验证错误存储恢复、正确 Agent 头、非法 POST 零发送、token 与聊天映射保留。安装载荷校验 26 项、静态/鉴权 34 项通过；静态测试使用既有 Python 3.12 venv，非 CI 精确依赖组合。构建保留既有循环 chunk 警告，模块运行未出现 pageerror，未据此宣称完整聊天业务验收。未打包或操作真实服务。

本轮不变更版本号和依赖，beta2 Console 载荷已重建。后续交付须按发布批次确定版本，构建并验收新包，不能把现有 1.6.6 包宣称为已包含这两项修复。

## 仍需跟进

- 1.6.6 审核结果及用户实际反代场景的升级后反馈。此次本地构建未执行该包的 NAS 安装/升级/卸载，不把送审状态当作真机测试结果。
- 外层 HTTPS、真实手机 App、iOS 长会话、语音和长稳未由本轮完整验证；平台证书注销状态/归属未联网核验。
- H1：1.6.8 已在隔离 UDS 入口拒绝 `Sec-Fetch-Site: same-site` 写入；真实 fnOS 是否传递该头与 forwarded host 尚未验证。缺元数据时仍有 Origin/Referer 兼容路径，不能据此宣称真机所有跨源场景已覆盖。
- fnOS logout 后旧会话仍有效是用户接受的已知平台问题，不宣称服务端会话已撤销或问题已修复。
- 保留工作树、送审 FPK 及证据；不自动部署、启停、升级、卸载、提交或发布。

## 必要升级背景

1.6.5 已发布，包含自动端口和薄回调属主修复。内核/独立反代的实际空闲端口须持久化，安装健康检查在启动后读取实际值；固定 18088 被占用打开其他应用的 1.6.4 审核问题因此修复。manifest 不以固定 service_port 作为入口，checkport=false，桌面继续走 Gateway。

内部 1.6.4 → 1.6.5 曾因旧卸载回调 `-O` 错误拒绝合法 root supervisor，在 Rust 执行前退出 127，被平台映射为 10393。新回调接受 root/当前用户，root 调用者仍只接受 root。用户明确授权后只修补现场旧卸载回调的一行，随后由用户在应用中心升级成功；只读核验 manifest、两份程序/回调摘要及服务就绪，日志使用保留数据与 home/venv 分支。证据在 `build/upgrade165-check/`，未逐文件核验全部用户数据。此前将 10393 直接归为 PrepareUpgradeRollback 的判断已被纠正。

平台升级先执行旧包卸载回调，新 FPK 不能改写这一已执行阶段。该现场修补只针对内部旧包，不推广为商店用户的通用要求：正式 v1.6.0 tag `b3d6e77d652bea9ab9170938135d28bcfc2fcb0c` 的相关回调没有此 `-O` 判断，升级分支保留数据与运行环境。此项为源码核对，不冒称未经修补的首发包到 1.6.6 已实机验证。

## PR 8719 合入后的内核适配

当前工作树已移除上游定时监测与自动建单。新内核由维护者按需选择和适配。日常 CI 按 `python3 -B scripts/shipping_patch.py` 列出的版本验证现有补丁。正式基线与额外兼容版本分别由 `patches/verified-version` 和 `patches/retained-versions` 指定。下方交叉实验和调试候选记录只描述当时的测试范围。

[上游 PR #8719](https://github.com/agentscope-ai/QwenPaw/pull/8719) 与 fnOS 出货载荷分开。2026-12-11 核对时 PR 仍开放，头为 `85d2cb884a234337142970c74ab2640a73768ddd`；本次 fnos_native_proxy 访客分支属于本地适配，未据此认定 PR 存在同一 401。PR 后续状态需实时核对，不能把历史阻碍原因写成当前事实。

原双版基线保留 `2.3.0.post1` 和 `2.3.1b2` 两套适配，已安装实例继续按原 pin 恢复。首次切换以**正式发行 wheel 的实际能力**为准。PR 合入本身不会改变旧 wheel 的行为。

### 2026-12-12 隔离验证

三版官方原包设置 `QWENPAW_BASE_PATH=/app/qwenpaw/web` 后，根路径 `/api/version` 均返回对应版本的 JSON，子路径 `/app/qwenpaw/web/api/version` 均返回 HTTP 200 和 HTML 页面。验收需解析响应并核对精确版本。

在隔离环境中将三套已适配的后端与 Console 交叉运行，使用私有 UDS 和 Chromium 核对首次注册限制、匿名拒绝、登录、预览 Cookie 恢复、会话创建与改名、刷新后草稿、模型列表及删除后读回 404。下表只覆盖这些流程。

| 后端 | post1 Console | b2 Console | b3 Console |
|---|---|---|---|
| 2.3.0.post1 | 通过 | 接口 404 | 接口 404 |
| 2.3.1b2 | 通过 | 通过 | 通过 |
| 2.3.1b3 实验移植 | 通过 | 通过 | 通过 |

post1 配两版新 Console 均可登录，但 `/api/remote-access/platform`、`/api/chats/{id}/steer` 和 `/api/chats/{id}/user-messages` 返回 404。反向组合通过所测流程也不能保证旧 Console 具备新版功能。b3 仅在实验中复用 b2 依赖集，缺少正式依赖锁，`_app.py` 摘要也不符合当前桌面绑定校验。未将 b3 纳入随包适配或推荐版本。

当日核对 #8719 仍开放，头为 `db4966531660d4738a44678cee94f9eac9d0e6d4`。保留 PR 的原生子路径实现，叠加 6 份 fnOS 后端文件后，纯 PR Console 可登录，但清除预览 Cookie 并刷新时没有调用 `/api/auth/preview-session`。再叠加 12 份前端运行源码后，上述流程通过。这组差异仅作迁移起点，仍需构建 Console，不能据此推算 FPK 缩减量。登录后 `DELETE /api/hub/pawapps/sessions` 返回 401 在未改动的官方 b3 根路径也可复现，作为上游既有现象单独记录。

### 2026-12-12 三版调试候选

在上述交叉实验之后，隔离副本用 `patches/verified-version` 指定 b3，用 `patches/retained-versions` 保留 post1 和 b2。b3 的源码提交为 `daf4fbcc6ebaf3936bdf51ccac465cd2aa51932d`，单独锁定官方 wheel，补齐桌面绑定文件校验并构建同版 Console。两版 beta 均需手动选择。主项目出货配置未随实验变更。

- 无签名包 `build/validation/compat-231b3/delivery/output/qwenpaw-1.6.8-x86-debug.fpk` 沿用副本版本元数据，63,987,227 字节，SHA256 `d2fa8a80b682f391ac3b65b4543df9f2a1ec988ad450e3b0088fcbd39d4b7433`。包内 supervisor SHA256 `fb0391269f7f2b8584999931ddc42696d38987ada8f19a277a4c538cad152d5e`。三版安装清单共 3,075 个文件。包内仅省去能从同版 gzip 还原的 Console 原件，安装时按清单验证还原内容。
- 隔离环境用包内程序和三版真实内核验证 post1 → b3 → b2 → b3，逐版核对原生账号、绑定、会话、版本与文件摘要。重启后绑定仍在。损坏临时副本中的 `index.html.gz` 后安装失败，原环境、版本钉和数据保留。日志见 `build/validation/compat-231b3/logs/b3-final-install.log`。
- 该候选未在真实 NAS、手机或外层 TLS 反代验收，未验证在线推理或语音，未签名或发布。

### 准备候选源码

在候选根目录运行下面的命令。`UPSTREAM` 指向含目标提交及其源码树的上游 Git 仓库，输出目录必须尚不存在。

```bash
python3 -B scripts/prepare-base-path-source.py --repository "$UPSTREAM" \
  --version 2.3.1.post1 --output build/validation/post1-source
```

`--candidate-commit` 与 `--version` 互斥。候选移植默认选正式版，需要沿用其它随包保留版本补丁时显式传 `--from-version 2.3.1`。候选模式校验所选补丁摘要，对无上下文插入额外核对原文件摘要，冲突时不留下候选目录。结果排除基线的四份依赖文件，仅供移植验证。按 `--version 2.3.0.post1` 重建旧版时，脚本会校验摘要并从同版载荷补齐历史源码补丁缺少的四份依赖文件和三份鉴权文件。

### 正式发行后的切换条件

1. 启动、Gateway 转发和安装健康探针共用 [runtime.rs](../supervisor/src/runtime.rs) 的 `web_base_path`。`2.3.1.post1` 上游已原生合入 PR #8719 子路径能力；随包适配仍按已安装补丁标记启用 `web_base_path`（`/app/qwenpaw/web`），由启动链路向上游传入 `QWENPAW_BASE_PATH`，网关在该前缀非空时关闭字符串重写并转发前缀路径，核对深链、静态资源和 API 的前缀只出现一次。未走随包适配的其它版本沿用各自既有路径。
2. 验证**登录与桌面入口**时，核对 [entry_login.rs](../supervisor/src/entry_login.rs) 的完整文件集合及私有 UDS。确认已有桌面绑定重启后可用，回归独立反代原生登录、预览 Cookie 恢复、失效会话与密码恢复，确认匿名业务 API 拒绝访问。
3. 通过 [install/](../supervisor/src/install/mod.rs) 的**安装与恢复事务**验证新 wheel、哈希锁、重启健康与精确版本。失败时须恢复旧 venv、pin 和服务，平台回环版本探测仍正确。

官方接口未变时复用这些兼容回归；仅在原生能力或 fnOS 行为变化时修改适配。Data 插件、Chrome 扩展安装器和真实语音不因 PR 跟进自动纳入 FPK。

历史首发及平台证据见[首发记录](store-submission-1.6.0.md)、[平台验证](platform-validation-2026-11-03.md)和 [Gateway 迁移记录](unified-gateway-migration-plan.md)。旧候选路径只作历史审计，不保证本地产物仍保留。
