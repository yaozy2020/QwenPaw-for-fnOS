# 管理层现行契约

本文对应 1.8.5 工作树，记录接口和运行行为。发布状态、送审包与已执行验证见[当前交接](session-handoff-2026-11-04.md)，架构与测试选择见[架构与验证](management-refactor-plan.md)。历史方案不作为现行契约。

## 入口与管理核心

| 入口 / 模块 | 契约 |
|---|---|
| `cmd/main`、`cmd/*_callback` | 定位原生程序并 exec 固定 `service` / `platform` 子命令，Rust 校验向导参数及处理业务 |
| `ManagementCore` | HTTP、Gateway 和私有控制共用操作互斥、恢复门禁、安装与配置规则 |
| `qwenpaw.console` | `/app/qwenpaw/` 管理控制台 |
| `qwenpaw.main` | `/app/qwenpaw/web/` 上游 Console，与管理台共用 `gatewayPrefix=/app/qwenpaw`、`gatewaySocket=app.sock` |
| 管理回环 HTTP | 本机管理兼容入口，不因携带 X-Trim 头获得 Gateway 身份 |
| `supervisor-control.sock` | 0600 私有平台控制，SO_PEERCRED 核验 peer UID，不接受浏览器身份 |

生产管理 Web 为 Gateway-only，CGI、action fallback 和旧业务 Shell 已退役。常驻 `serve` 在读取配置或写盘前拒绝 euid 0，由 fnOS package 用户运行。

升级向导 `upgrade_init` 优先使用候选包同目录程序，保留旧向导的 target 查找顺序，两处均接受 root 或当前用户属主。实际 upgrade/uninstall 回调只使用 cmd sibling supervisor，接受 root 或当前回调用户属主；root 调用者仅接受 root 文件，缺失、不可执行或陌生属主退出 127，不回退 target 或持久 helper。启动提前退出时，平台错误通道只附带本次新增日志末尾最多 4 KiB，不泄露既有日志。

服务身份核验包括 PID、starttime 和可执行路径；`/proc/PID/exe` 受限时才回退完整 cmdline 并规范化比较。登记与当前目标一致则复用；无登记的 orphan 仅在所需历史证据及唯一目标身份均可核验时接管，多实例或未知身份失败关闭。健康内核不因重装被任意停止。

停服核验管理进程时，读取 `/proc` 目标返回 `ENOENT` 或 `ESRCH` 按进程已消失处理，权限和 I/O 错误不能作为退出证据。停服确认目标进程退出后，在生命周期锁内检查已有的 `supervisor.lock` 是否可独占。等待时间取 2 秒与正常停服剩余时限中的较小值。锁仍被占用时返回失败，保留已有登记与停服记录，阻止本次重启或卸载继续。

内核状态缓存失效后，同一时间只允许一次 `/proc` 扫描。扫描期间释放共享状态锁，提交时重新检查进程代次。启动、停止或切换端口后，旧扫描无法写回进程身份和 PID 文件。成功确认没有进程时，结果可复用 2 秒。扫描失败会保留原进程身份，下次查询重新发现。

面板在读取内核快照前记录鉴权缓存代次。同一代的并发查询共享一次探测，等待超时返回 `unknown`。失效后，旧请求只可使用已经刷新的有效结果，否则返回 `unknown`，不会重试旧端口。此缓存仅用于展示。

卸载在生命周期锁内核验已登记和重新发现的监督者停服结果，回收 `install.pid` 登记的安装进程，并在发送信号前收集各内核实例的进程组和后代。卸载复查允许端口记录过期，按应用 UID、venv 解释器和启动参数核验内核，按应用 UID 和继承的工作目录及入口记录标记核验脱离父进程的任务。仍有无法确认归属的 venv 进程时中止删除。完整删除允许在 `home` 已删除后重试，不凭调用者身份推定遗留进程归属。

保留数据卸载先按安装事务记录恢复，遇到冲突保留证据并返回失败。清理活动 venv、可确认的临时环境、失效的私有控制套接字、管理服务 Token 和停服记录，保留业务数据、认证、版本钉、备份、缓存、日志和锁文件。升级回调跳过这一步。

## Gateway 与代理

- Gateway UDS、管理回环 HTTP、私有控制 UDS 是不同信任边界。X-Trim 身份仅来自核验过的 Gateway，普通 TCP 和私有控制不能靠同名头获得管理员权限。
- Gateway 总连接上限 128，满额最多等待 2 秒后返回 503 和 `Retry-After: 1`；SSE 独立配额 8。
- 主 Web 保留上游路径、Authorization 和流式 SSE；桌面绑定后不把浏览器 Bearer 传给已绑定内核。上游代理不套用管理系统 CSRF，WebSocket 代理返回 501。
- PC 的「进入 Web 对话」打开新标签；fnOS App 打开全屏 iframe，由宿主返回手势/浏览器历史关闭并恢复焦点，不裸连内核端口。
- 内核未就绪时，页面入口返回带手动重新检查的轻量 503 页面；API 保持自己的响应，不返回此 HTML，不轮询伪造启动进度。
- 版本钉沿用平台的普通文件校验与解析规则，兼容旧式 `Version:` / `version:` 前缀。仅解析结果精确为 `2.3.0` / `2.2.2.post1`、挂载路径的 `DELETE /api/hub/pawapps/sessions` 上游返回 405 时，Gateway 清除格式匹配 `qwenpaw_app_<64位小写十六进制>` 的 host-only `/app/qwenpaw/web/api/` Cookie，并幂等返回 204/no-store。其他路径、方法、版本、状态及鉴权失败保持原样；只清浏览器 Cookie，不撤销上游 token。
- 管理回环 HTTP、独立反代与 Gateway 上游连接均启用 TCP_NODELAY。Rust 动态压缩（gzip，`CompressionLayer`/`Compression`）只挂在两处：独立 Web 反代整入口路由 `web_tcp_router_with_access`（`gateway.rs`）和上游 Console 转发封装 `web_proxy::forward`（`web_proxy.rs`，Gateway UDS 的 `/app/qwenpaw/web/...` 挂载路径经 `dispatch` 调用它；独立反代 TCP 的 `web_tcp_dispatch` 走 `forward_root`，由外层路由的压缩层处理）。管理回环 HTTP 与 Gateway 上的管理 API、管理台静态路由不挂这层动态压缩。两处共用 `dynamic_compression_predicate`：已知大小须不小于 1 KiB（`SizeAbove(1024)`，含 `=1024`），大小未知（如无 `Content-Length` 的流式响应）返回允许压缩；内容类型排除 `application/grpc` 前缀（例外 `application/grpc-web` 仍可压缩）、`image/` 前缀（例外 `image/svg+xml` 即 SVG 仍可压缩）和 `text/event-stream`（SSE 不压缩）；已带 `Content-Encoding` 的响应不重复压缩。

## 原生鉴权与独立反代

独立 Web 端口仅提供 HTTP，不直接支持 HTTPS，也不签发或管理 TLS 证书。可信内网可通过 `http://NAS内网地址:独立反代端口/` 访问；需要 HTTPS 时由用户自行在外层反向代理配置 TLS 证书，通过 HTTP 转发至独立 Web 端口，不能指向内核或管理端口。外层代理与独立服务同机时可回源到独立端口的回环地址。独立反代只用 QwenPaw 原生账号，不授予桌面绑定身份。旧反代 verifier 文件保留但不读写，不签发或接受旧反代会话，旧密码/切换接口已退役。

