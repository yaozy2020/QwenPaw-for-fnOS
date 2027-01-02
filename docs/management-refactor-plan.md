# 管理层架构与验证指引

生产管理层已完成 Rust 集中管理及 Gateway-only 迁移；本文保留现行架构、恢复纪律与验证选择，删除已完成的 P0–P6 计划及过期候选状态。当前接口以[管理契约](management-contract-inventory.md)为准，发布状态及实际结果见[交接](session-handoff-2026-11-04.md)。历史迁移证据见 [Gateway 记录](unified-gateway-migration-plan.md)和[平台验证](platform-validation-2026-11-03.md)。

## 架构与职责

```text
浏览器 / fnOS App
  → fnOS Gateway /app/qwenpaw
  → app.sock → Rust Gateway → ManagementCore
                 ├ 管理 API / 控制台
                 └ /web/ → QwenPaw HTTP / SSE

fnOS cmd 薄入口 → Rust platform / service → ManagementCore
私有 supervisor-control.sock → 核验 peer UID → ManagementCore
```

Gateway、回环管理 HTTP 和私有控制 UDS 采用各自身份与权限规则，共用管理核心；私有控制不冒充浏览器或 Gateway。WebSocket 代理返回 501，CGI 和 action fallback 已退役。

| 模块 | 职责 |
|---|---|
| `management.rs` | 传输无关管理核心、互斥和恢复门禁 |
| `cli.rs`、`platform.rs`、`service.rs` | 固定 CLI、平台回调、服务所有权与生命周期 |
| `child_process.rs` | 按服务与受管程序的职责限制 fnOS 回调环境继承 |
| `runtime.rs`、`install/` | 固定 argv 适配、环境事务、安装和恢复 |
| `runtime_settings.rs`、`settings_transaction.rs`、`desktop.rs` | 运行配置、恢复快照、桌面入口定点更新 |
| `kernel.rs`、`procfs.rs` | 内核生命周期与进程身份。独立锁串行化过期状态扫描，扫描期间释放共享状态锁，启停与端口切换使旧扫描失效 |
| `api/status.rs` | 状态快照、事件流和鉴权展示缓存。锁仅保护缓存读写，同代查询共享一次限时探测。公网门禁逐次实时探测 |
| `project_dirs.rs` | 校验安装向导指定的共享目录，暂存选择并合并默认 Agent 的目录记录 |
| `api/`、`gateway.rs`、`gateway/`、`control.rs` | HTTP/UDS 传输、授权和代理。`api/test_support.rs` 仅供测试使用，集中维护保留端口、进程及临时目录 |
| `web/src/` | Vue 3 + TypeScript；控制器独占请求/状态，组件负责展示 |

保留单 crate，不增第二套管理服务、通用插件框架或平行安装器。工程 Python/Shell 可保留；QwenPaw 自身运行依赖经 RuntimeAdapter 调用，不承载自研管理策略。模块细节与开发命令见 [AGENTS.md](../AGENTS.md)。

## 所有权与恢复纪律

- 只允许一个管理所有者；在线服务持锁但 IPC 不可达时，不能绕过核心离线写盘。状态/doctor 不启动服务、不改配置、不清恢复证据。
- 写操作统一互斥；取消、关闭和终态收尾保持 busy，安全恢复结束后才释放。任务仍用 seq+instance，不能把持久化 operation_id、请求指纹或通用任务幂等协议当作已实现功能。
- PID 文件是提示，发信号前核对 PID、starttime、路径及身份；旧 exe deleted、受限 /proc 与 orphan 处理依当前身份策略，不按名字或 pip 子串清进程。
- 敏感 token/Socket 和事务记录保持最小权限，服务 token 不下发浏览器，不写 argv/URL/错误日志。薄回调只执行同级合法 supervisor，不依赖 target 存活或持久 helper。
- 保持已有配置与 journal 布局兼容。记录使用可判定 schema/阶段，同文件系统临时写入、文件 fsync、rename 及父目录 fsync；损坏、未知 schema、越界路径或缺少恢复依据均保留证据、停止自动变更。
- 跨外壳升级先完成旧事务恢复，再按新模板定点迁移桌面入口；旧整文件快照不能覆盖新 Gateway 配置或用户权限。
- 删除仅限规范化且核验的 TRIM 应用根；拒绝空路径、根目录、共享根和越界，不递归改变用户 ACL。完整删除不可逆，程序回滚不等于业务数据回滚。

