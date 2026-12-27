# AGENTS.md

## 项目概述

QwenPaw for fnOS 是将 QwenPaw 部署到飞牛 NAS 的轻量外壳包。Rust 负责安装、升级、配置、进程监管和管理控制台；QwenPaw 内核及其 Python/Node 运行依赖按需安装。

生产 Web 主线为 `fnOS 统一网关 → Rust Gateway / Socket → QwenPaw Web`。生命周期回调是转发固定子命令的薄入口，生产 CGI 已退役。

外壳与内核版本双轨：外壳升级保留内核版本钉，不隐式升级或降级内核。环境缺损或适配补丁变化时，按原版本钉经既有事务恢复或更新。

## 当前状态与阅读顺序

- 用户已确认 **1.8.0 已上架**（2026-12-19 确认），1.7.0 已下架。1.7.0 更新日志汇总 1.6.8–1.7.0。1.6.0 为首个发布版本，1.6.5 已发布，1.6.8 更新已撤回，1.6.9 已合并。应用中心状态以实际送审和发布记录为准。
- 开发版本以 `manifest` 为准；展示名称为 `QwenPaw`，应用标识为 `qwenpaw`，沿用安装目录、共享根和 Gateway 前缀。
- 管理层工作前先读[当前交接](docs/session-handoff-2026-11-04.md)、[管理契约](docs/management-contract-inventory.md)和[架构与验证](docs/management-refactor-plan.md)，再核对当前源码与工作树。送审物料、摘要及验证范围集中记在交接文档，不在此追加候选流水账。
- 用户可见文案只描述可核对的事实和操作后果。`adapted_versions` 标记返回列表中的随包适配版本；旧单版本字段仅作兼容。`recommended_version` 负责默认选择，预发布版不得因补丁匹配而推荐或预选。补丁匹配不代表认证或稳定性保证，不承诺镜像速度、安装耗时或数据恢复结果。

## 协作与工作区边界