- “允许从其他设备访问”对应 `public`，控制是否仅监听回环，不是公网映射或协议切换。开启此模式时，保存配置及每次转发前实时探测 `/api/auth/status`，仅明确 `enabled:true` 且 `has_users:true` 才放行。未初始化、关闭鉴权、内核不可用或响应未知均拒绝，不复用展示缓存。回环独立反代与 fnOS 管理入口不经过该公网门禁。
- 首次注册仅由 fnOS 管理员 Gateway 授权：supervisor 生成复核 0600 `fnos-init-token`，经私有环境传给内核，并仅对已核验管理员的注册请求覆盖注入初始化头。独立 TCP、普通回环与浏览器伪造头均不能抢注；已有账号按单用户规则拒绝注册。
- 仅已验证的 fnOS 管理员 Gateway 同源 `POST /api/auth/register` 或 `/api/auth/login` 成功后尝试自动绑定。监督者持操作锁，通过核验双方进程的私有通道验证本次原生会话及账号归属。沿用 1.6.0 起的 `entry-login-default.v1`，0600 原子保存实例和用户名，不存密码或 token，不覆盖已有绑定。核验失败保留原生登录结果，绑定异常或失去原父进程时拒绝授予桌面身份。绑定后的首次跳转仍可能请求 `POST /api/auth/preview-session`，仅此请求走私有原生访客通道，由内核核验 Bearer 后签发限路径的预览 Cookie。管理端不再接收手动迁移请求；仅原生鉴权状态为 `protected` 时显示密码重置。
- Gateway 与独立端口的 Console 页面在首个脚本运行前，仅对缺少 `language` 偏好的浏览器设置 `zh`，保留原生资源路径。管理台显式选中简体中文或 English 时同步同源对话页偏好；初始化和跟随系统不覆盖已有选择。
- 原生状态探针使用内核实际 base-path。成功 HTTP 且 `enabled`、`has_users` 都为布尔值才确定状态，其余为 `unknown`；面板可缓存 5 秒，公网门禁不能使用此缓存。1.6.9 公网门禁在常驻异步运行时复用 HTTP 客户端和可用连接，每个请求单独探测，不合并并发判定；解码分块响应，限制正文 8 KiB，禁止重定向和环境代理；面板探针保留 300 毫秒时限，公网门禁响应头与正文共用 2 秒总时限。独立 TCP 的 `public` 配置开启后，所有来源请求均受门禁检查，不能通过 X-Forwarded-For 切换门禁。状态未知返回 503 `web_proxy_auth_unavailable` 与 `Retry-After: 5`，明确关闭/未注册仍为 503 `web_proxy_auth_required`；两者均禁止缓存、拒绝业务转发。公网配置接口同样区分未知与关闭/未注册：未知返回 503 `web_proxy_auth_unavailable`，确认关闭/未注册返回 409 `web_proxy_auth_required`；拒绝时保留原监听端口及访问范围，前端中英文提示且不自动重放。此修复未包含在现有 1.6.6 送审物料中。
- 旧内核兼容预检只对精确 `GET /api/config/theme` 豁免配置验证，保留登录前主题读取；其他配置读写仍要求验证。对需要会话的旧内核路径，即使无 Cookie/Bearer 也先请求 verify。仅 200、完整 JSON、`valid:true` 且用户名非空白，或精确空字符串表示上游关闭鉴权时可转发；纯空白、缺字段、验证失败或异常均拒绝。上游明确 401/403 保持拒绝状态，429/503 映射为 503，其余非 200 状态及畸形正文为 502，总时限超时为 504；不将校验服务异常转成 401，防止误清有效会话。
- 公网浏览器写请求校验 Origin 与 Host（含端口）。无 Origin 时仅兼容无 Cookie、无 Fetch Metadata 的单一 JSON 或 Bearer API 请求，其他公开写请求拒绝；外部 HTTPS 反代须保留原始 Host。回环非浏览器兼容沿用现有规则。
- 独立 TCP 只有 GET/HEAD、200 的已知哈希资产使用一年 immutable；识别 `/assets/` 及 `/app/qwenpaw/web/assets/` 下单层 Vite 文件名，八位哈希可含 `-` 和 `_`。HTML、API、预览与错误响应不使用此缓存。
- Gateway 和独立端口仅对已知内置页面及单段 `/apps/<id>` 的 GET/HEAD 统一尾斜杠，保留查询串；不扩大到图片、未知页面、API 和写请求。文件预览 URL 中已编码的 `#`、`%` 可作为文件名内容，保留原始编码、HEAD、Range 和 If-Range，不对预览内容做 Console 重写。

**Console 只读路径**：`2.3.1.post1`、`2.3.1`、`2.3.0.post1` 的原生访客通道允许明确的内置页面，以及 `/chat/*`、`/settings/*`、`/console/*`、单段 `/apps/<id>` 和 7 个随包图片，仅限 GET/HEAD。页面与图片不依赖 localStorage Bearer，页面内业务 API 继续原生鉴权；未知路径、任意插件页面、更深 App 子路径及写请求不自动放行。Rust 旧内核预检与 Python 载荷规则一致。回归从实际出货 JS 提取 38 个页面实例，清单提取失败必须报错。

**密码恢复**：`POST /kernel/admin-password` 只接受新密码，保留管理授权、CSRF 和操作互斥，经核验私有通道检查账号及桌面绑定并原子替换原生密码和签名密钥。不清空账号、不重启内核、不改飞牛会话或绑定；新记录使用参数化 scrypt，旧 SHA-256 验证成功后迁移。旧 `/kernel/reset-auth` 不再注册，历史 journal 仍恢复。收养实例返回 `native_auth_adopted_restart_required`，须先重启内核重建私有通道。

**管理 CSRF**：有效期 2 小时。通过管理员及同源校验、Cookie/提交值一致、签名正确但过期时仍返回 403、零操作，并下发替换 Cookie 与 `csrf_refreshed`；前端提示重新执行，不自动重放。缺失、错误或不匹配时不轮换。

管理变更的 Origin 只接受唯一合法 http/https 来源；管理、上游和独立 TCP 写操作均拒绝重复、非法、same-site 或 cross-site 的 Sec-Fetch-Site，缺失时仍执行各入口的既有校验。管理入口优先以唯一 X-Forwarded-Host/Proto 比较外部来源，兼容 fnOS 改写 Host。无 forwarded host 时按既有唯一 Referer 与 Origin 一致规则处理，缺失、非法或重复拒绝，日志不记录来源值。该校验不替代签名 CSRF 主防线；上游代理不套用管理 CSRF，其来源检查限制另见交接中的 H1。未知管理路由 404，方法错误 405/Allow，不开放通配 CORS。

**客户端 IP 与限速**：`2.3.1.post1` 和 `2.3.1` 仅信任核验 supervisor PID/UID 的私有 listener 所写 `fnos_managed_client_ip` scope；supervisor 剥离伪造头后注入实际 TCP 地址，直接 TCP 伪造头及全局 X-Forwarded-For 均不可信。保留 IP 失败、总频率及用户名数量限制；账号失败采用最高 30 秒的有界指数退避，正确登录清零，不因同名失败永久锁住正确密码。

**会话归属**：随包适配版本的 Console 请求封装处理 401 时，核对请求实际使用的 Authorization 与当前会话；不匹配只向调用方报告失败，不清除新凭证、不触发 Cookie 清理或登录跳转。Hub 请求同样核对 Token。启动校验分别在 `verify` 和 `preview-session` 返回后复核 Token；成功响应先读完响应体再复核，避免切页中断。Token 变化则进入可重试状态，不采信旧结果、不自动重放业务写操作。

登录或注册更换 Token 时，Console 同步保存新 Token，并等待序列化的 PawApps Cookie 清理响应及其响应体读取结束后才跳转。清理请求或读取失败不阻断登录，注销和 401 清理仍为非阻塞调用。若登录跳转已生效，重复渲染时保留当前登录页的原始目标，避免把 `/login` 再嵌套进 `redirect`。

`2.3.1.post1` 与保留的 `2.3.1` 各自使用独立构建的随包 Console，仅在运行时挂载点和当前路径都匹配 `/app/qwenpaw/web` 时启用飞牛资源复查。复查使用同源会话，拒绝重定向，移除查询和片段，资源限同源挂载点 `assets/` 下的单层 JS、MJS、CSS 文件。默认版本端点为挂载点内的 `api/version`。显式配置的其他同源 API 基址继续使用无凭据请求，跨源 API 不参与飞牛就绪检查。独立入口保留原有策略。

自动恢复在 30 秒内连续三轮核验版本 JSON、当前 HTML 和入口脚本，轮次间隔 1 秒，单次请求超时 2.5 秒。入口未变时，第三轮还要校验出错的依赖。新构建可以淘汰旧哈希资源。复查脚本或样式时，HTTP 200 仍需校验类型和正文，拒绝空白、HTML 及 `invalid token`。持续异常超时不消耗重载次数，同一构建沿用最多两次自动重载的限制。服务端鉴权策略不变。

**预览凭证**：生成的本地文件预览 URL 不附加登录 Token。普通 HTTP API 不接受任意查询 Token。文件预览使用限定 base-path 下 `/api/files/preview/` 的 HttpOnly、SameSite=Strict Cookie，HTTPS 加 Secure，并保留原生过期/撤销检查。网关仅为 `qwenpaw_preview` 补强此标记，依据已核验的网关协议或已通过来源校验的 HTTPS POST Origin；不把独立端口请求自带的转发头当作可信协议，不移除上游已有的 Secure。登录、注册、改密及已有 Bearer 会话的 `POST /api/auth/preview-session` 可建立，注销清除。SSE/WebSocket 升级保留查询 Token 兼容例外。

入口记录仅 NotFound 表示未绑定，其余 IO 错误在状态、绑定、代理和启动路径失败关闭。启动只清扫受管状态基名的精确临时后缀，不删除名称相似文件。生产包排除测试 peer override 和崩溃注入标记。

## 配置、安装与适配载荷