## 事务边界

| 操作 | 成功条件 | 失败处理 |
|---|---|---|
| 安装 / 精确修复 / 补丁更新 | 停服前解析精确版本、核验组件、双锁和入口，准备独立 staging；同锁增量复用已核验依赖；激活前验实装版本与绑定能力，激活后初始化；按原运行状态和平台启动意图验健康，整组提交回执与 pin | 未提交先停新实例再恢复旧环境/pin；仅原运行且仍期望运行时恢复服务；已提交补钉收尾；归属或意图不明则阻断 |
| 端口 / 日志 / 桌面入口 | 文件、内存、入口一致，需重启时实际服务健康 | 恢复原字节、权限和内存；恢复失败保留记录 |
| 镜像 | 输入合法、原子保存、后续请求消费新值 | 写失败保留旧值；进行中安装使用受理快照 |
| 原生密码恢复 | 私有通道核验账号/绑定，原子替换哈希与签名密钥 | 不清账号、不自动重试未知结果；恢复历史 journal |
| 卸载内核 / 保留数据卸载 | 目标进程已停，运行环境清理可判定 | 保留业务数据和认证，部分失败如实报告 |
| 完整删除 | 明确选择、目标清单核验、服务及后代已停止 | 不宣称可回滚，记录未完成目标 |

外壳首次安装离线可提供管理页面，不创建管理用 Python venv。健康内核保留版本；缺损环境依合法 pin 精确恢复，无 pin 不猜版本。已有数据不重复 init。真实 venv 的 staged→active 必须验证 sys.prefix、import、console-script shebang 及后续 pip，不能只靠假解释器。

每个随包适配版本分别验证完整载荷、引导和依赖哈希锁，锁内精确版本必须匹配。uv 用复制模式隔离缓存。新源与安装仅 HTTPS，不关生产 TLS 验证。页面/静态白名单与业务鉴权、Gateway 管理 CSRF 与上游代理鉴权必须分别验证。

### 安装崩溃矩阵

以下为受影响改动的验收依据，不表示每次改动必须重跑全部组合。按**持久化提交决定与磁盘事实**判断，不能仅凭断点名推断。

| 中断窗口 | 恢复要求 |
|---|---|
| staging 完成，active 未动 | 旧代保持；首装仍未安装 |
| active→backup 后，阶段记录未更新 | 结合记录与磁盘恢复旧代，不丢备份 |
| 新代激活，提交决定未持久化 | 停新进程，恢复旧环境及旧 pin |
| 提交决定已持久化，pin/清理未结束 | 完成新代 pin 与收尾，不回滚已提交决定 |
| 恢复中再次中断 | 再次恢复幂等，无重复 init 或误删 |
| 缺备份、未知 schema、路径越界 | recovery_required，保留证据，禁止自动启动 |

配置事务重点覆盖每次写入、重启、健康检查及清理前后的 IO 错误。已提交但清理失败须如实标为待恢复，不能伪报完全回滚。SIGKILL 只验证进程崩溃；断电持久性须可丢弃 VM/测试盘，不能在真实部署制造故障。

## 按风险选择验证

先列出改动可能破坏的行为，选能发现该错误的已有用例；存在相关缺口才补测。不按改动文件数、重构名称或测试数量决定范围，不无依据重复全部测试。

| 改动范围 | 首选验证 |
|---|---|
| 纯文档 | 发布事实、引用/锚点、版本/审计清单、diff 空白检查 |
| Rust 逻辑 | 对应 cargo test、fmt；跨 target 或交付时严格 Clippy |
| 薄回调 / 平台适配 | Shell 语法、管理边界、属主与平台回调；必要的生命周期/配置回归 |
| 安装 / 配置事务 | 对应单元、真实 CLI/HTTP/UDS、故障点、环境/版本钉/服务恢复 |
| 运行时 / 载荷 / 哈希锁 | 实际 wheel/venv、锁安装、补丁清单和历史组合、静态/鉴权回归 |
| 前端逻辑 / 交互 | Node 纯逻辑、typecheck；受影响浏览器流程与后台/重建竞态 |
| 反代 / 鉴权 | 匿名及错误身份拒绝、真实 auth、来源/凭证、页面与业务 API、双层规则一致 |
| 最终包 | 内容/签名/架构审计与提取后黑盒，记录程序摘要 |
| 平台兼容 | 相应 fnOS 真实系统、应用中心、手机及外层 HTTPS 场景 |

