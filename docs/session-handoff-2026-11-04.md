# 当前交接：QwenPaw for fnOS

更新于 2026-12-13。本文集中记录发布状态、当前送审物料和必要证据。现行行为见[管理契约](management-contract-inventory.md)，操作与验证纪律见 [AGENTS.md](../AGENTS.md) 和[架构与验证](management-refactor-plan.md)。

## 发布状态与日志规则

以下状态由用户确认：

| 版本 | 状态 |
|---|---|
| 1.6.0 | 首个发布版本 |
| 1.6.5 | 已发布 |
| 1.6.6 | 已送审，审核结果待定 |

用户确认 1.6.8 更新已撤回。1.6.9 已合并到 `main`，提交 `d4cfec6` 的[六项 CI](https://github.com/yaozy2020/QwenPaw-for-fnOS/actions/runs/49005123787)通过，本地未生成正式签名包。当前工作树进入 1.7.0 测试阶段，更新日志汇总 1.6.8–1.7.0。1.6.6 维持原送审记录。

更新日志按实际发布批次：单版本只写本版；多个未发布版本一起发布时才累计这批变更，不重复已发布历史。现有 1.6.6 送审包在规则明确前生成，包内仍包含 1.6.0–1.6.6 累计日志；本次文档清理保留该不可变物料，不修改 manifest 或重签包，后续说明按新规则执行。

## 1.7.0 本地测试

本轮在 1.6.9 的三版载荷上整合本地未提交的安装、配置和升级向导优化，改进多实例停服、保留数据卸载及完整删除重试。正式基线仍为 `2.3.0.post1`，`2.3.1b2`、`2.3.1b3` 仅供手动预适配。更新摘要见 [README](../README.md#168170-更新汇总)。

- 无签名测试包 `build/candidates/1.7.0-debug/qwenpaw-1.7.0-x86-debug.fpk` 共 48,293,343 字节，SHA256 `ff759ebb1d1c57540475267d4e23eeff17e52d8d59601fb297a6c746042ac785`。包内两份 supervisor 与构建程序一致，SHA256 `3273e59557b9ce3e09aea1a3c1fe1f951191056639ea86aeceea794a4602985f`。已核对版本、更新日志、向导、回调、1,591 份共享资源及逐版清单合计 3,075 个文件。
- 首包快速重启时报告已停服，新实例却无法取得 `supervisor.lock`。隔离用例保留最后一个锁引用，证实旧逻辑提前返回成功。现已在正常停服剩余时限内等待锁释放，最多 2 秒。同一用例修复后通过。新包验证了短暂占锁后同一次重启成功、持续占锁时保留登记并拒绝启动，以及 60 轮并发启停和配置回调。
- 使用新包的管理程序及隔离测试运行时，65 个平台回调场景通过。新增场景验证了升级保留自定义下载源、保留数据卸载清除运行状态、重装按原版本启动，配置、记忆、账号文件和备份逐字节不变。14 组管理 API、虚拟环境及三版锁定安装通过。
- 使用包内程序、官方 wheel 和本地缓存离线实装 post1 → b3 → b2 → b3 → post1 及 b3 新装 → b2。逐次核对精确版本、补丁和删除清单、账号、会话及桌面绑定。两组重启和损坏共享资源后的回滚验证通过。三版 Chromium 入口及版本选择通过，Beta 未被推荐或预选。
- Rust 主程序 494 项、运行时辅助程序 15 项、管理台 279 项通过。格式、严格 Clippy、管理台类型检查与构建、端口范围、严格 lint、preflight 和 FPK 审计通过。验证目录为 `build/validation/1.7.0/`，首轮及未变更模块的记录在 `initial-logs/`，修复后记录在 `logs/`。
- 真机验证用签名包 `build/candidates/1.7.0-signed/qwenpaw-1.7.0-x86.fpk` 共 48,414,395 字节，SHA256 `190214d6caae2f7ed3b983dfe31ebc9fb4bdd6160950aa72f282a3a9b819add6`。官方 fnpack 1.3.4 构建，preflight、FPK 审计、RSA-SHA256 本地验签及校验旁车通过。开发者证书指纹与 1.6.8 签名包一致。排除签名元数据和 `app.tgz` 压缩层、分别校验 manifest 中的归档校验值后，1,743 个普通文件的内容和权限与本轮已测调试包一致。签名包保留 fnpack 原始归档属主、目录及 `app.tgz` 权限，与上一签名包一致。详见 `logs/build-signed.log` 和 `logs/compare-signed.log`。
- 当前仅供验证，未送审、未发布。尚未进行本版托管 CI、fnOS 真机、手机客户端、外层 HTTPS 反代、在线模型和语音验收。证书注销状态、账号及应用归属由平台联网核验。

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

在三版候选根目录运行下面的命令。`UPSTREAM` 指向含目标提交及其源码树的上游 Git 仓库，输出目录必须尚不存在。

```bash
python3 -B scripts/prepare-base-path-source.py --repository "$UPSTREAM" \
  --version 2.3.1b3 --output build/validation/b3-source
```

`--candidate-commit` 与 `--version` 互斥。候选移植默认选正式版，需要沿用 beta 补丁时显式传 `--from-version 2.3.1b3`。候选模式校验所选补丁摘要，对无上下文插入额外核对原文件摘要，冲突时不留下候选目录。结果排除基线的四份依赖文件，仅供移植验证。按 `--version 2.3.0.post1` 重建旧版时，脚本会校验摘要并从同版载荷补齐历史源码补丁缺少的四份依赖文件和三份鉴权文件。

### 正式发行后的切换条件

1. 启动、Gateway 转发和安装健康探针共用 [runtime.rs](../supervisor/src/runtime.rs) 的 `web_base_path`。目前只认已安装的普通补丁标记文件。正式 wheel 的前后端均通过验证后，在此入口接入**原生子路径能力**，核对 `QWENPAW_BASE_PATH`，确保深链、静态资源和 API 的前缀只出现一次。
2. 验证**登录与桌面入口**时，核对 [entry_login.rs](../supervisor/src/entry_login.rs) 的完整文件集合及私有 UDS。确认已有桌面绑定重启后可用，回归独立反代原生登录、预览 Cookie 恢复、失效会话与密码恢复，确认匿名业务 API 拒绝访问。
3. 通过 [install/](../supervisor/src/install/mod.rs) 的**安装与恢复事务**验证新 wheel、哈希锁、重启健康与精确版本。失败时须恢复旧 venv、pin 和服务，平台回环版本探测仍正确。

官方接口未变时复用这些兼容回归；仅在原生能力或 fnOS 行为变化时修改适配。Data 插件、Chrome 扩展安装器和真实语音不因 PR 跟进自动纳入 FPK。

历史首发及平台证据见[首发记录](store-submission-1.6.0.md)、[平台验证](platform-validation-2026-11-03.md)和 [Gateway 迁移记录](unified-gateway-migration-plan.md)。旧候选路径只作历史审计，不保证本地产物仍保留。