- 先运行 `git status --short`，保留用户及前序会话的未提交修改，不用 reset、checkout 或 clean 覆盖。
- 主会话编写代码和回归用例并执行核心测试。子代理仅在获得授权时用于探索、讨论、独立测试及复测，不代写或修改代码。
- 不在工作区外创建目录。测试前确认临时目录、缓存、截图和构建输出位置；无法隔离的检查不运行，也不报告通过。
- 上游内核按需手动适配。只有明确要求跟进时才准备目标版本。仓库无定时查新任务，也不自动建单或改写版本钉和载荷。外壳升级和日常 CI 只验证已有适配。上游 PR 与本地适配分开处理。
- 正式基线读 [`patches/verified-version`](patches/verified-version)，额外兼容版本读 [`patches/retained-versions`](patches/retained-versions)。Beta 不随包适配、不推荐、不预选；手动选择走非随包路径。`python3 -B scripts/shipping_patch.py` 列出完整随包清单，历史目录不能作为出货依据。手动跟进参见[PR 8719 合入后的内核适配](docs/session-handoff-2026-11-04.md#pr-8719-合入后的内核适配)。
- 不自动 commit、push、tag、发布或部署；不执行真实卸载、删除用户数据或修改真实 NAS 服务。

## 项目专用 skill

- [qwenpaw-cleanup-review](.agents/skills/qwenpaw-cleanup-review/SKILL.md) 用于代码清理、竞态审查、回归有效性、CI 和项目指引维护。按需查阅[模块地图](.agents/skills/qwenpaw-cleanup-review/references/module-map.md)和[验证参考](.agents/skills/qwenpaw-cleanup-review/references/validation.md)。只要求审查时不自动修改代码。
- 客户端未注册名称时可直接读取该文件遵循流程；skill 不扩大用户授权范围，也不替代项目契约。

## 工程边界

- Rust 是唯一系统管理核心；TypeScript 用于前端、客户端协议及工程工具。不另建 Node 管理服务或第二套安装、配置、恢复实现；保持单 crate 与现有模块主线。
- fnOS `cmd/*` 只定位原生程序、传递固定子命令并 `exec`。业务判断、配置写入、联网、安装编排和进程清扫统一进入 Rust。
- upgrade/uninstall 只执行 cmd sibling `qwenpaw-supervisor`，接受 root 或当前回调用户属主；root 回调仍只接受 root 属主。不可用即失败关闭、退出 127，不恢复持久 helper、target fallback 或 CGI/action 回退。不能仅用 `-O` 排除合法 root 文件。只有升级向导 `upgrade_init` 保留既有的同目录优先、旧 target 兼容查找，两处均按同一属主规则核验。
- 工程侧 Python/Shell 可保留，但不得进入生产管理业务链路。受管运行时只经 `RuntimeAdapter` 以固定 argv 调用 venv、pip、QwenPaw CLI 和限定探针，不把管理 JSON、联网或版本策略藏进 `python -c`。
- HTTP 与私有控制通道共用传输无关的 `ManagementCore`；Gateway UDS、管理回环 HTTP、私有控制 UDS 的用途及身份边界分开。
- 最低 `os_min_version=1.2.1200`；安装向导的可选工作目录使用该版本支持的 `type=file`、`directory=true` 控件。不得公开内部管理端口。
- Web 基线为 Chrome/Edge 111、Firefox 114、Safari 16.4，与 Vite 8 Baseline 对齐；保留已知兼容问题的局部兜底，新增现代特性需评估关键流程降级，不维护旧设备专用包或通用 polyfill。

## 目录与职责

| 路径 | 职责 |
|---|---|
| `manifest` | FPK 版本和应用元数据来源 |
| `cmd/`、`wizard/`、`config/` | 平台薄入口、向导、权限及资源声明 |
| `supervisor/` | Rust 管理核心、生命周期、配置和安装事务 |
| `supervisor/src/api/`、`install/` | 按职责拆分的 API 与安装编排，不合回单体文件 |
| `app/ui/` | 两个桌面入口的 Gateway 配置与图标 |
| `web/src/` | Vue 3 + TypeScript 源码，Vite 预编译自包含控制台 |
| `patches/` | 分版本适配载荷、源码补丁、哈希锁及清单 |
| `scripts/`、`tools/` | 回归、构建、版本同步、审计及打包工具 |
| `docs/` | 当前契约、交接及注明范围的历史证据 |

`web/dist/`、`app/www/`、`app/bin/`、`build/`、`supervisor/target/`、`web/node_modules/` 为生成物，不手工编辑或混入提交。清理不得删除当前送审物料、源码测试或必需工具链。

## 开发命令

常用构建入口见 [README](README.md#开发与构建)。先按[验证参考](.agents/skills/qwenpaw-cleanup-review/references/validation.md)准备隔离环境，再从主仓根目录运行相应检查。依赖遵循锁文件。

- 仓库检查用 `bash scripts/preflight.sh`、`STRICT_CI=1 bash scripts/lint.sh` 和 `python3 -B scripts/gen-audit.py --check`。preflight 已含版本一致性检查。
- 浏览器行为测试用 `STRICT_CI=1` 并设置工作区内的 `QWENPAW_UI_ARTIFACT_DIR`。`test:e2e` 和 `test:e2e:gateway` 是同一入口，WebKit 单独验证。
- 管理 API 使用普通 release，SIGKILL 恢复使用独立 test-hooks 监督者与普通测试运行时。二者均需隔离目录和进程。SIGKILL 不等于断电验证。
- 日常打包显式使用 `FPK_MODE=debug bash build.sh`。脚本默认走签名模式，仅在明确要求签名时按[本机签名](README.md#本机签名)执行，分开存放调试包和签名包。

## 跨层变更与验证

- 按可独立验证的行为拆分改动，明确受影响行为与不变量，再选已有用例；有相关覆盖缺口才新增。测试结果须验证对外行为，不只检查 import、名称、文件形状或固定成功替身。
- 不因重构机械扩大测试；纯文档改动检查内容、引用和清单一致性即可。代码变更先跑受影响用例；合并前完整 CI 与交付门禁按改动和发布范围执行，局部通过不代替包级或平台验证。
- Rust 变更至少运行对应 `cargo test --locked`，涉及全部 target 或交付时运行严格 Clippy。Shell 变更运行语法与综合 lint；保留门禁脚本收集失败后统一退出的模式，不盲目加 `set -e`。
- `/status` 首帧不等版本探测；安装或恢复后须在明确时限内确认实际版本，不能只检查 HTTP 成功。浏览器只允许同一条已建立 SSE 因预期切页取消，不按 URL 批量忽略新请求失败。
- 测试从隔离环境启动，按场景显式设置 `TRIM_*` 和 `wizard_*`，不得继承宿主的升级状态、目录或向导值。核验受管内核归属时使用工作目录、测试控制目录及进程身份，不依赖飞牛回调变量。
- 平台前置失败、端口不可用、就绪超时及未触发注入点均使测试失败。记录二进制来源与摘要；目录隔离不等于 `/proc` 隔离。发信号前登记核验目标身份，健康端点由替身自身持有，清理后无关哨兵仍存活。
- 先查失败任务的首个断言、期望与实际值；修复后先复跑原失败用例，不靠自动重试、随意延时或跳过换取通过。区分通过、失败、未运行和条件跳过。
- [CI](.github/workflows/ci.yml) 的 `validate`、`web`、`gateway`、`rust`、`runtime` 独立报告。全部通过后 `candidate` 才构建、审计和上传无签名 FPK，保留 14 天。CI 不签名、不发布。保留各项的失败阻断和独立反馈，不为节约运行时间跳过行为检查。
- 正式包在作者本机签名，经审计、验签及对应真机验收后提交开发者中心。`developer.key` 不进入仓库、GitHub Secrets、Actions、Issue、聊天、截图或 FPK；泄露须注销重签。证书可公开。

## 版本与更新日志

- 修改版本以 `manifest` 为起点，使用 `scripts/sync-version.py` 同步并 `--check`。文件清单变化时生成 `AUDIT_REPORT.md` 并核对。
- **按实际发布批次写日志**：多个未发布版本合并发布时，只累计这批未发布变更；单版本发布只写本版，不重复已发布历史。适用于 manifest changelog、安装包说明及对外版本说明。发布状态以实际记录或用户确认为准，构建、签名、测试或送审不等于发布。
- 每个新功能递增基础版本最后一段，其修复/测试从 `-1` 顺延；阶段性更新递增中间段并归零末段。不无意义增加修复号，不把多个无关功能塞进一版。历史版本不回改。
- 正式 tag、manifest、README 版本及 FPK 文件名使用一致的 `x.y.z`；`-N` 仅用于预发布/测试包。Cargo 可保留独立 SemVer 预发布后缀，由版本脚本校验主干及锁文件。

## 必须保持的运行时不变量

### 事务与恢复

- 内核安装在独立 staging venv 完成健康、精确版本和持久化提交决定；版本钉与提交状态一致。
- 未提交失败先停新实例，再恢复环境与版本钉，最后恢复旧服务；已提交事务完成新环境收尾。安全收尾前不释放互斥，恢复失败保留证据并阻断启动和变更。
- 端口、日志级别、镜像及桌面入口变更走统一事务；状态查询不得写配置。程序环境回滚不等于用户数据回滚，完整删除不可回滚，不改变上游数据格式。

### 进程与并发

- 启停、重启、安装、卸载、配置和版本钉修改互斥，冲突如实返回 409。停止覆盖进程组及后代，监督者关闭期间禁止新启动并等待在途事务安全收尾。
- 发信号前核验 PID、starttime 和身份；锁 FD 不泄漏给子进程，保持固定锁顺序及有界等待。
- 安装归属由受理序号与监督者实例共同确认；响应丢失不猜成功、不重复提交。合法 `seq + instance` 可恢复轮询。

### 鉴权与平台安全

- 独立 Web 端口只提供 HTTP，内网直连使用实际反代端口；HTTPS 由用户在外层反向代理配置 TLS 证书，以 HTTP 回源到独立反代，不能改指内核或管理端口。
- 独立反代只用原生鉴权，不读写旧反代密码文件、不接受旧会话、不授予桌面绑定身份。首次注册仅由 fnOS 管理员网关注入 supervisor 持有的 0600 一次性密钥；独立 TCP 和普通回环不能抢注。
- 公网配置及每次转发实时要求上游鉴权启用且已注册；未初始化、关闭或未知均失败关闭，不用展示缓存放行。回环反代和 fnOS 管理入口不经过该公网门禁。
- Console 页面与随包图片仅按明确路径允许 GET/HEAD；业务 API、未知路径及写请求仍鉴权。Python 载荷与 Rust 预检规则必须一致。
- 新密码采用参数化 scrypt；旧 SHA-256 仅在验证成功后迁移。密码恢复支持已知记录格式且轮换原生签名密钥，不清空账号。
- 登录 IP 信任只限已核验私有通道中的受管 scope，不全局信任 X-Forwarded-For。保留 IP 限速与账号有界退避，不因同名失败长期锁死正确密码。
- 普通 HTTP API 不接受查询 Token；预览仅用限定路径的 HttpOnly、SameSite=Strict Cookie。SSE 与 WebSocket 升级保留兼容例外，不表示外壳支持 WebSocket 代理。
- 管理写操作保留管理员、CSRF、方法和来源检查，未知路由 404；上游代理按自身契约处理授权，不套用管理 CSRF。
- 输入不拼接 Shell；外部命令使用固定 argv。新源配置及安装仅用 HTTPS；旧 HTTP 记录仅可读/查询，安装前迁移。
- 随包 2.3.1.post1/2.3.1/2.3.0.post1 安装校验各自补丁清单、bootstrap 与完整依赖锁，精确版本及制品哈希必须匹配，缺失不降级。其他版本（含不再随包适配的 2.3.1b2、2.3.1b3 等 beta）只锁引导安装器，不宣称依赖全锁。uv 使用复制模式与新受管缓存，保留旧缓存；未知补丁内容拒绝覆盖。
- 管理端口与内核端口分离：`SUPERVISOR_PORT` 未设置、为空或为 `0` 时内部管理直接绑定动态回环 `127.0.0.1:0`（不回读落盘端口作为绑定目标）；为合法 `1024–65535` 时严格固定绑定，占用失败不退避并明确报出端口与占用原因；其他非空非法值在启动时写明非法值与合法范围并以退出码 2 失败关闭。启动持实例锁后先删除旧 `var/supervisor-port` 避免窗口误读上一实例端口，绑定后先原子写 0600 `var/supervisor-port`（实际管理端口 M）再开放自启动、Gateway UDS、私有控制 UDS 与 HTTP；`core.supervisor_port`、`current_listen_port`、健康检查、就绪探测与 `doctor --json` 的 `manager.port`（未就绪为 `null`）均使用实际 M，端口为 0 时就绪探测直接判未就绪，浏览器 `/status` 不公开管理端口。内核回环用户偏好存 `var/service_port`（`0` 自动或 1024–65535 固定），显式来源标记存 `var/service_port_mode`（`fixed:X`/`auto:0` 与数值匹配才构成证明，两文件同属设置事务 journal）；`TRIM_SERVICE_PORT` 不作为内核端口来源也不进入管理子进程环境保留白名单，`config_init` 只输出 `wizard_port` 与 `wizard_log_level`、不回灌 `service_port`。无 `fixed:18091` 证明的遗留偏好 `18091` 自动迁移为偏好 `0`；显式 `fixed` 偏好（含显式 18091 与固定 X）及当前日志级别在外壳升级和重启时保留：升级向导无端口/日志级别字段，平台向 `UPGRADE` 回调注入的持久化 `wizard_port`/`wizard_log_level`（含非空 `"0"` 与安装向导旧值）不作为升级输入，`install_callback` 在 `UPGRADE` 下提交空设置补丁（保持管理进程启动与交接流程）且不覆盖端口偏好与日志级别；非升级安装/重装向导的显式端口与日志级别仍正常应用。`kernel.spawn` 只把实际运行端口 P 写入 0600 `var/kernel_port_actual` 并更新内存端口、绝不覆盖偏好文件；固定偏好被占用时自动回退到空闲 P 并在 `qwenpaw.log`、`supervisor.log` 与设置响应 message 明示原端口与回退端口 P，其余读取方（`/status` `port`、反代上游、健康检查、HTTP/UDS settings 响应）均使用实际运行端口 P。端口范围、管理端口冲突、内核端口冲突由共享纯校验拆为 `invalid_port_range`、`supervisor_port_in_use`、`kernel_port_in_use` 与全角中文文案；只读 `GET /port/check` 供前端确认框前预检（不写盘、不拿写锁、需 token），不在 `/status` 暴露管理端口。可识别旧监督者不得当外部冲突绕开，只收尾唯一且身份一致的实例。
- 删除限制于校验后的 `TRIM_*` 应用根，禁止 `/vol*` 全局删除或递归改变用户 ACL。敏感和事务文件保持最小权限及原子写。
- 常驻 `serve` 在读配置或写盘前拒绝 euid 0；平台须按 package 用户契约启动，不以主动降权替代身份验证。
- Release/FPK 排除 test-hooks 与测试 peer override；故障注入只在测试构建，包审计拒绝相应标记。打包使用白名单 staging，不复用构建失败后的陈旧程序；生命周期入口及工具执行位属于发布契约。

## 文档与交付

- [README](README.md)：用户功能、安装升级及当前版本说明。
- [管理契约](docs/management-contract-inventory.md)：现行接口、鉴权和客户端行为。
- [架构与验证](docs/management-refactor-plan.md)：模块边界、事务矩阵及分层验证。
- [当前交接](docs/session-handoff-2026-11-04.md)：发布状态、送审物料、验证证据和待验项。
- [Gateway 迁移记录](docs/unified-gateway-migration-plan.md)、[平台证据](docs/platform-validation-2026-11-03.md)、[首发记录](docs/store-submission-1.6.0.md)：按各自历史版本范围引用。
- `docs/backend-design.md` 为历史提案，不作为当前实现依据。

交付只报告实际检查及其环境、物料和限制。历史结果、源码通过或已送审不能代替当前 FPK 的真机证据。fnOS logout 后旧会话仍有效是用户接受的已知平台问题，不宣称已撤销或已修复。