### 测试可信度

- 记录二进制来源/摘要、依赖、夹具、用户及临时根；前置失败、端口冲突、就绪超时、未命中注入点均须失败。
- 目录隔离不隔离 /proc。目标和后代须登记身份，健康端点由受管替身持有；结束后目标退出、无关哨兵仍存活，失败也清理自产进程。
- root 专项、普通 package UID、PID namespace 和 setsid 各有前置，按需要构造环境，不为迁就夹具修改生产权限或停止校验。
- 使用本地 HTTP/TLS/index、合成 wheel 和测试 CA，不能退回互联网补包或关闭生产 TLS。真实镜像网络结果另记，不把本地缓存/替身称为完整下载验证。
- 异步用例检查受理响应丢失、旧响应乱序、seq 跨实例、重复点击、后台恢复、断连及非 JSON；不能自动重复 POST，不把未知状态显示成功。
- SSE 取消只豁免同一条已建立且按预期关闭的请求，新连接失败仍报错。日志、HTML 等特殊输入按文本处理，检查有界读取与敏感信息不泄露。
- 浏览器模拟/CDP 不等于真实手机，SIGKILL 不等于断电；局部或历史结果不扩大成当前 FPK 验收。环境失败保留日志，修正前置后复跑原失败检查。

## 回归入口

标准命令与测试构建方式见 [AGENTS.md](../AGENTS.md#开发命令)。下列是现有专项，按风险选用，不因列在此处而认定已执行：

| 领域 | 入口 |
|---|---|
| 平台与身份 | `scripts/test-platform-callbacks.py`、`test-callback-ownership.py`、`test-management-boundary.py` |
| HTTP / Gateway | `scripts/test-supervisor-api.py`、`test-gateway-uds.py` |
| 生命周期 / 配置 | `scripts/test-lifecycle.sh`、`test-config-callback.sh` |
| 恢复 / 真实 venv / 锁安装 | `scripts/test-venv-recovery.sh`、`test-runtime-venv-contract.py`、`test-locked-install.py` |
| 适配 / 原生登录 | `scripts/run-console-static-tests.py`、`test-console-static.py`、`test-entry-migration.py`、`test-rate-limiter.py` |
| Web | `npm test --prefix web`、`npm run typecheck --prefix web`、现有 Playwright Gateway 用例 |
| 版本 / 物料 | `scripts/sync-version.py --check`、`gen-audit.py --check`、`preflight.sh`、`audit-fpk.sh` |

API 使用普通 release；故障恢复另构建 test-hooks release。lint 负责语法、shellcheck 和管理边界，前端测试由独立作业执行；复用未变化的构建，不重复审计相同物料。合并前完整 CI 和发布门禁仍按相应交付契约执行。

## 包级验收与回退

最终 FPK 采用白名单 staging，审计成员、类型、路径、执行位、ABI、压缩内容、全部随包载荷及生产测试标记。`sha256-gzip-v1` 将每个 Console 文件按清单 SHA256 存在 `console-sha256/`，内容相同的文件仅存一次。已有对应 `.gz` 的原件由同版压缩文件还原。锁和后端按版本独立存储。审计和安装均须验证压缩文件，限制解压大小，并将还原结果与同版清单的原件摘要逐项比对。提取程序和薄入口执行相关核心黑盒并记录摘要，确保被测程序对应交付包。签名在作者本机进行，私钥不进仓库或云端；签名元数据可能导致整包字节不同，不强求连续签名包相同。复用缓存的双构建也不等于洁净环境可复现。

真机按声明范围验证最终包的新装、稳定版升级、配置/鉴权/入口、保留数据重装及隔离数据删除，包含实际用户、权限、平台回调顺序和错误呈现。手机、HTTPS、语音、长稳等未覆盖项须明确，不用 CI 或已送审推断通过。最低系统为 1.2.1200，安装向导目录选择使用该版本开始支持的文件夹控件。

fnOS 禁止直接原位降级；回退先恢复未决事务、确认旧包兼容 schema/layout，再经官方保留数据卸载、安装精确旧包、核验数据/入口/版本，最后再升级目标版。旧包不理解新记录时停止，不直接替换管理器接管。完整删除无法回滚，任何真实回退或卸载均需明确授权。

交付报告列明实现范围、实际检查、物料摘要及未验证项。发布按实际记录或用户确认；当前状态只在交接维护，不在架构文档累计候选历史。
