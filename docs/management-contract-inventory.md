# 管理层现行契约

本文对应 1.7.0 工作树，记录接口和运行行为。发布状态、送审包与已执行验证见[当前交接](session-handoff-2026-11-04.md)，架构与测试选择见[架构与验证](management-refactor-plan.md)。历史方案不作为现行契约。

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

停服确认目标进程退出后，在生命周期锁内检查已有的 `supervisor.lock` 是否可独占。等待时间取 2 秒与正常停服剩余时限中的较小值。锁仍被占用时返回失败，保留已有登记与停服记录，阻止本次重启或卸载继续。

卸载在生命周期锁内核验已登记和重新发现的监督者停服结果，回收 `install.pid` 登记的安装进程，并在发送信号前收集各内核实例的进程组和后代。卸载复查允许端口记录过期，按应用 UID、venv 解释器和启动参数核验内核，按应用 UID 和继承的工作目录及入口记录标记核验脱离父进程的任务。仍有无法确认归属的 venv 进程时中止删除。完整删除允许在 `home` 已删除后重试，不凭调用者身份推定遗留进程归属。

保留数据卸载先按安装事务记录恢复，遇到冲突保留证据并返回失败。清理活动 venv、可确认的临时环境、失效的私有控制套接字、管理服务 Token 和停服记录，保留业务数据、认证、版本钉、备份、缓存、日志和锁文件。升级回调跳过这一步。

## Gateway 与代理

- Gateway UDS、管理回环 HTTP、私有控制 UDS 是不同信任边界。X-Trim 身份仅来自核验过的 Gateway，普通 TCP 和私有控制不能靠同名头获得管理员权限。
- Gateway 总连接上限 128，满额最多等待 2 秒后返回 503 和 `Retry-After: 1`；SSE 独立配额 8。
- 主 Web 保留上游路径、Authorization 和流式 SSE；桌面绑定后不把浏览器 Bearer 传给已绑定内核。上游代理不套用管理系统 CSRF，WebSocket 代理返回 501。
- PC 的「进入 Web 对话」打开新标签；fnOS App 打开全屏 iframe，由宿主返回手势/浏览器历史关闭并恢复焦点，不裸连内核端口。
- 内核未就绪时，页面入口返回带手动重新检查的轻量 503 页面；API 保持自己的响应，不返回此 HTML，不轮询伪造启动进度。
- 仅版本钉精确为 `2.3.0` / `2.2.2.post1`、挂载路径的 `DELETE /api/hub/pawapps/sessions` 上游返回 405 时，Gateway 清除格式匹配 `qwenpaw_app_<64位小写十六进制>` 的 host-only `/app/qwenpaw/web/api/` Cookie，并幂等返回 204/no-store。其他路径、方法、版本、状态及鉴权失败保持原样；只清浏览器 Cookie，不撤销上游 token。

## 原生鉴权与独立反代

独立 Web 端口仅提供 HTTP，不直接支持 HTTPS，也不签发或管理 TLS 证书。可信内网可通过 `http://NAS内网地址:独立反代端口/` 访问；需要 HTTPS 时由用户自行在外层反向代理配置 TLS 证书，通过 HTTP 转发至独立 Web 端口，不能指向内核或管理端口。外层代理与独立服务同机时可回源到独立端口的回环地址。独立反代只用 QwenPaw 原生账号，不授予桌面绑定身份。旧反代 verifier 文件保留但不读写，不签发或接受旧反代会话，旧密码/切换接口已退役。