**架构预检**：`bash build.sh --check-supervisor aarch64` 使用 Rust `aarch64-unknown-linux-musl` 目标、`rust-lld` 与目标 musl C 编译器（可设 `CC_aarch64_unknown_linux_musl`、`AR_aarch64_unknown_linux_musl`），单独构建监督者。显式指定 `CARGO_TARGET_DIR` 可保留程序，用 `bash scripts/audit-fpk.sh --check-supervisor aarch64 <程序>` 复核架构、可执行段入口和无动态解释器。两处均可用 `x86_64` 对照。常规打包和包审计默认 x86_64（最低 `1.2.1200`）。`FPK_PLATFORM=arm FPK_MODE=debug bash build.sh` 在暂存目录生成 `platform=arm`、最低 `1.2.1102` 的调试包。复审设置同样的环境变量，核对目标 manifest、两处 ARM64 监督者和对应 release 程序的摘要。

**平台依赖锁预演**：`python3 -B scripts/target_locks.py` 离线核对三版双架构清单、引导锁和完整依赖锁。用 `--wheelhouse <目录> --download` 核实制品，两平台各用对应 CPython 3.12 执行 `scripts/test-target-locks.py <目录> --platform x86|arm`。两种打包均在暂存区生成目标锁和清单并核验成品；平台、ABI、版本和双锁摘要共同确定可复用的依赖。

- 配置经 Rust 平台模块及 ManagementCore，端口、日志和桌面入口有恢复事务。HTTP 和私有控制共用收尾，分别判断是否清除鉴权展示缓存和通知 SSE。需要两者时先清缓存再发通知。同值保存可通知刷新并保留在途探测，空补丁不通知，状态查询不改配置。
- 安装向导与面板支持六档日志级别及 `aliyun/tsinghua/ustc/tencent/official` 五源。安装向导和控制台将腾讯云放在首位，新装默认腾讯云，保留数据重装沿用已保存的源。下载源查询和版本列表在配置文件缺失时使用腾讯云，不写回。HTTP 和私有控制通道的安装请求省略 `mirror` 时沿用已保存的源，未配置时使用腾讯云。显式空字符串表示官方 PyPI，`null` 拒绝受理。仅升级至外壳 1.8.0 时一次性切换为腾讯云，包括原先的自定义源。升级向导提示这一变更。需要恢复内核时，pip 和 uv 本次直接使用腾讯云，检查成功后才通过管理层保存并写入 `pip-mirror-1.8.0` 标记。升级后可立即通过控制台更换，重复回调、重启和后续版本升级保留用户选择。新源与安装仅 HTTPS。其他恢复场景中旧 HTTP 源可读和查询，安装前迁移到同地址 HTTPS。
- 端口偏好与实际运行端口分离：
  - **管理回环端口**：未显式设置 `SUPERVISOR_PORT` 时直接绑定 `127.0.0.1:0`（不回读 `var/supervisor-port` 旧值作绑定目标）；`SUPERVISOR_PORT` 为缺省、空串或 `0` 时直接绑定动态 `127.0.0.1:0`；显式为合法 `1024–65535` 时严格固定绑定、被占用时失败关闭并在错误中写明端口、地址已占用原因与处理建议；其他非空非法值（如 `80`、`1023`、`abc`、`70000`）在启动读取配置时输出明确中文错误（写明非法值与合法范围）并以退出码 2 失败关闭，绝不静默回退动态。启动持实例锁后先删除旧 `var/supervisor-port`，绑定成功取实际端口 M 后先以 0600 原子写入该文件，再构造共享状态、启动自启动与各服务入口；`core.supervisor_port`、健康检查、`current_listen_port`、服务就绪探测与 `doctor --json` 的 `manager.port`（未就绪为 `null`）均读取实际 M，解析到端口 0 时就绪探测直接返回未就绪。浏览器 `/status` 不公开内部管理端口。
  - **内核回环用户偏好**：只来自控制台设置、`/port`、`/settings` 或向导/平台 `wizard_port` 经设置事务写入，持久化为纯整数 `var/service_port`（`0` 自动或 1024–65535 固定）。来源标记 `var/service_port_mode` 形如 `fixed:X\n` 或 `auto:0\n`：仅当标记中的数值与 `service_port` 数值完全一致时才构成显式 `fixed` 证明；两者都由 `runtime_settings` 与 `SettingsTransaction` 纳入 journal 原子提交/回滚/恢复，`kernel.spawn` 绝不写这两个文件。`TRIM_SERVICE_PORT` 不再作为内核端口来源，也不再保留在 `service`/`serve` 子进程环境白名单；`config_init` 只输出 `wizard_port` 与 `wizard_log_level`（偏好 0 输出 `wizard_port=0`），不输出平台保留变量 `service_port=`。`config_init` 保持只读，不做迁移写盘。
  - **污染 18091 自愈与显式偏好保留**：遗留 `service_port=18091` 若无匹配的 `service_port_mode=fixed:18091` 证明，视为历史默认端口污染：`serve` 启动在实例锁内原子迁移 `service_port` 为 `0`、`service_port_mode` 为 `auto:0`，`Config::load` 与 `config_init` 也按 `0` 读取；非 18091 的合法非零遗留偏好保留。用户显式设置的固定端口 X（包括显式 `fixed:18091`，若与管理实际端口冲突则按端口冲突规则拒绝或处理）及当前日志级别在外壳升级和 supervisor 重启时保留：升级向导（`wizard/upgrade`）只有提示项、无端口或日志级别字段，而真机实测飞牛平台会向 `UPGRADE` 回调（`install_callback` 与 `upgrade_callback`）注入 `app_env` 持久化的初次安装 `wizard_port`（含非空 `"0"`）与 `wizard_log_level`；因此 `install_callback` 在 `TRIM_APP_STATUS=UPGRADE` 时不采用这两个环境变量：若版本钉为 `Exact` 且满足平台交接或随包适配条件，或适配补丁待更新（`upgrade_patch_pending`），提前返回并记录「已识别内核版本钉，延至升级回调检查并启动」，不调用 `configure`、不提交设置补丁，补丁检查与启动交给升级回调；仅其余未提前返回的 `UPGRADE` 分支才向私有控制 Socket 提交空 `SettingsPatch`（`patch.port=None`、`patch.log_level=None`，服务端按「配置未更改」直接成功返回、不写偏好文件且不重启内核，同时保留该分支的管理进程启动与交接收尾流程）；非升级 `install_callback` 的 `wizard_port` 为空/缺省且（处于 `UPGRADE` 或已有偏好文件）时同样不把端口覆盖为 0，非升级安装/重装向导的非空 `wizard_port` 与 `wizard_log_level` 仍正常应用。
  - **实际运行端口 P 与占用回退**：偏好为 `0` 时内核经 OS `127.0.0.1:0` 选定当前空闲回环端口 P；显式固定偏好 X 在启动/设置时若被占用或与入口冲突，自动回退到空闲端口 P（偏好仍为 `fixed:X`，下次空闲可恢复）。`kernel.spawn` 在 spawn 子进程前更新内存 `kernel.set_port(P)` 并以 0600 原子写入 `var/kernel_port_actual`（每次 spawn 幂等重写），同时在固定端口回退时以不持有日志互斥的独立 O_APPEND 单次写入方式，向内核日志与管理日志 `var/supervisor.log` 各写入一行「指定内核端口 X 已被占用，本次已自动回退到空闲端口 P」提示；设置事务成功响应的 `message` 也附带该回退说明。`/status` 的 `port`、`POST /port`、`POST /settings` 返回的 `port`、私有控制 UDS settings/`runtime-health` 的 `port`、安装健康检查、Gateway/反代上游均读取 spawn 后的实时内存 `kernel.port()`（P），所有流程要求直连内核时均使用该实际值；偏好回显由只读 `config_init` 读取 `var/service_port`（设置事务内部合并未变更的端口字段时也读取偏好），回滚时事务恢复原偏好文件与日志级别，恢复 spawn 重写实际运行记录与内存端口。自动回退与动态管理端口均因监听已绑定或 `bind(0)` 由 OS 回避而天然避开管理实际端口 M 与独立 Web 反代端口，启动另有冲突兜底将内核目标置回 `0` 重选。内核重启后按偏好重新确定有效端口并同步各读取方。
  - **端口校验、错误码与只读预检**：`runtime_settings::validate_port` / `validate_port_text` 为 `POST /port`、`POST /settings`、`POST /web-proxy/port`、平台 `configure_patch` 与预检路由共用的纯校验函数（不探测/绑定临时端口，故不会把会被自动回退的外部临时占用误报为错误）。三种错误均为 HTTP 400，返回 `{"ok":false,"success":false,"code":...,"port":...,"error":...,"message":...}`（`port` 回显用户输入的端口值，不额外暴露内部管理端口），文案使用全角中文标点：
    - `invalid_port_range`：`端口无效：端口 {port} 超出有效范围，请填写 0（自动分配）或 1024–65535 之间的端口`（非法数字/非数字/越界统一归入，平台 `configure_patch` 加 `ERROR: ` 前缀并经 `log_message(..., true)` 写入 `TRIM_TEMP_LOGFILE`）。
    - `supervisor_port_in_use`：`端口 {port} 已被管理控制台占用，请改用 0 或空闲端口`（与当前实际管理端口 `core.supervisor_port` 冲突）。
    - `kernel_port_in_use`：`端口 {port} 已被 QwenPaw 内核占用，请改用 0 或空闲端口`（独立反代端口与当前内核实际运行端口冲突；内核端口设置保留自身当前端口不变）。
    - 写路径仍先执行 `check_token` 与 `begin_operation`（写冲突返回 409 `operation_in_progress`），再做端口校验和设置事务。
  - **只读端口预检 `GET /port/check?port=<p>&target=kernel|web-proxy`**：`target` 缺省为 `kernel`。管理回环 HTTP 要求 `X-Supervisor-Token`（无效/缺失 401）；经 Gateway UDS `/app/qwenpaw/api/port/check` 按既有 GET 规则由 Gateway 做管理员身份门禁并注入内部 token（GET 非 mutation，不需 CSRF）。预检绝不写配置、不创建 journal、不调用 `apply_runtime_settings`、不获取 `begin_operation` 写互斥，可在写事务进行中并发执行。通过返回 HTTP 200 `{"ok":true,"success":true,"valid":true,"port":p}`；失败返回上述 400 错误码与文案（`target` 非 `kernel`/`web-proxy` 返回 400，仅 `GET` 方法可用，`POST` 返回 405）。前端在两个端口输入弹窗中对空串也调用自定义 `validate` 并展示内联 `invalidMessage`（统一 `0` 或 `1024–65535`），弹窗 1 通过后在弹窗 2 前调用预检：业务冲突按 `code` + 本地端口参数做中英双语提示（英文不落中文），网络异常、超时或非端口错误码（如 503）给如实稍后重试提示且不进入确认框、不发写 POST；代次守卫与 `destroy` 失效防止旧预检响应误开确认框，写事务与刷新契约保持不变。
  - **独立 Web 反代与冲突收尾**：独立反代支持 `0` 自动或 1024–65535 固定，新端口绑定成功后才切换，失败保留原端口与范围。可识别旧监督者须安全收尾，不能当外部冲突绕开。
