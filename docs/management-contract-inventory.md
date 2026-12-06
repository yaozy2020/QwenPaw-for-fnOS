# 管理层现状契约盘点

- 状态：按 1.6.0-1 工作树更新；本文记录源码契约，不能替代包内回归或飞牛真机验收。
- 范围：fnOS 生命周期薄入口、Rust supervisor/管理核心、Gateway、私有控制 UDS、受管运行时及 Web 客户端。
- 当前外壳工作树为 `1.6.3`，随包适配官方 `2.3.0.post1` 与 `2.3.1b2`（预发布 beta2），各自包含完整 Console、后端补丁和 Python 3.12 哈希依赖锁；官方 `2.3.0` 不随包提供完整载荷。私有入口接受完整 beta2、既有 post1，或仅 `fnos_entry.py` 为已知修复前 beta2 摘要 `d8d710885d84d0f1ed2361285e9ef280c206f72923fd5e338ef2469d378d72f1` 且其余文件匹配 beta2 的历史集合；不接受其他跨版本混合。外壳升级保留旧内核版本钉。双载荷无签名候选及其实际验收范围见 `session-handoff-2026-11-04.md`；不代表真机或上架放行。沿用 `qwenpaw` 应用标识和 `QwenPaw` 展示名称。PR #8719 跟进至 `e2cda8ff`；随包 2.3.0.post1 适配在 Voice 修复上新增 Desktop 子进程前缀隔离、托管 env CLI 前缀和 PawApp 路由上下文解析，不包含独立 Data 插件的请求体修复。目标版本列表在面板内展开，选中、取消、键盘浏览都不发起安装或二次查源；下载源、降级确认和备份继续使用原流程。保留数据恢复安装时，仅当实际 var 根属主/属组正确且平台权限恰为 0770，才把该根收敛为 0750；不递归、不修改属主，其他权限与升级检查保持 fail closed。运行时长满 24 小时仅显示到分钟，不改变采样。概览在现有 SSE 上按需订阅 `watch=metrics`，每秒只发送 PID、启动时刻、CPU 和 RSS；安装/登录状态与控制操作仍取完整快照。已安装但版本未确认不视作首装。配置、授权与备份控件按首次访问挂载，此后保留；历史导航不可用时两个分区均加载。未访问授权分区时也要处理已完成的授权回调。Vue 管理面板与 DSH 的逐项对照见下文。`1.3.x` 的性能专项及其历史证据见 `performance-governance-1.3.md`。manifest 按官方 JS SDK 要求声明 `micro_app=true`。
- 当前管理 Web 架构为 Gateway-only。G4 已实施：生产 CGI 文件、CGI 子命令、前端 action fallback、CGI 专属测试和 CI 门禁均已删除。下文按当前实现描述，不把历史 CGI 路径写作现状。

## 入口与共享管理核心

| 入口 | 当前契约 |
|---|---|
| `cmd/main` | 固定转发 `service start|stop|restart|status` 到 `qwenpaw-supervisor`；定位与 `exec` 是入口职责，服务身份校验、锁、就绪和停止策略由 Rust 实现。 |
| `cmd/*_callback` | install、upgrade、configure、uninstall 等 fnOS 回调转发固定 `platform` 子命令；向导环境变量由 Rust 校验与处理。监督者启动失败时，配置回调将具体启动原因写入 `TRIM_TEMP_LOGFILE`，不只返回汇总错误；子进程在就绪前退出时，只截取本次启动新增的 `supervisor.log` 末尾最多 4 KiB，不回传既有日志。平台回调时序/重试语义须按平台证据描述。 |
| `supervisor/src/main.rs`、`cli.rs` | 启动装配共享 `ManagementCore`；提供常驻 `serve`、`service`、`platform`、`doctor --json` 等原生子命令。常驻 `serve` 在读取配置或写盘前拒绝 euid 0，平台必须以 package 用户启动，不能依赖运行中降权。生产 CGI 子命令 `web api-cgi` / `web index-cgi` 已删除。 |
| `supervisor/src/management.rs` | HTTP、Gateway 与私有平台控制通道共用管理核心，集中操作互斥、恢复门禁、安装提交、运行时健康与初始化等管理规则。 |
| `supervisor/src/platform.rs`、`service.rs` | 分别承接平台生命周期/回调与服务管理；Shell 入口不保留安装、配置、停止或删除策略。服务身份仍先核对 PID 与 starttime；`/proc/<pid>/exe` 权限受限时回退读取完整 `cmdline` 可执行路径，两侧路径规范化后比较，读取失败或身份不匹配仍拒绝。一致 supervisor 直接复用，路径变化才停止；orphan 接管需历史安装证据且仅接受唯一当前目标，健康内核不因重装被停止，多实例或身份不明失败关闭。 |

## Gateway、HTTP 与 UDS 边界