- “允许从其他设备访问”对应 `public`，控制是否仅监听回环，不是公网映射或协议切换。开启此模式时，保存配置及每次转发前实时探测 `/api/auth/status`，仅明确 `enabled:true` 且 `has_users:true` 才放行。未初始化、关闭鉴权、内核不可用或响应未知均拒绝，不复用展示缓存。回环独立反代与 fnOS 管理入口不经过该公网门禁。
- 首次注册仅由 fnOS 管理员 Gateway 授权：supervisor 生成复核 0600 `fnos-init-token`，经私有环境传给内核，并仅对已核验管理员的注册请求覆盖注入初始化头。独立 TCP、普通回环与浏览器伪造头均不能抢注；已有账号按单用户规则拒绝注册。
- 桌面迁移须管理调用权限及内核核验的原账号会话。`entry-login-default.v1` 原子保存实例和用户名，不存密码或 token；私有通道核验双方进程。不兼容、绑定异常或失去原父进程时不回退绕过身份。
- 原生状态探针使用内核实际 base-path。成功 HTTP 且 `enabled`、`has_users` 都为布尔值才确定状态，其余为 `unknown`；面板可缓存 5 秒，公网门禁不能使用此缓存。1.6.9 公网门禁在常驻异步运行时复用 HTTP 客户端和可用连接，每个请求单独探测，不合并并发判定；解码分块响应，限制正文 8 KiB，禁止重定向和环境代理；面板探针保留 300 毫秒时限，公网门禁响应头与正文共用 2 秒总时限。独立 TCP 的 `public` 配置开启后，所有来源请求均受门禁检查，不能通过 X-Forwarded-For 切换门禁。状态未知返回 503 `web_proxy_auth_unavailable` 与 `Retry-After: 5`，明确关闭/未注册仍为 503 `web_proxy_auth_required`；两者均禁止缓存、拒绝业务转发。公网配置接口同样区分未知与关闭/未注册：未知返回 503 `web_proxy_auth_unavailable`，确认关闭/未注册返回 409 `web_proxy_auth_required`；拒绝时保留原监听端口及访问范围，前端中英文提示且不自动重放。此修复未包含在现有 1.6.6 送审物料中。
- 旧内核兼容预检只对精确 `GET /api/config/theme` 豁免配置验证，保留登录前主题读取；其他配置读写仍要求验证。对需要会话的旧内核路径，即使无 Cookie/Bearer 也先请求 verify。仅 200、完整 JSON、`valid:true` 且用户名非空白，或精确空字符串表示上游关闭鉴权时可转发；纯空白、缺字段、验证失败或异常均拒绝。上游明确 401/403 保持拒绝状态，429/503 映射为 503，其余非 200 状态及畸形正文为 502，总时限超时为 504；不将校验服务异常转成 401，防止误清有效会话。
- 公网浏览器写请求校验 Origin 与 Host（含端口）。无 Origin 时仅兼容无 Cookie、无 Fetch Metadata 的单一 JSON 或 Bearer API 请求，其他公开写请求拒绝；外部 HTTPS 反代须保留原始 Host。回环非浏览器兼容沿用现有规则。
- 独立 TCP 只有 GET/HEAD、200 的已知哈希资产使用一年 immutable；识别 `/assets/` 及 `/app/qwenpaw/web/assets/` 下单层 Vite 文件名，八位哈希可含 `-` 和 `_`。HTML、API、预览与错误响应不使用此缓存。
- Gateway 和独立端口仅对已知内置页面及单段 `/apps/<id>` 的 GET/HEAD 统一尾斜杠，保留查询串；不扩大到图片、未知页面、API 和写请求。文件预览 URL 中已编码的 `#`、`%` 可作为文件名内容，保留原始编码、HEAD、Range 和 If-Range，不对预览内容做 Console 重写。

**Console 只读路径**：post1/beta2/beta3 的原生访客通道允许明确的内置页面，以及 `/chat/*`、`/settings/*`、`/console/*`、单段 `/apps/<id>` 和 7 个随包图片，仅限 GET/HEAD。页面与图片不依赖 localStorage Bearer，页面内业务 API 继续原生鉴权；未知路径、任意插件页面、更深 App 子路径及写请求不自动放行。Rust 旧内核预检与 Python 载荷规则一致。回归从实际出货 JS 提取 38 个页面实例，清单提取失败必须报错。

**密码恢复**：`POST /kernel/admin-password` 只接受新密码，保留管理授权、CSRF 和操作互斥，经核验私有通道检查账号及桌面绑定并原子替换原生密码和签名密钥。不清空账号、不重启内核、不改飞牛会话或绑定；新记录使用参数化 scrypt，旧 SHA-256 验证成功后迁移。旧 `/kernel/reset-auth` 不再注册，历史 journal 仍恢复。收养实例返回 `native_auth_adopted_restart_required`，须先重启内核重建私有通道。