- 运行候选提交前、设置重启、旧服务恢复及升级确认共用核心探测。直连内核实际端口 P 的 `/api/version`（带原生 base_path），HTTP 200 和精确版本只确认协议。随包三版对 `X-Fnos-Readiness: 1` 另返不可缓存的布尔值 `fnos_core_ready`：`startup_ready` 已置位，`default` 已加载且启动状态为 `running`。普通版本响应保持原格式。旧协议缺字段时同一轮再请求 `/api/healthz`，须 HTTP 200、`status=ok` 且 `agents_loaded` 含 `default`；鉴权拒绝、假值或类型错误均无法确认。探测只读，无聊天、模型推理或用户凭据。失败保留端点、轮次、耗时和受限诊断。
  - `/status`、`runtime-health`、`upgrade-health` 的 `readiness` 按运行代次报告 `process`、`protocol`、`default_agent` 和启动时抽查的 `optional_sdk_files`（Anthropic、Google GenAI、Playwright 文件存在性，未知为 `null`）。状态首帧只读缓存。已停机的更新离线校验后仍停机，首次启动按同一规则补验。可选 SDK 的导入和错误由实际功能独立处理。
  - 安装共享 3600 秒外部窗口，普通/低资源分别预留 120/180 秒恢复，pip 和 uv 再为启动等阶段留 120 秒。pip 阶段上限 8/12 分钟，uv 50/54 分钟；同时遵守 15 分钟无输出和剩余任务截止。按 CPU 亲和性、cgroup 祖先配额、有效内存与交换区、运行卷和数据卷余量限制并发，低资源串行，环境变量只可收紧。安装前检查空间，pip/uv 定期检查卷余量、缓存与内存。安装超时走失败恢复，取消和关闭才显式停机。`budget` 和 `peak_tree_rss_kb` 见安装状态、控制通道和终态日志；每 250 ms 对监督者及可验证后代合计 RSS 取采样峰值。
  - **安装启动健康检查期限与提前退出**：安装事务在内核 `spawn`（`on_success`）成功后以明确的 60 秒总截止时间（`INSTALL_HEALTH_TIMEOUT`）等待服务就绪，不再按固定 30 轮约 15 秒截断；每轮请求前通常等待 500 ms，已等待至少 20 秒且剩余超过 2 秒时改为 1 秒。等待期间每 50 ms 检查取消与截止时间，进程身份检查通常相隔至少 250 ms，匹配版本返回前再强制检查一次，单次 TCP 连接、读写超时均不超过剩余截止时间，截止时刻之后返回的匹配版本也判失败。轮询期间按 `spawn` 返回 PID 与启动时核对的 `starttime` 监测内核进程：确认退出/僵尸（`IdentityStatus::Gone`）或 PID 复用（`Reused`）立即停止等待并失败，报 `kernel_exited` 及退出详情；`/proc` 读取不确定（`Unknown`）或初始进程身份读取失败不误判退出（后者不启用退出监测），继续以 HTTP 精确版本、默认 Agent 和截止时间兜底；`pid <= 0` 时不启用退出监测。`kernel.wait_healthy` 同样在轮询期间检查进程存活，内核退出时提前返回失败；生产代码以 `READY_TIMEOUT`（60 秒）调用它的场景为设置事务重启（`runtime_settings.rs` 的 `spawn_healthy`）、`ensure_initialized` 初始化后重启及失败恢复（`management.rs` 的 `restart_kernel`）和恢复原内核回调（`main.rs` 注册的恢复闭包，错误前缀「原内核恢复后健康检查未通过」），手动启动、手动重启（`api/lifecycle.rs`）与自动启动（`main.rs`）均走 `spawn_observed` 异步观察而非阻塞式 `wait_healthy`。超时错误保留 `health_timeout` 并注明 60 秒期限、超过截止时间、轮次与最后失败详情；用户取消或监督者关闭仍优先判为 `Cancelled`（`安装已被停止`）。
  - `GET /kernel/install-status` 在 `starting` 阶段提供 `starting_secs`，其余阶段返回 `null`。计时从进入该阶段开始，包含拉起进程的准备时间。面板在此期间继续获取状态，暂停重复读取 pip 日志，终态补读。设置重启、初始化后重启、失败后恢复原服务和升级后版本核对各自使用 `READY_TIMEOUT` 的 60 秒窗口。停止、写盘和回滚另计。
  - 手动启动、重启和自动启动在拉起进程后异步检查版本。`GET /status` 和事件快照的 `running` 表示进程存活。`startup` 对当前受观察进程返回 `starting`、`ready` 或 `unconfirmed`，无观察结果时为 `null`。进程换代或关停后丢弃旧结果。观察超时不杀进程，也不自动重新检查迟到的就绪结果，用户可查日志并手动进入。安装和设置以各自的事务结果为准。
  - `POST /port` 和 `POST /settings` 可携带 `Prefer: respond-async`。通过原有管理鉴权、写入门禁和参数检查后返回 HTTP 202 及 `{seq,instance,running:true}`，仅表示受理。后台持有操作锁直到提交或回滚结束。管理端通过 `GET /settings/status?seq=…&instance=…` 查询最近一次异步请求，执行中返回相同身份和 `running:true`，终态返回 `running:false`、`success`、`message` 和成功时的实际 `port`、`log_level`。重复标识返回 400，标识缺失、实例更换或序号失配返回 404。回执仅保存在当前监督者内存中。
  - 面板收到 202 受理回执后每 1 秒查询一次端口任务（`settingsStatus`）：仅网络/请求异常累计连续失败次数，连续 3 次异常才停止并提示核对状态（查询成功即清零计数）；`result.ok` 为假、`seq`/`instance` 与受理回执不一致、或返回既非 `running:true` 也非带布尔 `success` 的 `running:false` 时立即判未确认，不做 3 次重试；轮询计时达到 170 秒上限同样停止。上述未确认路径均提示核对状态（`settings.portUnconfirmed`）且不重复查询、不重放写入，面板销毁（`destroy`）会取消在途轮询等待。未收到 202（旧后端同步响应）时不进入轮询，直接按同步结果处理。旧客户端仍同步等待，Gateway 的同步设置及私有控制 `settings`、`ensure initialized` 等待上限为 160 秒，供两次启动及停止和恢复使用。其他接口沿用原有预算。
  - **安装失败日志与状态查询**：`supervisor.log` 的安装状态行格式为 `[Supervisor] install seq=<n> phase=<Phase> fetched=<n> msg=<msg> err=<error>[ recovery_error=<recovery>]`；`msg`、`err`（`InstallSnapshot.error`）与非空 `recovery_error` 均去除控制字符并按 UTF-8 字符边界截断（`msg` 512 字节、`err` 2048 字节、`recovery_error` 1024 字节），单行写入不泄露 token。健康检查超时或提前退出的脱敏诊断因此直接落盘到 `supervisor.log`，不再只存在于内存状态。`GET /kernel/install-status` 的 `error` 与 `GET /status` 的 `install.error` 契约不变。
  - **安装目标**：精确输入去单个 `v/V` 前缀并规范大小写、版本段与阶段编号。`latest` 在所选源的 Simple 索引只取稳定版，`beta/pre` 显式取预发布；忽略撤回文件。解析一次后，安装计划、随包资格、平台锁、元数据、健康检查和版本钉共用精确版本。`/kernel/install-status`、`/status` 的 `install` 与私有控制安装状态提供 `resolved_version`（未解析为 `null`）。重试提交该精确值。随包载荷或锁缺失时在停服前失败。
  - **安装任务**：`POST /kernel/install` 的 `task` 含确认时的 `instance`、`seq` 和新生成的 32 位十六进制 `request_id`。只允许省略整个字段兼容旧客户端。持操作锁校验，实例或序号变化、同标识重复、仍在安装时返回 `409 stale_task`，并发抢锁失败返回 `409 operation_in_progress`。受理时在同一状态锁内递增序号、登记标识和目标。私有平台回调携带请求标识，回执丢失先读安装状态，仅同标识才按返回的实例与序号继续观察。
  - **状态**：`/status` 的 `install` 对象、`/kernel/install-status` 与控制通道 `install-status` 共用最近一次快照。`code` 为 `install_idle/running/done/failed/cancelled`（均带 `install_` 前缀）或 `recovery_pending`；`reason` 给出失败或恢复原因，`action` 为 `none/refresh/check_logs/recover`。`expected` 为渠道或规范版本，`actual` 仅在成功核验后返回实装版本。保留原 `phase`，取消仍映射为 `failed`。`request_id` 只作关联，权限校验独立执行。
  - **安装事务 v2**：记录 `had_environment`、`was_running`、`desired_running`；兼容读取 v1 的 `had_active`。平台升级可能为补丁临时禁启，私有 `install` 操作可显式传 `platform_start`，仅在原环境存在且本事务开始时未运行、平台要求启动时将此依据保存为 `true`；旧记录缺省 `false`，不允许无依据地开启已停环境。创建独立暂存环境并持久化准备状态后才停服。首装、原运行中更新及平台要求启动的更新在初始化后拉起并验健康；已确认停机的环境保持停止，核验实装版本、绑定能力与初始化。取消与关机写入停止意图。提交前失败先停新实例、恢复环境和版本钉，仅在原先运行且仍要求运行时恢复服务；已提交按精确版本补钉并收尾。v2 字段缺失、候选归属冲突或恢复失败时保留证据、阻断启动与变更。
