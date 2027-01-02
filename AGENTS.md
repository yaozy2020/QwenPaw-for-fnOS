# QwenPaw for fnOS 开发指引

`qwenpaw` 是轻量 FPK。外壳版本看 `manifest`，内核和 Python/Node 依赖按需安装。外壳升级保留内核版本钉；组件变化走原版本事务，受信的同锁补丁增量复用依赖。x86 最低 fnOS `1.2.1200`，ARM64 调试包最低 `1.2.1102`，沿用现有安装目录、共享根和 Gateway 前缀。

## 从任务入口查起

复用本轮工作树状态，首次进入或基线变化时查 `git status --short --branch`，保留已有改动。先定位用户操作和预期结果，只读对应章节与源码；跨层再查调用方和测试。

| 任务 | 入口与依据 |
|---|---|
| 控制台、任务状态 | `web/src/`、`app/ui/` → [状态、导航和任务](docs/management-contract-inventory.md#管理台状态导航和任务) |
| API、网关、登录 | `supervisor/src/api/`、`gateway/` → [管理核心](docs/management-contract-inventory.md#入口与管理核心)、[鉴权与独立反代](docs/management-contract-inventory.md#原生鉴权与独立反代) |
| 设置、端口、安装、生命周期 | `cmd/`、`wizard/`、`config/` → `supervisor/src/`；[配置与安装](docs/management-contract-inventory.md#配置安装与适配载荷)、[事务与恢复](docs/management-refactor-plan.md#事务边界) |
| 清理、竞态、CI、指引维护 | 工作区优先用 `fpk-cleanup-review`；独立仓用[专项入口](.agents/skills/qwenpaw-cleanup-review/SKILL.md)，二选一。查位置用[模块地图](.agents/skills/qwenpaw-cleanup-review/references/module-map.md)，查命令用[验证参考](.agents/skills/qwenpaw-cleanup-review/references/validation.md) |
| 接续、送审、历史证据 | 按版本定位[交接](docs/session-handoff-2026-11-04.md)；发布以[发布记录](docs/session-handoff-2026-11-04.md#发布状态与日志规则)或用户确认为准。候选包、摘要、实测与待验只记交接 |

主会话编写代码与用例、执行核心测试。获授权的子代理只做探索、讨论、独立测试或复测。提交、推送、打标签、签名、发布和部署须明确授权。禁止真实卸载、删除用户数据或修改真实 NAS 服务。生成的 `web/dist/`、`app/www/`、`app/bin/`、`build/`、`supervisor/target/` 和依赖不手改、不提交；清理保留送审物料、测试和工具链。

## 验证：先选场景，再补交付检查

- 纯文档核对差异、链接、命令与清单。清单变化才用 `python3 -B scripts/gen-audit.py` 重生成 `AUDIT_REPORT.md` 并加 `--check` 复核。
- 代码按[风险选测](docs/management-refactor-plan.md#按风险选择验证)，先复现再修复，用原入口验结果。只补缺失的行为断言。通过的综合检查已覆盖相同输入、环境和场景时复用。失败先核对前置条件、首个断言和实际值，再复跑原场景；不以重试、延时或跳过换通过。
- Rust 至少跑对应 `cargo test --locked`（`supervisor/`），跨 target 或交付加严格 Clippy。Shell 跑语法检查和 `STRICT_CI=1 bash scripts/lint.sh`，保留收集失败后统一退出的语义。仓库检查 `bash scripts/preflight.sh` 已含版本一致性，lint 与审计报告另验。
- Web 用 `web/test/` 对应用例；浏览器用 `STRICT_CI=1` 和隔离的 `QWENPAW_UI_ARTIFACT_DIR`。`test:e2e` 与 `test:e2e:gateway` 选一，WebKit 另验。只允许预期切页取消那条已建立的 SSE。以 root 运行 Gateway 夹具时，隔离环境须同时映射 UID/GID 0 和 1000；安装用例按实际运行时空间预检准备临时卷。
- x86 调试包用 `FPK_MODE=debug bash build.sh`，ARM64 仅用 `FPK_PLATFORM=arm FPK_MODE=debug bash build.sh`，均执行 preflight 和包审计。ARM64 仅在暂存目录生成清单与依赖锁，复审时同样指定 `FPK_PLATFORM=arm`。x86 脚本默认签名，仅授权后按[本机签名](README.md#本机签名)执行，调试包和签名包分放。`developer.key` 仅留作者本机受控位置，禁止入库、上传、入包或出现在日志、截图和聊天中；泄露须注销重签。
- 合并前 [CI](.github/workflows/ci.yml) 的 `validate`、`web`、`gateway`、`rust`、`runtime` 分别阻断失败；`gateway` 分别运行严格 Chromium、WebKit。全部通过才由 `candidate` 同批构建、审计、比较并分架构上传无签名包及验收材料（14 天）。本地用 `bash .github/candidate.sh qwenpaw <新目录>`，按 README 用 `.github/fnos_candidate.py gate` 分架构检查缺项。正式包须本机签名、审计、验签和对应真机验收。报告区分通过、失败、条件跳过与未运行。

**测试隔离**：按验证参考在工作区内准备临时目录、缓存和输出，依赖按锁文件安装。显式设置 `TRIM_*`、`wizard_*`，不继承宿主状态。涉及信号或身份须隔离进程、挂载与网络；用工作目录、测试控制目录及进程身份认领实例，发信号前登记核验，替身自持健康端点，清理后无关哨兵存活。管理 API 用普通 release；SIGKILL 用独立 test-hooks 监督者和普通测试运行时，记录来源与摘要，断电另验。无法隔离则停下说明；前置失败、端口不可用、就绪超时、未触发注入点均判失败。

- 成品静态切换与回退用 `python3 -B scripts/test-builtin-console.py <FPK> <包SHA256>`；仅跨架构切换可加 `--runner <qemu-aarch64-static绝对路径>`。另在目标架构 Linux 内用 `--migration` 跑成品升级回调与重复迁移。两种模式均由隔离 PID 1 驱动直启非 root 子进程，使用 `supervisor/target/release/qwenpaw-test-runtime` 健康替身（与运行脚本的系统同架构）。完整内核登录和两入口离线验收另跑。

## 必守契约

- Rust 单 crate 是唯一管理核心。`cmd/*` 只定位原生程序、传固定子命令并 `exec`。不恢复 CGI、持久 helper 或并行管理服务。运行时仅经 `RuntimeAdapter` 以固定 argv 调用；不拼 Shell，不把管理逻辑放进 `python -c`。HTTP 与控制通道共用 `ManagementCore`，网关 UDS、管理回环、私有控制 UDS 分开鉴权。
- `serve` 在读配置、写盘前拒绝 root。升级/卸载仅执行 `cmd` 同目录监督者，限 root 或当前回调用户属主，root 回调只接受 root；失败退出 127。仅 `upgrade_init` 可按同一属主规则兼容旧 target。删除限已核验的 `TRIM_*` 应用根，禁止全卷删除或递归改用户 ACL。敏感及事务文件最小权限、原子写入。
- 生命周期、安装、配置与版本钉变更互斥，冲突 409；固定锁序、有界等待、锁 FD 不继承。关闭时拒绝新启动，等待事务收尾。发信号核验 PID、starttime、程序身份，停止覆盖进程组及后代。管理页安装按确认时的 `seq + instance` 在操作锁内校验基准，写前保存预期序号、实例和 `request_id`。响应丢失仅核对原请求，匹配后才读日志；平台控制通道同样只查不重提。
- 安装先将渠道解析为精确版本，重试复用 `resolved_version`。核验随包补丁、平台锁、Python 并准备独立 staging venv 后再停服。事务 v2 分开保存原环境、原运行状态和目标运行意图。仅私有平台回调可传 `platform_start`，区分临时禁启与原本停机。所有安装核验实装版本和已绑定入口能力；首装、运行中更新和平台要求启动时须在同一截止时间内确认实际版本和默认 Agent 已激活；停机更新离线核验，首启补验。随包三版通过只读探测返回 `fnos_core_ready`，旧协议检查 `/api/healthz` 的 `status` 和 `agents_loaded`；可选 SDK 文件状态独立报告。安装按 CPU、cgroup、内存、swap、磁盘余量限制并发和阶段时间，记录树 RSS 峰值，超时走失败回滚并保留恢复时间。未提交先停新实例、恢复环境和版本钉、按意图恢复服务；已提交补钉并完成清理。取消和关闭持久化停机意图，恢复失败保留证据并阻断启动与变更。配置统一走事务，查询只读。环境回滚不回滚业务数据，完整删除不可逆。
- 管理端口仅回环，默认动态，显式固定冲突失败；内核分开保存偏好、显式来源和实际端口，占用时明示回退，升级保留显式偏好与日志级别。修改时必查上表端口契约（含遗留 18091、升级回调、`/port/check`）。`/status` 不暴露管理端口，首帧不等版本探测；安装或恢复后限时核对实际版本。
- 管理写操作校验管理员、CSRF、方法和来源，未知路由 404。独立反代仅用原生鉴权，外层 HTTPS 回源独立 HTTP 端口；首次注册密钥仅由管理员网关一次性注入。仅管理员网关同源注册或登录成功后，经内核私有通道核验本次原生会话归属，持操作锁自动绑定，保留已有绑定。公网配置及每次转发实时要求已启用鉴权且完成注册，未知拒绝。Console 静态白名单仅 GET/HEAD，Python 与 Rust 一致。普通 API 禁查询 Token；预览 Cookie 限路径、HttpOnly、SameSite=Strict。fnOS 退出后旧会话仍可能有效。
- 新密码参数化 scrypt，旧 SHA-256 验证成功才迁移；恢复轮换签名密钥、保留账号。只信已核验私有通道的受管 IP，保留 IP 限速与账号有界退避。新源和安装仅 HTTPS。Release/FPK 用白名单 staging，拒绝陈旧二进制、test-hooks 与测试 peer override，核对执行位。

## 适配与版本

- 平台、交付工具锁定本仓 `scripts/fnos_platform.py`、`supervisor/src/target_profile.rs`、`scripts/fnos-platform.lock` 与 `scripts/fnos_{profile,receipt}.py`。两种构建均内置 `fnos-inventory.json` 并输出 `.fpk.receipt.json`，离线复核执行 `python3 -B scripts/fnos_receipt.py verify <包> <可信回执SHA256>`。运行时用 `RuntimeResolver` 每次按注册目标和各卷套件生成计划，安装、重启和配置切换先核验解释器、架构及动态库。手动环境检测在 4 秒总预算内将 `pip` 与其余工具分开探测，最多同时运行两条版本命令；回归要覆盖低速 `pip`、超时回收与固定返回顺序。
- `python3 -B scripts/target_locks.py` 离线核查三版双架构摘要和 CPython 3.12 文件；`--wheelhouse <目录> --download` 下载并核验，`scripts/test-target-locks.py <目录> --platform x86|arm` 需对应平台的 Python 3.12。仅更新审核来源时用 `--refresh <新元数据目录>` 并复核 `cp312-sources.json`。两项源码包用 bootstrap 锁定构建工具。`python3 -B scripts/shipping_patch.py` 从 `patches/verified-version` 与 `patches/retained-versions` 列出随包版本，逐版核对清单、引导、完整依赖锁、精确版本和哈希，缺失拒绝。其他版本仅锁引导；uv 复制模式使用新受管缓存并保留旧缓存。`venv/.qwenpaw-components.json` 对依赖、后端、入口、官方 Console 与内置前端分别记录指纹；环境回执的文件表只约束受管运行时，兼容旧表含 `console/` 的环境。复用前核验实装和双锁，后端更新用独立副本整组提交。升级回调对已运行内核立即首探；健康检查核验存储对象指纹，不展开成对的 gzip。安装停服前完整验证，单事务按压缩摘要复用匿名文件内的解压结果；复用时核对内容，写入前核对源身份，损坏或替换即拒绝。三个随包版本的官方页从锁定提交重放源码补丁构建；禁止页面自动查询 PyPI 或拉取外部默认图标，更新入口、资源哈希、预压缩和历史清单后运行 `python3 -B scripts/test-shipping-console.py`。官方页按版本与内容摘要独立发布至 `var/official-console/`，启动时按实装入口协议复核候选和历史目录，纯静态更新不切 venv、不写版本钉、不调用 pip/uv。未知补丁拒绝覆盖。仅明确要求时[手动跟进上游](docs/session-handoff-2026-11-04.md#pr-8719-合入后的内核适配)，与上游 PR 分开处理。
- 可选 dsh-web 由独立仓构建。`vendor/dsh-web/` 固定构建中间件、回执和审核清单；换版复核源快照、依赖许可及兼容范围，再更新 `scripts/shipping_console.py` 的审核摘要。两架构只分发相同的只读静态资源、清单与许可。`/console-addon` 仅管理员按 `revision` 保存选择，下次内核启动生效。选择与启动校验真实注册、实装版本、入口协议和资源摘要，失败回退官方。旧包只作迁移比对，禁止运行时上传或随包复制私有仓及凭据。
- 文案只写可核实行为与后果。`adapted_versions` 仅标注随包适配，`recommended_version` 决定默认选择。Beta 不随包、不推荐、不预选。Web 基线 Chrome/Edge 111、Firefox 114、Safari 16.4；保留局部兼容。工作目录向导用 `type=file`、`directory=true`。
- 新功能递增基础版本末段，修复/测试用 `-1` 起的序号，阶段更新递增中段并归零末段。正式 tag、manifest、README、FPK 统一 `x.y.z`，Cargo 允许独立预发布后缀。改 `manifest` 后用 `python3 -B scripts/sync-version.py` 同步并校验。按实际发布批次累计未发布变化，不回改历史。