- fnOS `qwenpaw.console` 配置 `/app/qwenpaw/` 管理入口，`qwenpaw.main` 配置 `/app/qwenpaw/web/` 对话入口，两者共用 `gatewayPrefix=/app/qwenpaw`、`gatewaySocket=app.sock` 和默认 fnOS iframe 会话链。控制台的“进入 Web 对话”在 PC 浏览器打开新标签页，在 fnOS App 内打开全屏 iframe，通过宿主返回手势或浏览器历史关闭覆盖层并恢复触发按钮焦点；不使用 CGI fallback，不裸连 QwenPaw 内核端口。
- Gateway UDS 与 `${var_dir}/supervisor-control.sock` 私有控制 UDS 分离。私有 control UDS mode 为 0600，通过 `SO_PEERCRED` 核验 peer UID，只供受信的平台私有控制操作；它不是浏览器或 fnOS Gateway 入口。
- 管理 HTTP loopback 与 Gateway 是不同传输入口，共用管理核心。不能因本机 loopback 或私有 control UDS 请求携带 `X-Trim-*` 就当作 Gateway 身份。
- Rust `web_proxy` 将 `/app/qwenpaw/web/` 下的请求代理到上游 QwenPaw Web，保留上游路径，支持流式 SSE；未迁移时传递上游所需的 Bearer Authorization，迁移后不向内核传递浏览器的 Bearer；管理系统自身的 CSRF 校验与上游请求处理相互分离。WebSocket 明确返回 HTTP 501，不能宣称已支持 WebSocket。
- Gateway 总连接上限为 128；达到上限后为新连接等待最多 2 秒，有连接结束则继续服务，仍满员才返回 HTTP 503 与 `Retry-After: 1`。SSE 独立配额保持为 8。
- **原生密码恢复（1.4.6）**：`POST /kernel/admin-password` 只接收新密码，沿用管理令牌、Gateway 管理员/CSRF 及操作互斥。内核通过现有的双方进程校验 UDS 确认已有账号和可选桌面绑定，使用原生哈希及签名密钥加密，原子替换凭据；不注销飞牛会话或解除旧反代保护。新写密码使用带参数的 scrypt 编码；旧单轮 SHA-256 记录在密码验证成功后透明迁移，密码恢复校验同时接受两种明确格式。缺账号、不兼容或状态无法确认时不回退至清空注册。旧 `/kernel/reset-auth` 不再注册，历史重置 journal 仅启动恢复读取。若兼容内核是在 Supervisor 重启后被收养的实例，接口返回 `native_auth_adopted_restart_required`，要求先从概览重启内核以重建私有通道。
- **管理 CSRF 过期恢复**：CSRF 仍有两小时服务端有效期，管理写请求不自动重放。已通过平台管理员及同源检查、Cookie 与提交值一致且签名有效但已过期的请求仍返回 403 且不执行操作，同时下发替换 Cookie 和 `csrf_refreshed`；前端提示重新执行操作。缺失、错误或不匹配的 CSRF 不轮换 Cookie。
- **当前独立 Web 反代**：新装与升级均只使用 QwenPaw 原生认证。`proxy-password-default.v1` 等旧密码 verifier 文件不读取、不覆盖、不删除；不签发或接受旧反代会话。旧管理切换与密码登录接口已退役。桌面身份绑定和管理面鉴权不变。开启公网访问前，以及公网入口每次转发前，都实时要求上游 `/api/auth/status` 明确返回 `enabled:true`、`has_users:true`；未初始化、关闭鉴权、内核不可用或响应无法确认时分别拒绝配置或返回 503，不使用面板展示缓存放行。首次注册只允许 fnOS 管理员网关：supervisor 在 var 中生成并复核 0600 的 `fnos-init-token`，启动内核时注入私有环境，网关仅对已验证管理员的注册请求覆盖注入 `x-fnos-entry-init-token`；独立 TCP、普通回环和浏览器伪造头均无有效凭据。已有账号后注册仍按单用户规则拒绝。回环独立反代和 fnOS 管理入口不经过该公网门禁。公网与访客转发只豁免明确的登录/首页、静态资源和公开 API；未知非 `/api/` 路径（包括 `/crons/*`）默认要求上游会话，载荷内转发访客也不得借非 API 路径绕过。独立 TCP 入口仅对 `GET/HEAD` 且状态为 200 的既有哈希静态资产保留一年 `immutable` 缓存，其余响应继续 `private, no-store`。公开入口的写请求须通过 Origin/Host 同源检查；无 Origin 时仅豁免不携带 Cookie 和 Fetch Metadata 的单一 `application/json` 或 Bearer API 请求，其他公开写请求拒绝，loopback 非浏览器兼容不变。外部 HTTPS 反代仍须保留原始 `Host`（含端口）。
- **登录限速（当前 beta2 载荷）**：supervisor 在受管适配内核转发时剥离浏览器伪造的 `x-fnos-managed-client-ip`，再注入实际 TCP 客户端地址；内核私有 Unix 通道在核验对端 PID/UID 后才把该头写入 `fnos_managed_client_ip` scope，载荷仅在该受管 scope 中使用此地址分桶；直连 TCP 的伪造头不会进入 scope，也不把 X-Forwarded-For 全局设为可信。保留 IP 失败次数、总频率和用户名数量限制。账号维度在最近一分钟失败达到 5 次后采用 1、2、4、8、16、30 秒有界指数退避，成功登录清零；错误密码返回 401，不再因同一用户名失败 5 次将正确密码硬锁 15 分钟。
- **查询 Token 边界**：普通 HTTP API 只接受 Bearer，不再接受任意路径的 `?token=`；文件预览不再接受长期查询 Token，仅接受 `qwenpaw_preview` HttpOnly、SameSite=Strict Cookie，路径限定为当前 base-path 下的 `/api/files/preview/`，HTTPS 时带 Secure，仍复用 JWT 过期和撤销校验。登录、注册、改密签发该 Cookie，注销清除；已有 Bearer 会话在 Console 鉴权门验证成功后通过 `POST /api/auth/preview-session` 建立 Cookie，升级无需重新输入密码。SSE 和 WebSocket 升级暂时保留查询 Token 兼容。
- **入口记录与启动清扫**：`entry_login::selected` 显式返回 IO 结果；只有 `NotFound` 表示未迁移，其他读取异常在状态、迁移、代理和内核启动路径失败关闭，不映射成业务 Conflict。启动临时文件清扫仅处理受管状态文件基名及旧 `*.tmp`、旧 `*.tmp.<pid>`、当前 `*.tmp.<pid>.<seq>` 三种精确后缀，名称相似的其他文件保留。
- **生产测试开关**：普通 Release 与 FPK 不包含崩溃注入或测试 peer 环境变量分支；七点 SIGKILL 恢复使用 `CARGO_TARGET_DIR=supervisor/target/test-hooks` 下的独立 `--features test-hooks` Release。FPK 审计同时拒绝包内两份 Supervisor 出现相关环境变量标记，包括历史遗留的 `QWENPAW_TEST_REINSTALL_PID`。
- 以下为早期版本契约，仅供历史审计；其中提到的反代密码配置、登录门禁及迁移例外均已退役，不代表当前兼容行为。与当前契约不一致时不得按历史条款执行。1.4 开发时：独立 TCP Web 反代（含 loopback）在转发页面和 API 前验证当前实例的反代会话。可信局域网 HTTP 和外部终止 TLS 的 HTTPS 共用此密码。登录提交必须带与 Host（含端口）一致的浏览器 Origin；HTTPS 保留 Secure 和 __Host- 会话 Cookie，HTTP 会话不使用这两个属性；两者都不转发给内核。默认实例由监督者指定，不接受请求指定实例；键不含端口。管理写操作 `POST /web-proxy/password` 沿用既有令牌和 Gateway 管理员/CSRF 边界，状态只报告是否已配置。飞牛 Gateway 不走这个密码门禁。未迁移实例保留受管内核原有认证，已迁移实例只接受下述两个入口。
- 旧内核的会话校验不是 HTTP 健康探针。`2.3.0` 与 `2.3.0.post1` 的标准版 `/api/auth/verify` 正常返回 `200 {"valid":true,"username":"…"}`；关闭认证时返回 `200 {"valid":true,"username":""}`。需要上游会话的反代路径即使无 Cookie/Bearer 也先请求上游 verify，再仅在 200、JSON 结构完整、`valid` 为 true 且用户名非空白，或用户名精确为空字符串所表示的禁用鉴权时转发；纯空白用户名、缺字段、非 200、`valid:false`、响应异常或已撤销均不放行。此判定不把旧会话升级成反代会话。
- **1.4.0-4 历史例外（取代此前“迁移后关闭内核 TCP/无密码拒绝访问”的约定）**：本机服务端口保持回环绑定，根路径进入原生 Console，`/api/` 由内核认证。独立反代默认无额外密码，未设或明确移除时使用原生认证，不复用迁移 owner 或本机白名单。已有密码继续生效；密码记录损坏时不放行。匹配适配的私有传输区分已核验身份和普通访客。不支持新适配的旧内核仍保留敏感 API 会话检查。飞牛入口不变。
- **1.4.0-1 迁移契约**：`POST /entry-login/migrate` 同时要求管理调用权限和内核核验的原账号会话。归属确认后才原子保存 `entry-login-default.v1`（0600，版本、实例、用户名；不存密码或令牌），不修改旧账号文件。新请求只经核验双方进程身份的 Linux 私有 UDS；平台已验证的管理员或已登录独立反代共享该单实例的授权，浏览器不取得内核管理员令牌。已迁移的内核 TCP 不承载业务请求；无效记录、未安装适配或失去原父进程时拒绝，不回退到旧登录。若仅 supervisor 意外退出、原内核存活，须在飞牛管理台重启受管内核以重建私有通道。
- **移除旧鉴权是后续版本，不属于迁移版**：对保留数据的升级与重装，先核验完整迁移记录，再停服务或改数据；缺失/损坏不能当作新装或自动分配管理员。未迁移用户先运行过渡版；真正新装才使用新初始化流程。不能简单删除旧账号文件或永久保留任一旧令牌作为万能凭证。
- 管理端鉴权状态探针复用内核 base-path：原生补丁启用时请求 `/app/qwenpaw/web/api/auth/status`，否则请求 `/api/auth/status`；不得用根路径探测已挂载的内核。只有成功的 HTTP 响应且 JSON 的 `enabled`、`has_users` 均为布尔值时才判定认证状态；非成功响应、连接失败、超时、无效响应或字段缺失/类型错误均为 `unknown`，不得推断认证已关闭。面板展示保留 5 秒状态缓存；公网反代门禁不使用该缓存，每次配置或转发都重新探测并失败关闭。
- 生产 CGI 文件、CGI 子命令、前端旧 action fallback、CGI 专属测试与 CI 门禁已删除；历史 CGI 迁移记录不属于当前生产契约。