- 安装在独立 staging/rollback venv 中进行。事务临时文件只移除普通文件或符号链接本身，再 create_new，拒绝其他类型；持久化提交决定区分恢复分支。未提交失败先停新实例、还原环境和 pin、恢复旧服务；恢复不完整保留证据并阻断写操作。
- `2.3.1.post1`、`2.3.1`、`2.3.0.post1` 分别使用完整 Console、后端、bootstrap.lock 和 requirements.lock，清单校验路径与哈希；补丁根或锁缺失不能降级安装。锁内唯一 `qwenpaw==目标` 必须匹配，uv 仅接收锁并 `--require-hashes`，引导用 `--no-deps`。`2.3.1.post1` 的 `base_path.py` 与上游官方文件一致、不重复入载荷，其余后端只打包 fnOS 私有差异。其他版本（含不再随包适配的 beta）保持既有依赖解析，不宣称全锁。
- **组件计划**：`venv/.qwenpaw-components.json`（0600）记录版本、清单代次、受管路径摘要和依赖、后端、入口鉴权、官方 Console、内置 dsh-web 五个指纹。随包版本的 venv 回执记录安装当时的五组指纹，仅依赖、后端、入口三组及实装内容和权限决定环境切换，旧文件表中的 `console/` 按历史记录处理。dsh-web 跟随 FPK，官方页的当前代次另存。旧环境无回执时比对旧标记和已声明等价指纹；旧标记有变化时，只有精确实装版本、双锁和所有受管运行时文件与权限都匹配才保留环境。版本钉、METADATA、双锁、平台、回执及旧文件均匹配时，同版本新补丁在独立副本上应用变更，跳过 pip/uv。手动重装同一清单、换版本或换锁仍完整安装。损坏回执或不受信的覆盖拒绝增量提交。
- **入口与旧版本**：私有 `runtime-health`、`upgrade-health` 的 `runtime.capabilities` 区分 `runnable`（实装版本与必需协议兼容）、`rebuildable`（本平台有对应完整适配载荷和双锁）、`migration_required`（已有内核、钉或绑定，既不能运行也无可靠重建计划）。`entry_auth` 按实装三个文件的整组兼容性判断；`entry_required` 取自绑定记录。未绑定旧版可用原生登录。已绑定时安装、重启与配置切换在停服前核对所需能力；安装还在激活和提交前复核。网关继续要求真实进程接管和私有通道鉴权。
- **更新检查和验证复用**：升级回调对已运行的内核立即发起首次就绪探测，后续沿用原轮询间隔和截止时间。只读检查按清单核验运行时、双锁和实际存储对象的哈希，成对的 gzip 只验存储摘要。停服前在安装事务内核对压缩与还原字节、尾随数据和容量；同一压缩摘要只解码一次，已解码内容按偏移暂存在 `var` 卷的匿名文件中，随计划关闭。复用时逐项核验输出摘要。清单、载荷目录、存储格式、双锁或源对象身份变化，暂存损坏或已发布目录校验失败时拒绝复用。随包版本在切换环境前按暂存环境的入口协议预发布，启动时复核发布目录后才写历史。
- 补丁应用时逐文件核验载荷与目标。内容哈希和权限 `0644` 均匹配的普通文件保留原件，其余通过核验的变更写入 staging venv 内独占创建的 `.qwenpaw-patch-tmp`。拒绝复用同名目录或链接。所有源、目标及删除项通过预检后才在同一文件系统内逐个改名替换。删除旧文件前再次核验，最后写入补丁指纹。失败由外层 venv 事务恢复，未通过预检时不改包内目标。不在内存中保留整套解压后的 Console。
- **1.8.3 起 `2.3.1.post1` 延迟 SDK 适配**：仅 post1 随包载荷延后导入 `anthropic`、`google.genai` 和 `playwright.async_api`，覆盖 `providers/anthropic_provider.py`、`providers/gemini_provider.py`、`providers/adapters/anthropic.py`、`providers/model_error_policy.py` 及 `browser/control_link/playwright/adapter.py` 五个后端文件（清单由 925 增至 930 项）。导入服务或上述 provider 模块本身不导入这三个 SDK；provider 的连接检查、模型拉取与多模态探测等路径把 SDK 导入和 HTTP 客户端 `_client` 构造经 `run_sync_io` 放入工作线程。Anthropic 适配器 `_request_client` 仅在 `_qp_cached_client is None` 时用 `run_sync_io(import_module, "anthropic")` 在工作线程完成首次 SDK 导入，随后的 `_get_or_create_client()` 仍在调用线程同步构造 `AsyncAnthropic`；`model_error_policy` 只读取已载入 `sys.modules` 的 anthropic 做异常细分，不因错误分类主动导入 SDK。工作线程预加载不覆盖常规模型实例初始化：`AnthropicModel.__init__` 调用的上游 `AnthropicChatModel.__init__` 在调用线程同步导入 `anthropic` 并构造客户端，Gemini 模型工厂 `_GeminiChatModelCompat.__new__` 在初始化时同步导入 `google.genai.types`；首次初始化 Anthropic 或 Gemini 模型、首次启动浏览器功能仍需承担相应首次加载耗时，不保证所有首次使用路径都不阻塞。
- **补丁路径门禁与版本边界**：上述 4 个 provider 路径仅以精确文件项加入 Rust `relative_payload_path` 的 `extra_client` 与 `audit-fpk.sh` 的 `PATCH_EXTRA_FILES`；`providers` 不作为整目录放行根，`browser/control_link/playwright/adapter.py` 仍由既有 `browser` 根放行，近似路径、遍历/越界、provider 删除项及未列出的 `providers/*` 仍拒绝。`2.3.1` 与 `2.3.0.post1` 随包载荷、三版依赖锁、版本钉及 `patches/verified-version`、`patches/retained-versions` 均未改变；Beta 仍不随包适配、不推荐、不预选。
- **外壳升级应用补丁规则**：新 post1 清单的补丁指纹不同于旧 925 文件清单指纹，且清单未声明 `equivalent_runtime_fingerprints`，因此已装 post1 不会因旧指纹被当作等价而跳过更新。`TRIM_APP_STATUS=UPGRADE` 下安装回调不采用环境 `wizard_port`/`wizard_log_level`：版本钉为 `Exact` 且满足平台交接或随包适配条件，或补丁待更新时提前返回、不提交设置补丁（由升级回调检查并启动）；仅其余未提前返回的 `UPGRADE` 分支提交空 `SettingsPatch` 保留端口/日志偏好，两条路径均保留已保存下载源，补丁检查与启动最终由升级回调按原版本钉事务执行；5 个新增覆盖文件的 `original_sha256` 对应官方 wheel 原文件，已按旧清单安装的环境满足覆盖前置条件，已匹配哈希与权限的其余文件跳过写入。仅目标版本精确为 `1.8.0` 时执行一次性切换腾讯云（`pending_upgrade_mirror`），升级至 `1.8.5` 不重复换源。源码 `manifest` 是 `x86`（x86_64）基线；ARM64 调试包使用上方的独立暂存清单。
- uv 固定复制模式与 `var/uv-cache-v2`，按 UID 隔离，旧缓存保留；补丁文件不得写穿缓存。新缓存首次需下载。已知官方/历史摘要可接受，未知修改拒绝覆盖。三个随包版本的新环境把 `delete_files` 用作旧 wheel 文件校验清单，只读核对；独立静态目录按完整文件表新建。历史 2.3.0 的旧补丁模式仍仅在已确认的事务 staging 中按清单删除。各版保留各自的删除清单；Rust 与 FPK 审计均限制为最多 12,288 条，安装清单总字节上限仍为 4 MiB。
- 环境继承由 `child_process.rs` 在构造命令时控制。平台回调读取本次 `TRIM_APP_STATUS`、`TRIM_TEMP_LOGFILE`、身份和向导参数。启动 `service`、`serve` 时，在 `TRIM_*` 和 `wizard_*` 中只保留 `TRIM_APPDEST`、`TRIM_PKGVAR`、`TRIM_PKGHOME`、`TRIM_PKGETC`、`TRIM_DATA_SHARE_PATHS`、`TRIM_DATA_ACCESSIBLE_PATHS` 和 `TRIM_API_TOKEN`（内核端口来源仅为落盘偏好，不含 `TRIM_SERVICE_PORT`）。最后一项仅供本机飞牛授权查询，不持久化，不进入前端、日志或受管内核。创建 venv、运行 pip/uv、探测 Python 与内核、执行 init/app 时两类变量全部移除。过滤不改写父进程或既有会话。
- `RuntimeAdapter` 固定 argv 管理 venv、pip、CLI 及限定探针，不承担 Python 管理策略。激活前重定位 console-script shebang；真实 venv 验证覆盖 sys.prefix、import、脚本执行及后续 pip。
- `scripts/fnos-platform.lock` 校验本仓生成的 Rust/Python 平台定义。`scripts/target_locks.py` 从已审核补丁的精确版本与摘要、`scripts/cp312-sources.json` 的 PyPI 来源生成双架构三版依赖锁；同平台只接收 CPython 3.12 兼容 wheel，`alibabacloud-tea`、`proxy-tools` 用已锁源码，构建使用独立暂存环境内锁定的 setuptools 和 wheel。锁与清单只在打包暂存区重写；不继承旧清单的等价指纹。锁头写入目标和 ABI，监督者在停服前核对，旧锁继续按原补丁摘要核验。
- `RuntimeResolver` 每次发现套件并生成 `RuntimePlan`。正式套件检查 ELF、Node 24、CPython 3.12 GNU SOABI、SSL 和 ctypes 加载；安装在准备 venv 前核验目标，重启及配置变更在停服前预检，失效的旧 Python 路径通过按原版本重建重新绑定。`RuntimeAdapter` 统一设置版本探针、`qwenpaw init` 与 `qwenpaw app` 的 `PATH`。优先使用受管 venv，其次是飞牛 Node.js、Python 和可选工具，最后使用系统路径。仅在创建命令时检查 `/var/apps/<套件>/target` 与 `/volN/@appcenter/<套件>`，优先选择 `nodejs_v24` 和 `python312`。追加套件动态库时将系统多架构库目录置前。受管子进程统一清除外层 `VIRTUAL_ENV`、`PYTHONHOME` 和 `PYTHONPATH`，由 QwenPaw 自行管理虚拟环境状态；仅继承环境的子进程沿用注入的工具路径，不改变系统环境。
- 1.7.3 管理端 `GET /kernel/environment` 仅供「部署版本 → 本机环境」展开或手动刷新。返回 `venv`（受管 python3 文件是否存在）及 `tools`，每项有名称、状态 `ready/missing/failed/timeout`，找到命令时附来源 `venv/fnos/system` 与可解析的版本号。无内核时仍可查看飞牛与系统工具。固定查询 11 种命令，复用默认命令和动态库路径，隔离项目配置，每个输出流最多 4 KiB，不返回原始输出和目录。整组共用 4 秒截止时间。`pip --version` 单独与其余工具并行，可使用整组剩余预算；其余工具串行，单项最多 1.2 秒。超时另需回收子进程。安装中返回 409，已有自检返回 429。不参与启动、状态轮询、安装或依赖下载。
- 安装时，pip、uv 子进程退出可通过 Linux `pidfd` 唤醒等待；不支持时回退至每 500 毫秒检查。监督者终态日志用 `timings_ms` 按执行顺序记录实际进入并返回的阶段（含返回错误的阶段）：备份、环境准备、载荷核验、pip、uv、版本读取、补丁、激活、初始化、启动、健康检查、提交。`uv` 记录整步耗时，包含下载和解包；`patch` 包含核验与复制。每次新安装重新计时。
- 1.7.3 升级日志按已有检查结果区分适配补丁更新和环境缺损恢复。已安装的内核版本与版本钉一致、仅需更新适配补丁时，记录保留版本并更新补丁。两者沿用同一安装事务及原有重试限制。
- 1.7.2-6 安装、升级和配置回调每次尝试追加 `qwenpaw-config.log` 后检查大小，无需管理服务在线。超过 10 MiB 时复用运行日志的原地截短逻辑，保留最近约 128 KiB。截短失败只记录诊断，保留回调原有退出码和向导错误输出。
- 1.7.2-5 对已识别的适配升级，安装回调通过 var 前置检查后直接交给升级回调，跳过初装参数校验、镜像预设和重复的停服与权限处理。移除常驻磁盘轮询及低余量自动停服，保留启动和安装空间检查、日志截短与重试限制。
- 1.7.2-4 升级向导在 var 核验通过、原有生命周期锁与实例锁可独占且二次核验登记一致时，清除已消失或被复用的旧监督者登记，保留关停记录。重复升级时，管理进程须与目标可执行文件同设备、同 inode，网关和管理服务就绪，内核运行且已初始化、版本钉有效且补丁已应用；复用时再次核对实际版本和进程，内核 HTTP 版本检查上限 60 秒。安装中约每 30 秒和 pip、uv 步骤成功后复查 16 GiB 缓存阈值，超限走原失败回滚。
- 1.7.2-3 新增私有 `upgrade-health`，运行或暂停自启时与状态页共用轻量包版本检查，保留 `runtime-health` 的完整导入检查。退出码 1 且明确报告 ModuleNotFoundError 或 ImportError 才将导入失败视为可修复；信号、超时及未分类错误阻止误重装。升级复用应运行的内核时，在限定时间内核对 HTTP 实际版本，并复查进程、端口与暂停状态。遇到被复用的监督者 PID，须在生命周期锁、实例锁和登记复核下确认启动时间变化，保留关停记录，不向占用者发信号。
- 1.7.2-3 受理安装前合计估算本用户的 `pip-cache`、`uv-cache-v2` 及对应 UID 隔离目录。达到 16 GiB 时拒绝受理并保留缓存。这是预检门槛，不是实时配额。pip、uv 的 TMPDIR 位于独立 staging 下，正常结束或失败后清理，进程中断时由事务恢复处理。
- 1.7.2 在状态快照中增加 `autostartPaused`，提示异常退出、自动启动限次、启动失败后暂停自动启动，允许手动启动；它独立于阻止变更的 `install.recovery_required`。内核创建成功后清除提示。运行中本地版本探测失败且 HTTP 版本不确定时，平台回调返回错误，保留运行实例，避免误提安装。1.7.2-2 安装前检查运行环境卷可用空间至少 max(6 GiB, 现有环境估算大小 + 1 GiB)，应用数据卷至少 1 GiB，pip/uv 运行中检查 512 MiB，内核启动检查 256 MiB。普通自动启动 120 秒最多 3 次，私有控制通道自动安装 600 秒最多 2 次，使用独立持久计数；手动操作保留磁盘和事务检查。
- 1.7.1 在监督者持锁、写入本次 `shutdown-generation.json` 前读取前次记录。前次仍为 running 或记录不可读时，保留事务恢复、已有内核收养及管理入口，跳过本次普通自动拉起；无记录或正常停服按原配置处理。显式安装、手动启动和配置重启仍执行各自的就绪条件。
- `TRIM_APP_STATUS=UPGRADE` 时，精确版本钉命中随包适配版本或有待应用补丁，安装回调会保留已保存设置，将内核检查和启动延迟到升级回调。1.8.4 起，飞牛提供非空 `TRIM_API_TOKEN` 进行平台交接时，对所有精确版本钉都这样处理，避免安装回调额外消耗一次自动启动次数。1.7.1-1 覆盖补丁指纹相同的情况。升级回调启动管理进程前预判是否需补丁，待更新时抑制旧内核自启动；事务恢复后以重新读取的版本钉及补丁为准。旧包在卸载回调中可能清除停止记录，跨版本升级不能依赖该记录判断上次退出状态。
- 外壳升级保留内核 pin；适配变化经原版本事务更新，旧 post1 等价指纹不能跳过本次 auth 补丁。私有入口按完整版本集合核验：当前随包与保留版本比对完整三文件字节，历史已安装文件（含不再随包的 b2/b3 及 pre-console-fix auth）仅按已知摘要三元组识别，未知或跨版本混合拒绝；这些历史摘要从不选择、修复或安装载荷。
- `version_index.rs` 查询最近 10 个版本，按最早制品发布时间倒序，同时间或无日期用既有 PEP 440 规则；升级/降级独立比较版本，不看列表位置。`adapted_versions` 列出返回列表内的随包匹配项（当前仅 `2.3.1.post1`、`2.3.0.post1`、`2.3.1`，不含 beta）。`adapted_version` 仅兼容旧客户端，指向列表中的正式版基线。仅当 `patches/verified-version` 对应的正式版在列表内且不会引发降级时，才以 `recommended_version` 推荐和预选。`patches/retained-versions` 保留 `2.3.0.post1` 和 `2.3.1` 的手动安装与原版本恢复；`2.3.1b2`、`2.3.1b3` 等旧 beta 不再随包适配，手动选择仅走非随包依赖解析路径且不推荐、不预选。外壳不会定时查源，同一时间只安装一版内核。
- 保留数据重装仅在 var 根属主/组正确且模式精确 0770 时收敛至 0750，不递归或 chown；其他权限与升级检查仍失败关闭。