**管理 CSRF**：有效期 2 小时。通过管理员及同源校验、Cookie/提交值一致、签名正确但过期时仍返回 403、零操作，并下发替换 Cookie 与 `csrf_refreshed`；前端提示重新执行，不自动重放。缺失、错误或不匹配时不轮换。

管理变更的 Origin 只接受唯一合法 http/https 来源；管理、上游和独立 TCP 写操作均拒绝重复、非法、same-site 或 cross-site 的 Sec-Fetch-Site，缺失时仍执行各入口的既有校验。管理入口优先以唯一 X-Forwarded-Host/Proto 比较外部来源，兼容 fnOS 改写 Host。无 forwarded host 时按既有唯一 Referer 与 Origin 一致规则处理，缺失、非法或重复拒绝，日志不记录来源值。该校验不替代签名 CSRF 主防线；上游代理不套用管理 CSRF，其来源检查限制另见交接中的 H1。未知管理路由 404，方法错误 405/Allow，不开放通配 CORS。

**客户端 IP 与限速**：beta2 和 beta3 仅信任核验 supervisor PID/UID 的私有 listener 所写 `fnos_managed_client_ip` scope；supervisor 剥离伪造头后注入实际 TCP 地址，直接 TCP 伪造头及全局 X-Forwarded-For 均不可信。保留 IP 失败、总频率及用户名数量限制；账号失败采用最高 30 秒的有界指数退避，正确登录清零，不因同名失败永久锁住正确密码。

**会话归属**：两套随包 Console 的请求封装处理 401 时，核对请求实际使用的 Authorization 与当前会话；不匹配只向调用方报告失败，不清除新凭证、不触发 Cookie 清理或登录跳转。Hub 请求同样核对 Token。启动校验在 verify 和 preview-session 返回后分别复核 Token，变化则进入可重试状态，不采信旧结果、不自动重放业务写操作。

**预览凭证**：生成的本地文件预览 URL 不附加登录 Token。普通 HTTP API 不接受任意查询 Token。文件预览使用限定 base-path 下 `/api/files/preview/` 的 HttpOnly、SameSite=Strict Cookie，HTTPS 加 Secure，并保留原生过期/撤销检查。网关仅为 `qwenpaw_preview` 补强此标记，依据已核验的网关协议或已通过来源校验的 HTTPS POST Origin；不把独立端口请求自带的转发头当作可信协议，不移除上游已有的 Secure。登录、注册、改密及已有 Bearer 会话的 `POST /api/auth/preview-session` 可建立，注销清除。SSE/WebSocket 升级保留查询 Token 兼容例外。

入口记录仅 NotFound 表示未迁移，其余 IO 错误在状态、迁移、代理和启动路径失败关闭。启动只清扫受管状态基名的精确临时后缀，不删除名称相似文件。生产包排除测试 peer override 和崩溃注入标记。

## 配置、安装与适配载荷