## 配置、安装与运行时

- 配置入口统一进入 Rust 平台模块及 `ManagementCore`。`settings_transaction.rs` 对端口、日志级别及桌面入口维护可恢复事务。HTTP 和私有控制 UDS 共用运行时配置收尾：按事务返回的通知标记先清除认证状态展示缓存，再触发 SSE 状态刷新；空补丁不通知，需刷新的回滚不因返回错误而跳过通知。状态查询不应改写配置。配置向导无损回显并允许保存后端支持的全部六种日志级别（`critical/error/warning/info/debug/trace`）。镜像由 Rust 控制面持久化；向导与管理台共享 `aliyun/tsinghua/ustc/tencent/official` 五源，安装和升级向导的种子值仅在 `pip-mirror` 不存在时写入，保留数据重装及外壳升级继续沿用已有镜像。新的镜像配置与安装请求仅接受 HTTPS；旧 HTTP 记录仍可读取和用于版本查询，自动恢复安装前迁移为同地址 HTTPS 并记录日志，不静默改写为官方源。
- **端口冲突与旧监督者清理**：独立反代沿用既有动态分配。默认内部管理端口被占用且未显式设置 `SUPERVISOR_PORT` 时，绑定动态回环端口，并将实际值以 0600 原子写入 `var/supervisor-port`；启动健康检查和后续配置读取该记录。内核启动前若请求端口被占用，选择动态回环端口，原子更新 `service_port` 与内存状态，状态、代理和健康检查使用实际值。卸载及重装即使缺少 PID 登记、venv 或 Gateway socket，也只对唯一、应用路径和 `serve` 参数匹配且身份复核一致的旧监督者发送 SIGTERM；多实例或身份不明仍拒绝选择。
- 安装编排和持久化环境事务位于 `supervisor/src/install/`。当前随包适配版本安装受理后在独立 staging 执行前要求补丁目录及锁文件存在；补丁根缺失不得绕过依赖哈希锁。健康升级检查中的补丁更新判断不替代安装锁校验，缺失补丁根本身不强制重建健康历史运行环境。安装使用独立 staging/rollback venv；引导阶段通过当前下载源只安装 `payload/app/bootstrap.lock` 中的精确 pip 与 uv 条目，并使用 `--require-hashes --no-deps`；允许版本随上游安装器声明在适配时更新，Rust 代码不维护固定版本。当前适配的 post1 与 beta2 使用各自的 `payload/app/requirements.lock`，锁定 QwenPaw 本体及全部传递依赖和制品 SHA-256，安装前校验锁中唯一的 `qwenpaw==版本` 与目标精确匹配，uv 仅接收该锁并启用 `--require-hashes`，不再附加无哈希的重复命令行 requirement；锁文件本身经补丁 manifest 校验，缺失或非普通文件时拒绝安装。其他版本暂无各自锁，保持既有解析安装行为，不宣称已全面固定。uv 固定使用 `UV_LINK_MODE=copy`，运行环境与缓存拥有独立文件；旧版原地补丁可能写穿硬链接缓存，后续安装使用 `var/uv-cache-v2` 及既有的按 UID 隔离规则，旧 `uv-cache` 保留。新缓存首次使用需重新下载依赖。补丁应用仍按官方及已核验历史摘要预检，未知内容阻断事务。健康检查、版本校验及提交决定遵循事务状态；未提交失败先停止新实例、恢复环境与 pin，再恢复旧服务。恢复不完整时保留证据并阻断写操作。
- `supervisor/src/runtime.rs` 的 `RuntimeAdapter` 通过固定 argv 调用受管 Python/venv、pip、QwenPaw CLI，以及限定的 metadata/import 探针和 init。管理策略、JSON 业务、联网版本解析不由 Python 实现；QwenPaw 自身的 Python/Node 依赖仍是受管运行时要求。
- `VenvTransaction::activate` 在激活暂存环境前，由 `supervisor/src/install/io.rs` 的 `relocate_console_script_shebangs` 将匹配的 console-script shebang 调整为活动 venv 路径。`scripts/test-runtime-venv-contract.py` 提供真实 venv 的 `sys.prefix`、import、shebang/执行及后续 pip 契约检查入口。
- `supervisor/src/version_index.rs` 使用 Rust HTTP 与 HTML 解析实现 Simple Index 版本查询；管理 API 按当前排序规则只返回最近 10 个版本。`adapted_versions` 列出所有与随包补丁匹配的返回项并驱动「随包适配补丁」标记；`recommended_version` 只用于默认选择，beta 等预发布版本不得因匹配补丁而被推荐或预选。旧响应没有 `adapted_versions` 时前端可沿用旧字段识别补丁；本版不自动选择 beta2。TLS、网络可用性与 fnOS 实际镜像访问仍须按相应测试/平台环境验证。
- `cmd/lib.sh` 与 `cmd/supervisor_ctl.sh` 已删除；`cmd/main` 和平台回调为固定 Rust 子命令的薄转发入口。