## 管理台状态、导航和任务

Vue 3 是唯一前端，预编译单文件，不加载 CDN、运行时模板编译或第二套框架。main.ts 装配控制器；组件负责展示，既有控制器独占 API 和事务状态。

- 「关于 → 常见问题处理」与应用简介列出问题反馈 QQ 群 `464279226`。群号右侧小图标仅复制数字，成功时原位显示对勾；内网 HTTP 可尝试选区复制，失败时保留号码并提示手动复制。
- 四区为概览、配置、授权与备份、日志；Vue Router 内存路由保留紧凑 hash，`#version` 属概览。标题、导航、显隐和订阅从同一视图派生。导航失败降级完整单页，保留原生锚点及本地读秒，不启后台日志订阅，日志可手动读取。
- 配置和授权首次访问挂载后保留，未访问也处理已完成授权回调。健康概览不预读版本、镜像、反代或目录；已安装但版本未确认显示待确认，不能当首装。
- statusPanel 独占服务快照写入，其他面板消费只读视图；settingsPanel 独占配置操作。serviceActions 统一确认及刷新，提交前复核连接/恢复状态，阻止重复或交叉操作。
- SSE snapshot 先订阅再读首帧，合并尚未消费的通知后读当前全量快照，不回放中间状态，保留首帧生成期间通知。状态有 30 秒兜底；前台概览 metrics 共享每秒采样，无订阅即停，不回放旧指标，按 PID/starttime 关联。运行时间用本地时钟，满 24 小时到分钟，不新增状态请求。
- 写入前把预期 `seq + 1`、`instance`、`request_id` 存 sessionStorage。预检失败或确认期间版本、源、备份或基准改变时停止提交。受理响应丢失或页面重建后只按三项匹配状态，匹配前不查日志；显式查看已有任务按 `seq + instance` 关联。遇到实例更换、更新的序号或同序号不同请求，清除旧进度和身份并提示核对。页面重建/pageshow 只恢复观察，不重复 POST。存储失效安全降级；连接中断/观察超时不等于安装失败，任务终态独立保留。异步响应共用代次校验，旧成功或错误不能覆盖新任务或重开已销毁面板。
- 安装确认、请求、展示共用确认时目标；切换版本不能改已有任务名称。进度控制器独占观察及日志，不依赖弹窗是否挂载；弹窗管理焦点和样式清理，阶段不编造百分比。
- 鉴权展示消费明确 authStatus，缺字段为 unknown，不推断关闭。面板销毁使在途读取失效并清理定时器/监听器。fetchJson 超时覆盖头及 JSON 读取，畸形或非 JSON 不转为空数据。
- 宿主标题经同一 TrimApp 实例随分区/语言同步；普通浏览器只改 document.title。语言首装默认中文，不覆盖已有英文；主题、Miuix 和授权回调共享偏好。