- 配置经 Rust 平台模块及 ManagementCore；端口、日志和桌面入口有恢复事务。HTTP/私有控制共用收尾，根据事务通知标记先清展示缓存再发 SSE，错误后的必要刷新不能漏掉；空补丁不通知，状态查询不改配置。
- 向导与面板支持六档日志级别及 `aliyun/tsinghua/ustc/tencent/official` 五源。种子值仅文件不存在时写入，升级/保留数据重装沿用原镜像。升级向导只回填预设标识或 `keep`，自定义地址不回显原文。`keep` 仅在升级需要下载且源文件不存在时按阿里云初始化。新源与安装仅 HTTPS；旧 HTTP 可读/查询，恢复安装前迁移为同地址 HTTPS，不静默换官方源。
- 内核和独立反代支持 `0` 自动分配或 1024–65535 自定义。自启动前先绑定管理与独立 Web 入口，再选择内核回环端口。`service_port` 为 `0`、已占用或与入口冲突时自动分配并原子回写，后续启动优先复用空闲的已保存端口；`/status`、安装健康检查、Gateway 和反代读取实际端口。内部管理仅在未显式设置 SUPERVISOR_PORT 时退避至动态回环端口，0600 记录供健康检查读取。唯一可识别旧监督者须安全收尾，不能当外部冲突绕开。
- 安装在独立 staging/rollback venv 中进行。事务临时文件只移除普通文件或符号链接本身，再 create_new，拒绝其他类型；持久化提交决定区分恢复分支。未提交失败先停新实例、还原环境和 pin、恢复旧服务；恢复不完整保留证据并阻断写操作。
- post1/beta2/beta3 分别使用完整 Console、后端、bootstrap.lock 和 requirements.lock，清单校验路径与哈希；补丁根或锁缺失不能降级安装。锁内唯一 `qwenpaw==目标` 必须匹配，uv 仅接收锁并 `--require-hashes`，引导用 `--no-deps`。其他版本保持既有依赖解析，不宣称全锁。
- uv 固定复制模式与 `var/uv-cache-v2`，按 UID 隔离，旧缓存保留；补丁文件不得写穿缓存。新缓存首次需下载。已知官方/历史摘要可接受，未知修改拒绝覆盖；旧资源只在 staging 按 delete_files 清单核验清理。两套 Console 重建后 post1 有 8,202 个历史删除记录；Rust 与 FPK 审计均限制为最多 12,288 条，安装清单总字节上限仍为 4 MiB。
- `RuntimeAdapter` 固定 argv 管理 venv、pip、CLI 及限定探针，不承担 Python 管理策略。激活前重定位 console-script shebang；真实 venv 验证覆盖 sys.prefix、import、脚本执行及后续 pip。
- 外壳升级保留内核 pin；适配变化经原版本事务更新，旧 post1 等价指纹不能跳过本次 auth 补丁。私有入口按完整版本集合核验，只接受清单中的已知历史 auth/entry 组合，未知或跨版本混合拒绝；摘要以源码清单与 entry_login 校验为准。
- `version_index.rs` 查询最近 10 个版本，按最早制品发布时间倒序，同时间或无日期用既有 PEP 440 规则；升级/降级独立比较版本，不看列表位置。`adapted_versions` 列出返回列表内的随包匹配项。`adapted_version` 仅兼容旧客户端，指向列表中的正式版基线。仅当 `patches/verified-version` 对应的正式版在列表内且不会引发降级时，才以 `recommended_version` 推荐和预选。`patches/retained-versions` 中的 b2、b3 仅预适配，需手动选择。外壳不会定时查源，同一时间只安装一版内核。
- 保留数据重装仅在 var 根属主/组正确且模式精确 0770 时收敛至 0750，不递归或 chown；其他权限与升级检查仍失败关闭。

## 管理台状态、导航和任务

Vue 3 是唯一前端，预编译单文件，不加载 CDN、运行时模板编译或第二套框架。main.ts 装配控制器；组件负责展示，既有控制器独占 API 和事务状态。

- 「关于 → 常见问题处理」与应用简介列出问题反馈 QQ 群 `464279226`。群号右侧小图标仅复制数字，成功时原位显示对勾；内网 HTTP 可尝试选区复制，失败时保留号码并提示手动复制。
- 四区为概览、配置、授权与备份、日志；Vue Router 内存路由保留紧凑 hash，`#version` 属概览。标题、导航、显隐和订阅从同一视图派生。导航失败降级完整单页，保留原生锚点及本地读秒，不启后台日志订阅，日志可手动读取。
- 配置和授权首次访问挂载后保留，未访问也处理已完成授权回调。健康概览不预读版本、镜像、反代或目录；已安装但版本未确认显示待确认，不能当首装。
- statusPanel 独占服务快照写入，其他面板消费只读视图；settingsPanel 独占配置操作。serviceActions 统一确认及刷新，提交前复核连接/恢复状态，阻止重复或交叉操作。
- SSE snapshot 先订阅再读首帧，合并尚未消费的通知后读当前全量快照，不回放中间状态，保留首帧生成期间通知。状态有 30 秒兜底；前台概览 metrics 共享每秒采样，无订阅即停，不回放旧指标，按 PID/starttime 关联。运行时间用本地时钟，满 24 小时到分钟，不新增状态请求。
- 合法 seq+instance 存 sessionStorage，页面重建/pageshow 只恢复观察，不重复 POST。存储失效安全降级；连接中断/观察超时不等于安装失败，任务终态独立保留。异步响应共用代次校验，旧成功或错误不能覆盖新任务或重开已销毁面板。
- 安装确认、请求、展示共用确认时目标；切换版本不能改已有任务名称。进度控制器独占观察及日志，不依赖弹窗是否挂载；弹窗管理焦点和样式清理，阶段不编造百分比。
- 鉴权展示消费明确 authStatus，缺字段为 unknown，不推断关闭。面板销毁使在途读取失效并清理定时器/监听器。fetchJson 超时覆盖头及 JSON 读取，畸形或非 JSON 不转为空数据。
- 宿主标题经同一 TrimApp 实例随分区/语言同步；普通浏览器只改 document.title。语言首装默认中文，不覆盖已有英文；主题、Miuix 和授权回调共享偏好。