## Web 客户端及任务协议

- 前端使用同源 Gateway REST/API 路径，不再基于页面地址推导 `api.cgi`，也没有 action 协议回退分支。
- 1.3 候选使用 Preact；1.4 开发工作树已用预编译 Vue 3 单文件组件替代 Preact，不并行加载两套框架。`authorizedDirsPanel.ts` 独立管理目录绑定、重新授权、解绑及原生打开；manifest 按官方要求声明 `micro_app=true`，使用 `@trimjs/web-app 0.5.0` 的 `TrimApp.ready()` 与 `openFileManager(path)`，桌面 Penpal 与手机 Flutter 由 SDK 统一适配；失败只追加 getAppMessage 是否为空、字段名和 appApi 等非敏感诊断，独立普通浏览器隐藏入口；面板显示真实返回，异常、false、success/ok=false 或非零 code 明确报错，null/undefined 不伪报已打开；`logPanel.ts` 独立管理单窗口日志合并、竞态、滚动、导出与清空；`settingsPanel.ts` 独立管理服务端口、Web 反代、镜像与认证；`versionPanel.ts` 独立管理版本查询、选择、比较与安装动作状态；`installCoordinator.ts` 负责安装确认和受理；`installProgressPanel.ts` 独占安装窗口、轮询、runId 与任务持久化；`statusPanel.ts` 负责状态竞态、SSE 快照和概览渲染；`installTask.mjs` 的 seq+instance 归属不变；`modal.ts` 和 `apiResult.ts` 共享弹窗与 API 结果类型；`pollingLifecycle.ts` 统一轮询的幂等启动、后台暂停、返回立即刷新与销毁清理；`navigation.ts` 独立管理移动导航、历史和监听器；`main.ts` 只负责页面编排，后续新交互应落在独立面板而非继续扩大主控制器。1.5.3-5 将下载源选择、原生登录、密码重置、品牌图标及弹窗/外部关闭逻辑分别收敛到 `MirrorPicker.vue`、`NativeLoginDialog.vue`、`ResetPasswordDialog.vue`、`PawIcon.vue` 和 `dialogHelpers.ts`，既有控制器仍独占 API 与事务状态。
- 1.5.7-2 起管理台以 Vue Router 内存 history 和路由表接管四个分区与版本伪分区，浏览器仍使用 `#overview` 等紧凑 hash，快速切页和原生链接保持同步；分区点击与历史事件均由路由更新驱动同一视图状态，导航失败仍降级完整单页。完整单页中的概览继续本地读秒，不启动后台日志读取。嵌入授权遮罩由 `AuthorizationSurface.vue` 管理对话框语义、初始焦点、Escape 与触发按钮焦点恢复；授权请求复用 host 优先且拒绝同名重复的 CSRF 读取和有界超时。各面板在卸载时停止轮询、延时刷新和全局监听。CPU/RSS 与进程快照分离，概览不可见时暂停运行时间计时；原始日志行带单调序号，筛选保留序号并按绝对块复用 DOM，自动刷新开关为响应式状态。下载源读取时仅规范化官方 URL 与预设末尾斜杠用于显示和选中匹配，不改写磁盘配置。
- 1.5.7-3 配置页将内核端口明确标为回环端口，只向用户呈现飞牛桌面入口与独立 Web 反代两种入口及其登录方式；已迁移实例以静态信息展示飞牛管理员会话，不再显示“已切换为入口登录”禁用按钮，未迁移实例仍保留原有显式迁移操作。安装弹窗以任务状态标识下载、安装和启动检查阶段，完成步骤同时使用绿色与勾选、当前步骤使用橙色；补充“关闭页面不会取消任务”及“最近输出仅用于诊断”的双语说明，移动端日志高度限制为 `clamp(160px, 28vh, 220px)`。这些改动不改变认证、私有 UDS、安装事务或 `seq + instance` 任务归属。
- 桌面侧栏和手机固定底栏都切换 `overview`、`configuration`、`authorization`、`logs` 四个分区，手机底部预留安全区与导航空间。`#version` 是概览下的部署版本视图；无可用分区导航时降级为完整单页。健康概览不预取版本、镜像、反代或授权列表；首次安装和已有待保存授权不因延迟加载而失效。“更新内容”入口、弹窗和请求已移除。状态以 SSE 为主、30 秒兜底，运行时长在本地每秒更新且不新增状态请求。日志取消翻页，`1.4.0-2` 起桌面和手机概览均不展示日志，也不启动日志定时器；配置、版本和授权分区不读取运行日志；首次打开日志分区读取 2000 行回看窗口，后续每 15 秒读取最新 100 行并按重叠合并；若已有窗口、满 100 行且零重叠，则补拉一次 2000 行完整窗口，仍无重叠才按日志轮转替换，后台暂停；移动端日志终端填满剩余视口，支持自动滚底、上翻暂停、按级别和关键字筛选、命中高亮、复制与导出当前筛选结果、清空；筛选只在已加载窗口内执行，不新增日志请求。1.5.1 起导出与自动滚底直接可见，筛选、复制、实时刷新和清空位于原生「筛选与管理」展开区；浅色主题使用轻底日志区并保留级别语义色。分区切换不再强制滚动，使用 160ms 淡入并支持减少动态效果。`config/resource` 声明 `trim.file.sharedAccess/userAccess/userAcl/path` 四个授权 scope。授权目录以 QwenPaw `project_dirs` 为登记来源，选择后由上游校验并直接保存，不另设权限门禁；PUT 只提交归一化 path 与非空 label，不得回传 GET 中的 `exists/nested_with/is_workspace` 等只读字段；失败固定显示在目录区域。Rust `POST /authorized-dirs/check` 仅用于重新授权后的独立权限复查，目标必须位于 `TRIM_DATA_SHARE_PATHS` 的数据共享根内，规范化后仍须留在根内；授权结果由带 CSRF 的 `POST /authorized-dirs/result/consume` 一次性消费，不再以 GET 改变状态。授权监听在导航前注册，启动时读取已落盘结果，回调地址使用同源绝对 URL；页面重建后可恢复 5 分钟内的落盘授权结果，继续 PUT 保存、显示目录并在成功后清除；面板显示授权、读取、保存、完成或错误阶段；回调页检查结果发布 HTTP 响应，失败时显示状态并停止自动关闭；内嵌卡片关闭通过同源且匹配当前 `state` 的取消消息交由父页面收起，不调用 iframe 内无效的 `window.close()`。嵌入回调由父页面收到结果后关闭，不刷新顶层控制台；原始 query 与仅含 `result.path` 的结构化结果均可进入绑定，state 校验和路径归一化保持不变；独立弹窗保留返回兜底。解绑不删除目录或文件。完整卸载仅删除应用自有 `home/etc/var` 与共享 `.qwenpaw`、`.qwenpaw.secret`，不删除另行授权的外部目录。
- 1.5.8-1 关于弹窗显示构建时注入的当前外壳版本，并保留双语常见问题；多语言字典与 Miuix 样式分别拆分到 `web/src/locales/` 和 `web/src/styles/`，不改变运行时主题或语言协议。日志筛选命中片段使用文本高亮，导出使用当前级别和关键字过滤后的已加载行，空筛选结果明确提示且不生成文件。
- 控制台标题由 `hostTitle.ts` 统一从当前分区和语言派生为「分区 · QwenPaw」。fnOS 桌面 iframe 与移动 WebView 通过现有 `TrimApp.setTitle()` 同步宿主标题，独立普通浏览器只更新 `document.title`；语言模块不再重置为固定「QwenPaw 控制台」。管理台与目录授权共享同一个 `TrimApp` 实例，不为标题增加第二次宿主初始化。
- 随包 `2.3.0.post1` Console 的移动聊天头部标题块在 768px 以下使用 4px 垂直内边距，44px 触控行高不变；52px 标题块必须位于 54px 头部容器内，不得再出现 60px 内容溢出。
- 飞牛 App 使用默认原生导航栏时，Console 仅在 user agent 含 `FNAppType/` 时取消根布局重复的 `safe-area-inset-top`，左右安全区不变；普通浏览器、PWA 与独立全屏页面继续保留顶部安全区。真实 beta2 移动视口通过 CDP 模拟 48px 顶部安全区后，飞牛宿主根布局实际 padding 为 0，截图无遮挡；真机仍须最终包复验。
- 长会话在 iOS/iPadOS WebKit 中关闭 `UserMessageAnchors`，并禁用气泡的 `content-visibility:auto` / `contain-intrinsic-size`；桌面保留 navigator。恢复、交接和重试写入已落盘消息时必须经 `markHistoryMessages` 补 `history:true`，使用 SDK 分页而非一次挂载全部历史；`ComposerAccessibilityLabels` 只监听实际 sender 容器。真机私有属性支持和长会话滚动不因本地测试自动视为验收通过。
- 备份入口复用上游 `/app/qwenpaw/web/backups`，不新增第二套备份后端。当前 `1.3.3-1` 以官方 `2.3.0.post1` 为基线，只携带一套完整预构建 Console 和对应后端文件；`ConsoleStaticFiles` 覆盖预压缩协商、条件请求、HTML 禁缓存与哈希资源长期缓存。动态预加载并发仍为 16，登录页不初始化聊天插件。清单声明官方与已核验的历史哈希，未知本地修改拒绝覆盖；旧 Console 资源仅在安装事务暂存环境中按显式 `delete_files` 核验清理，不对现用 venv 或未知文件做推测删除。健康 2.3.0 在该外壳升级时经同一事务迁移到 post1，失败回滚且保留用户数据。完整载荷直接复制，不再下载其他版本源码或运行 npm/Vite。
- 日志后端 `/logs` 与 `/kernel/install-log` 共用 Rust 尾读器：以请求开始取得的文件长度为上界，从末尾按 8 KiB 分块回读，足够所需行数即停止，最多读取 256 KiB；仅为最终返回行执行 UTF-8 安全截断（2000 字节上限，超长附省略号）。窗口首个残行丢弃、CRLF、无末尾换行和非法 UTF-8 替换语义保持不变；读取中新增内容留待下次刷新，文件缩短导致读取失败时仍按原有约定返回空列表。默认/上限仍分别为运行日志 80/2000 行、安装日志 40/500 行，安装任务身份和鉴权规则不变。
- 管理 SSE 的 `snapshot` 首帧来自当前状态；后续将尚未消费的状态变更通知合并后再读取完整快照，不回放中间状态。首帧开始前先订阅，生成快照期间收到的新通知仍可触发下一帧。`/status`、`watch=logs` 和 `watch=metrics` 的格式及使用方式不变。指标订阅共享同一份每秒采样；没有指标订阅时不做周期采样，新连接不回放上次采样。指标仍按 PID 和启动时刻关联到当前进程。
- 合法 `seq + instance` 任务身份存入 `sessionStorage`。页面重建及 `pageshow` 恢复原任务的轮询，不重复 POST 创建任务；存储不可用时安全降级。不得在无法确认任务时猜测成功或重复提交。
- 安装确认、请求与进度展示共用确认时的目标版本和动作；后续切换版本或取消另一确认框不改变已有任务的名称，语言切换仍实时生效。任务中心可见性直接由任务模块已建立的身份归属派生，不维护额外按钮状态；重建页面仍只恢复 `seq + instance`，显示通用任务名称。
- 安装进度控制器独占任务观察和日志数据，不依赖弹窗或终端元素是否挂载；`InstallDialog.vue` 负责滚动、焦点、对话框与页面样式清理。转圈、结果图标和操作按钮由单一展示状态派生，连接中断或观察超时不等于安装失败；已核验的任务终态独立保留。查看运行任务的异步响应与轮询共用任务代次校验，较早请求的成功或失败不得覆盖新任务、产生过时提示或重新打开已销毁的面板。
- 管理台的服务快照由 `statusPanel.ts` 独占写入，端口、鉴权展示和运行版本通过只读视图供其他模块消费，备份可用性与首次安装入口从该快照派生。`settingsPanel.ts` 独占配置读取和操作状态，不与状态面板共写全局对象；`versionPanel.ts` 从服务视图读取当前版本，不保存同步副本，仍保留版本列表动作所对应的版本用于判定时效。`serviceActions.ts` 统一启停、重启和卸载的确认、进行中状态与操作后刷新，确认后重新检查连接和恢复状态；请求及状态刷新期间阻止重复或交叉提交。`main.ts` 按依赖顺序装配模块，并观察首次安装条件触发延迟加载，状态模块不反向调用版本面板或页面入口。
- 管理台鉴权展示只消费明确的 `authStatus`，字段缺失时显示未知，不从缺省的 `authEnabled` 推断为公开访问。状态和日志面板销毁后使在途读取失效，不再写入视图或重建定时器。日志只维护一个已加载窗口；清空、切页和销毁通过同一请求序号淘汰旧响应，清空须收到 HTTP 成功且 `success:true` 才清除画面并提示成功。
- 管理 API 与目录授权请求共用 `fetchJson`，超时覆盖响应头等待和 JSON 读取，畸形或非 JSON 响应不转换为空数据。目录绑定和解绑须先读取有效列表，路径或标签异常时停止写回；只提交规范化路径及可选标签。权限复查须有明确的成功标记与布尔访问结果。授权窗口关闭检查等待正在进行的结果查询，避免丢弃一次性交接结果；导航失败进入统一监听器、定时器与窗口清理。嵌入授权只使用 Vue 遮罩，独立浏览器使用弹窗。
- 语言只在首次初始化时默认中文，不覆盖已有英文。