## 日志、目录授权与备份

- 日志仅前台日志区订阅 `watch=logs`，SSE 同时监听内核 `kernel_log` 与监督者 `var/supervisor.log` 的元数据（`ino/len/mtime/mtime_nsec`，2 秒周期），任一变化发 `log-change` 通知，文本由有界尾读提供；15 秒轮询兜底，后台及其他分区不读日志。先取 2000 行，随后取 100 行重叠合并，满窗口零重叠补拉一次完整窗口；筛选只作用已加载内容，不新增请求。
- `/logs` 与 `POST /logs/clear` 支持可选 `source`：`kernel`（缺省兼容）读/清 `kernel_log`（默认 `qwenpaw.log`），`supervisor` 读/清 `var/supervisor.log`；其他值、重复或裸 `source` 参数一律 400，绝不拼接为路径。`check_token`、Gateway 管理员身份与 POST CSRF 门禁不变；监督者句柄以 O_APPEND 写入，原地截空后后续日志从偏移 0 续写。
- 前端来源切换（内核日志 `qwenpaw.log` / 面板日志 `supervisor.log`）淘汰在途响应并重新拉取 2000 行窗口；筛选、复制、导出、清空与 SSE 触发的刷新只作用于当前选中来源，不改动 SSE 订阅本身。清空确认期间或清空请求在途时切源，不调用新来源清空接口、也不清新来源画面；清空只在 HTTP 成功且 `success:true` 后才清画面。导出文件名前缀分别为 `qwenpaw[-filtered]` 与 `supervisor[-filtered]`，空导出不生成文件。
- 行号单调，按稳定块复用 DOM；支持高亮、复制和筛选导出。清空/切源/切页/销毁通过请求序号淘汰旧响应。
- `/logs`、`/kernel/install-log` 共用尾读器，以捕获文件末尾为界，8 KiB 分块、最多 256 KiB，仅截断最终行（UTF-8 安全、2000 字节）；保持首残行、CRLF 和非法 UTF-8 处理。默认/上限为运行与面板日志 80/2000、安装日志 40/500。
- 目录以 QwenPaw project_dirs 登记，资源声明四项文件授权 scope。绑定/解绑先读有效列表，只提交规范化 path 和适用 label，不写回 exists 等只读字段；异常停止写回，错误显示在目录区。解绑不删除文件。
- `wizard_project_dir` 可选一个工作目录。可解析绝对路径、`vol数字/` 开头的卷路径、JSON 字符串及单元素路径数组。安装回调用 0600 `install-project-dir` 暂存路径。已通过校验时保存规范化路径，外部目录的授权或权限若尚未生效，暂存的选择仅供稍后复查，不作为授权根。首次部署初始化后及保留数据重装时复查范围、真实路径、读写和进入权限，通过后合并默认 Agent 的 `project_dirs` 与旧 `project_dir`，保留原目录顺序及其他设置。成功后清除暂存。有待应用目录且内核运行时先停内核，成功后重启加载。
- 飞牛安装回调在 `TRIM_APP_STATUS=INSTALL` 且平台提供应用鉴权环境时，若本次配置启动了管理服务，会在内核事务结束后持生命周期锁核验 PID 和启动时间，正常停止该实例。保留已在运行的实例。待选目录在临时服务收尾后暂存，正式 `main start` 使用当次平台环境。保留数据重装时，仅在恢复正常、上次干净退出、没有运行中的内核且满足自启动条件时，在启动内核前复用初始化的授权检查。空外壳等首次内核部署再处理。升级回调使用已安装的程序启动服务。飞牛提供 `UPGRADE` 和应用鉴权环境时，按原版本钉完成恢复与核验，再按已登记的进程身份停止临时服务，交给飞牛正式启动。重复回调识别到当前版本的健康实例时沿用原核验流程。
- 1.8.0 安装留空会清除旧暂存，升级回调不覆盖待应用选择。目录未授权、不可用、实际路径改变或新增将超过 10 个上限时，清除待应用选择、记录提示并继续，不写入 Agent。暂存文件读写或清理失败、Agent 配置异常仍需报告错误。
- 1.8.0 遵循飞牛[调用方式](https://developer.fnnas.com/api/calling/)和[用户个人授权路径](https://developer.fnnas.com/api/authorization/user-access/)。飞牛 App 和就绪的桌面宿主调用 `pickUserFile({ directory: true })`，仅接受 `code=0` 且返回单个合法目录。已知路径用 `authorizeUserFile(path)`，兼容 SDK 0.5.0 的 `true` 和文档的单个匹配路径数组。拒绝、取消、异常及过期结果不触发绑定或换入口重试。独立浏览器走原授权页，内嵌 Web 在 SDK 初始化超时且尚未发起选择时保留同源授权遮罩，移动 App 不回退网页。
- 管理接口 `GET /authorized-dirs/available` 经鉴权返回飞牛授给应用的可读写目录，排除应用自有共享根和重叠路径，响应禁止缓存。控制台只显示未绑定项。点击「绑定到工作区」时重新读取同一列表，只有完整路径仍匹配才读取最新工作区、合并、提交一次并回读确认。复查失败或目录消失时清除失效选项，不写工作区。刷新不写入，解绑不撤销飞牛授权。`POST /authorized-dirs/check` 保留给重新授权后的路径检查。
- 管理服务通过[飞牛本机 Unix Socket](https://developer.fnnas.com/api/calling/)调用 [`trim.file.getSharedAccessibleFolders`](https://developer.fnnas.com/api/authorization/shared-access/)。经 Gateway 校验的管理员请求额外以该身份的数字 UID 查询 [`trim.file.getUserAccessibleFolders`](https://developer.fnnas.com/api/authorization/user-access/)。回环和安装初始化不读请求头推断 UID。两项独立处理，保留成功项。通信故障、未带明确拒绝的 HTTP 5xx 或[业务码 200006](https://developer.fnnas.com/api/error-codes/)最多再查一次。两类查询时每次限时 1 秒，仅查共享时每次限时 2 秒。无 `TRIM_API_TOKEN` 时沿用 `TRIM_DATA_ACCESSIBLE_PATHS`。应用自带共享目录可独立检查。
- 列表响应保留 `success` 和 `paths`，另用 `issues` 返回去敏错误类别或代码。共享查询成功时即使为空也不补入启动记录。共享查询失败时，`startup` 仅列出飞牛启动变量中规范化路径不变、可读写进入且与应用共享根无重叠的目录。只有短暂失败或接口不可用（HTTP 404、飞牛 200005）才可能返回 `confirm_startup=true`。用户确认完整路径后复查，仍满足条件或已实时确认方可写入。普通绑定失败不会自动切换到启动记录。启动记录不用于补充安装或重新授权检查的实时查询结果。选择器报 1003103 时本页暂停从启动记录绑定，不自动重试。授权查询返回 HTTP 401 或飞牛返回 1003103 时，提示等任务结束后在飞牛应用中心停用再启用 QwenPaw，多个相同提示合并显示。
- 应用向导选择和控制台复查共用 `project_directory_health`。按飞牛[环境变量](https://developer.fnnas.com/docs/core-concepts/environment-variables/)约定，以 `:` 分隔 `TRIM_DATA_SHARE_PATHS` 和 `TRIM_DATA_ACCESSIBLE_PATHS`。共享根缺失时保留应用数据目录父目录的回退。只接受有效绝对根下且规范化后仍在范围内的目录。用户授权路径不作为应用数据或卸载根。网页授权结果带 CSRF 的 POST 一次消费，监听先于导航，回调为同源绝对地址。只在结果发布成功后返回或关闭，失败保留错误。关闭与查询协调，嵌入回调只用同源且 state 匹配消息由父页收起。
- 1.8.0 管理台须确认状态可用、内核已安装且运行、无安装或待恢复任务，才读取目录或打开选择器。停机或进程标识变化后丢弃旧列表，旧读取不能继续提交。无具体错误详情的 503 在目录区仅提示一次，保存结果未知时提示刷新列表核对，刷新只读。离线恢复说明始终可查。
- 管理台仅尝试恢复页面加载时已有、首个可用状态到达时仍有效且 state 匹配的 5 分钟内授权回调，无需先访问授权页。恢复绑定在读取有效列表后、提交 PUT 前核对并清除对应本地回调，避免响应丢失后重新加载页面再次提交。
- 原生打开通过 TrimApp.ready → openFileManager，独立浏览器隐藏此入口；异常、false、失败标记或非零 code 明确报错，空响应不伪报成功。共用授权遮罩处理焦点、Escape 和恢复。
- 备份复用上游 `/app/qwenpaw/web/backups`。可选 backup:true 在停机安装 worker 中创建校验私有 preinstall-data.tar，失败中止，不新增下载端点、不自动回写数据。完整删除仅限应用自有根及共享 `.qwenpaw` / `.qwenpaw.secret`，不删外部授权目录。

## Console 与移动兼容

对话前端随 FPK 更新。`vendor/dsh-web/` 的原始中间制品、构建回执和清单由审核摘要锁定；`scripts/shipping_console.py` 在打包和包审计时校验许可、兼容表、入口与逐文件摘要。两架构 `www/dsh-web/` 只含 0444 的静态资源、清单、LICENSE 和第三方声明。入口由内核按实例渲染。管理台独立加载。

管理员 `GET /console-addon` 只读 `revision`、`selection`、`current`（含 `stopped` 或无法确认的 `unknown`）、`next`、`pending_restart`、`version`、`unavailable`、`reason` 和 `official_missing`。`POST` 只收 `{revision, selection: "official" | "dsh-web"}`，复用管理员、来源、CSRF 和操作锁，管理核心请求上限 1 KiB，过期返回 409。`var/console-preference.json` 以 0600 原子保存 schema、代次、选择和迁移提示。保存不启停内核；受管进程身份关联本次启动选择。选择内置与每次启动时检查原生用户及密码记录、唯一实装内核元数据、补丁协议和只读资源。通过后设置 `QWENPAW_CONSOLE_STATIC_DIR`，否则显式指定核验过的官方页。三个随包版本的官方页按 `var/official-console/<实装精确版本>/<路径与内容摘要>/` 独立发布。私有父目录 0700，同卷暂存，逐项校验原始或压缩载荷、入口及引用后原子改名；文件 0444、目录 0555。原 wheel 的 Console 只在新装时核对覆盖前置条件，不替换、不删除。静态更新不切换 venv、不写钉、不运行 pip/uv；手动提交静态增量只准备目录，下次启动核验后生效。启动时复核实装协议、整树文件与权限，按协议保存最近两份通过核验的目录摘要（0600 原子记录）；新资源损坏则重验同版本同协议上一份。两份都不可用时 `official_missing` 提示修复，关闭静态挂载，防止内核搜索可写工作目录。历史非随包版本保留实装包路径；两入口沿用各自鉴权。

恢复后首次迁移仅在旧 `var/console-addon.json` 显式启用、当前包原文与所记摘要都匹配审核输入、注册与兼容检查通过时继承内置选择。其他情况用官方，损坏或旧包不符显示原因。旧包保留作证据，已有新偏好时不重复迁移。

官方 Console 只使用完整预构建载荷，核验 Vite 引用、压缩物与删除清单，不在用户 NAS 下载源码或运行 Vite。三个随包 Web 版只从内核读取实装版本，更新由管理台负责。渠道图标限同源，服务商使用随包图标或本地字母头像；空态、附件和聊天提示使用本地图形。构建期处理第三方组件的默认图标和图标脚本。在线社区的贴纸仍按平台消息协议携带原 URL。HTML no-store、哈希资源长期缓存，公共静态资源短缓存；登录页不初始化聊天插件，动态预加载并发限制 16，不宣称导航重叠时全局峰值严格为 16。

1.6.9 对 beta2、beta3 沿用 1.6.7 的 Agent 修复：初始化、persist 恢复和通用请求头按 sessionStorage、最近 Agent、共享存储同序读取有效值；空值、非字符串及 undefined/null 字符串不作为选择。非法 setter 保留现有选择，持久化聊天映射保留。显式非法 X-Agent-Id 在发送前报错，不把有明确作用域的写请求换到其他 Agent；有效显式头优先于通用头。该改动从源码重建完整 beta2、beta3 载荷，post1 未纳入本项修改，现有 1.6.6 包不含此修复。

保留 post1 移动聊天头部在 54px 容器内及 44px 触控行高；beta2 只对 FNAppType 宿主取消重复顶部安全区，不改变普通浏览器/PWA。iOS 长会话关闭逐气泡导航测量及 content-visibility 延迟渲染，落盘历史经 markHistoryMessages 与 SDK 分页恢复，输入监听限制实际 sender。浏览器/CDP 证据不代替真实手机长会话验收。

回归入口和选择原则统一见[架构与验证](management-refactor-plan.md)，当前结果统一见[交接](session-handoff-2026-11-04.md)，不在契约中累积旧候选测试计数。