## 日志、目录授权与备份

- 日志仅前台日志区订阅 `watch=logs`，SSE 传变化通知，文本由有界尾读提供；15 秒轮询兜底，后台及其他分区不读日志。先取 2000 行，随后取 100 行重叠合并，满窗口零重叠补拉一次完整窗口；筛选只作用已加载内容，不新增请求。
- 行号单调，按稳定块复用 DOM；支持高亮、复制和筛选导出。清空/切页/销毁通过请求序号淘汰旧响应，清空只在 HTTP 成功且 success:true 后清画面。空导出不生成文件。
- `/logs`、`/kernel/install-log` 共用尾读器，以捕获文件末尾为界，8 KiB 分块、最多 256 KiB，仅截断最终行（UTF-8 安全、2000 字节）；保持首残行、CRLF 和非法 UTF-8 处理。默认/上限为运行日志 80/2000、安装日志 40/500。
- 目录以 QwenPaw project_dirs 登记，资源声明四项文件授权 scope。绑定/解绑先读有效列表，只提交规范化 path 和适用 label，不写回 exists 等只读字段；异常停止写回，错误显示在目录区。解绑不删除文件。
- 权限复查仅检查 TRIM_DATA_SHARE_PATHS 内归一化后仍合法的路径。授权结果带 CSRF 的 POST 一次消费；监听先于导航，回调为同源绝对地址，恢复 5 分钟内落盘结果并在成功后清除。只在结果发布成功后返回/关闭，失败保留错误；关闭与查询协调，嵌入回调只用同源且 state 匹配消息由父页收起。
- 原生打开通过 TrimApp.ready → openFileManager，独立浏览器隐藏此入口；异常、false、失败标记或非零 code 明确报错，空响应不伪报成功。共用授权遮罩处理焦点、Escape 和恢复。
- 备份复用上游 `/app/qwenpaw/web/backups`。可选 backup:true 在停机安装 worker 中创建校验私有 preinstall-data.tar，失败中止，不新增下载端点、不自动回写数据。完整删除仅限应用自有根及共享 `.qwenpaw` / `.qwenpaw.secret`，不删外部授权目录。

## Console 与移动兼容

Console 只使用完整预构建载荷，核验 Vite 引用、压缩物与删除清单，不在用户 NAS 下载源码或运行 Vite。HTML no-store、哈希资源长期缓存，公共静态资源短缓存；登录页不初始化聊天插件，动态预加载并发限制 16，不宣称导航重叠时全局峰值严格为 16。

1.6.9 对 beta2、beta3 沿用 1.6.7 的 Agent 修复：初始化、persist 恢复和通用请求头按 sessionStorage、最近 Agent、共享存储同序读取有效值；空值、非字符串及 undefined/null 字符串不作为选择。非法 setter 保留现有选择，持久化聊天映射保留。显式非法 X-Agent-Id 在发送前报错，不把有明确作用域的写请求换到其他 Agent；有效显式头优先于通用头。该改动从源码重建完整 beta2、beta3 载荷，post1 未纳入本项修改，现有 1.6.6 包不含此修复。

保留 post1 移动聊天头部在 54px 容器内及 44px 触控行高；beta2 只对 FNAppType 宿主取消重复顶部安全区，不改变普通浏览器/PWA。iOS 长会话关闭逐气泡导航测量及 content-visibility 延迟渲染，落盘历史经 markHistoryMessages 与 SDK 分页恢复，输入监听限制实际 sender。浏览器/CDP 证据不代替真实手机长会话验收。

回归入口和选择原则统一见[架构与验证](management-refactor-plan.md)，当前结果统一见[交接](session-handoff-2026-11-04.md)，不在契约中累积旧候选测试计数。