## 1.4.1 与 DSH 的功能对照

参考 [shuangji66/dsh 的管理台功能](https://github.com/shuangji66/dsh#功能特性)。对标常用管理任务，不把 DSH 的进程模型作为 QwenPaw 的运行契约。

| 管理任务 | QwenPaw 入口与差异 |
|---|---|
| 查看状态、资源占用、启停、重启与进入 Web | 概览；桌面经同源网关开新标签，飞牛 App 内打开可返回的全屏视图。没有插件或厂商账号入口。 |
| 查询版本、换源、安装与查看进度 | 概览 → 部署版本。用标记区分随包适配版本；仅后端明确的非预发布推荐可作默认选择；保留手动检查和后台任务重新附加；源失败显示旧列表但禁止安装。安装结束重新读取状态，已切换内核版本时不再采用旧列表针对上一个版本给出的「升级／重装」判断。从 1.4.2 起首页始终显示单一带标签的版本选择框；按最早制品发布时间倒序（无日期放末尾，同日时刻相同或无日期按 PEP 440 降序），只返回最近 10 个版本，升级/降级不看列表位置。多版本共存和后台自动查源明确不做；下载取消未移植。 |
| 本机端口与外部反代 | 配置；保留本机原生服务与飞牛网关的边界，独立反代只使用原生账号。浏览器进入 Web 首页而内核未就绪时，返回带「重新检查」的轻量 503 页面；不仿造内核启动阶段，也不在停机时反复轮询。API 不返回这个 HTML。 |
| 工作目录与备份 | 授权与备份；查看、绑定、重授权、解绑，按宿主能力打开目录。日常备份使用 QwenPaw 自身界面；面板安装请求可选 `backup:true` 在已停机的安装 worker 中先创建并验证私有 `preinstall-data.tar`，不新增下载端点、不自动回写用户数据。「授权与备份」始终可查看离线恢复步骤。 |
| 日志 | 日志分区查看、追尾、导出与确认清空；同一受限 SSE 仅给主动订阅的页面发送文件变化通知，日志文本仍由原来的有界尾读接口提供。后台和非日志分区不订阅，15 秒轮询兜底。 |
| 不移植 | 插件管理、DeepSeek 账号与访客管理、Node 堆/插件环境修复、可选通用 PTY 终端与快捷命令；不为对齐页面数量开放系统执行入口。 |

开发工作树中，`navigation.ts` 从 URL 片段解析当前视图；Vue 从该状态派生标题、当前导航链接和分区显隐，`#version` 属于概览。状态与日志控制器直接消费当前分区，不从 DOM 属性反推。若宿主拒绝纠正无效片段，保留完整单页，停止分区日志订阅。

本节取代前面有关版本页位置和局部 Vue 渲染的历史说明。四区、`#version`、授权回调、任务归属及现有密码策略保持兼容。管理页是编译后的单文件，不加载 CDN、第二前端运行时或运行时模板编译器。

## 验收边界与当前状态

- G0–G3 按已批准范围完成；真实手机 fnOS App 暂不纳入本轮验收，最终手机端复测仍待用户。fnOS logout 后旧会话仍有效是已知平台问题，用户确认不阻塞应用验收；不表述为已撤销或已修复。
- 官方 PyPI 直连 15 分钟无输出超时；真实阿里云 `qwenpaw==2.2.2.post1` 上游安装/卸载通过，不等于官方 PyPI 直连通过。
- 本文为静态源码契约盘点。候选和历史平台证据见 `docs/session-handoff-2026-11-04.md`、`docs/platform-validation-2026-11-03.md` 与 `docs/unified-gateway-migration-plan.md`；命令存在不代表本轮执行或通过。

项目已有回归入口包括：

- 管理/平台：`python3 scripts/test-platform-callbacks.py`、`python3 scripts/test-management-boundary.py`、`python3 scripts/test-supervisor-api.py`、`bash scripts/test-lifecycle.sh`、`bash scripts/test-config-callback.sh`、`bash scripts/test-venv-recovery.sh`、`python3 scripts/test-runtime-venv-contract.py`。
- 前端：`npm test --prefix web`、`npm run typecheck --prefix web`、`npm run test:e2e --prefix web`、`npm run test:e2e:gateway --prefix web`、`npm run test:e2e:gateway:webkit --prefix web`。
- 静态门禁：`STRICT_CI=1 bash scripts/lint.sh`、`bash scripts/preflight.sh`、`python3 scripts/gen-audit.py --check`。`lint.sh` 只执行 Shell 语法、shellcheck 和管理层边界检查；前端测试与构建由 web 作业独立执行。`STRICT_CI=1 bash scripts/test-lifecycle.sh` 与 `bash scripts/test-config-callback.sh` 在 runtime 作业复用已构建的 release 二进制，均为候选包的必过项。Release 中同一 Supervisor API 回归只执行一次，FPK 内容审计在每次 `build.sh` 内执行，不重复审计未变化的文件；双构建一致性、musl Gateway 与资产回读仍保留。

`test-supervisor-api.py` 使用普通 release supervisor；`test-venv-recovery.sh` 使用独立 `test-hooks` release。两者都应先按脚本要求构建并隔离数据目录。CGI 专属测试入口已删除。运行本文件列出的命令不意味着已完成 fnOS 真机、手机 App 或生产发布验收。
