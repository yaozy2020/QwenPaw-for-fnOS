# 会话交接：QwenPaw-for-fnOS

## 安装日志可读性源码修复，待下次打包

2026-12-06 按用户反馈修复安装弹窗黑底深字。`.upgrade-terminal-body` 局部覆盖日志语义色，普通输出和空态提示采用亮灰，警告、错误和成功使用暗底色板，滚动条设置为暗色。服务日志继续从页面主题取得色板。

新增四种明暗主题与默认/Miuix 风格组合的 Chromium 对比度回归，覆盖普通、警告、错误、成功与空态文字，要求各自对背景至少 4.5∶1，并检查服务日志色板。去掉修复的隔离源码快照在两个浅色组合中按预期失败，默认风格空态对比度为 2.96∶1，Miuix 为 1.05∶1；修复后四项通过。相关浏览器回归共 17 项通过，覆盖安装弹窗滚动、焦点、任务完成、移动布局、主题切换和日志筛选；类型检查与生产前端编译通过，已查看四种组合及 390px 移动端截图。浏览器在一次性容器的工作区路径 tmpfs 中运行，结果在 `build/install-log-contrast-check/`。

按用户要求，本项仅修源码并随下个版本打包。当前缓存修复候选的安装日志样式仍对应其构建时源码，实机显示随下版复测。

## 1.6.3 安装缓存修复调试候选

用户反馈安装时 `console/index.html` 被判定为未知修改。官方 post1 与 beta2 wheel 内该文件均匹配清单的官方摘要，旧 beta2 签名包的补丁摘要则与当前载荷不同。真实 uv 隔离实验确认默认硬链接安装会让原地补丁写穿缓存，新 staging 可再次取得旧补丁内容；`--refresh-package` 与 `--reinstall-package` 对本地 wheel 缓存未恢复原文件。旧监督者经正常安装 API 精确复现截图中的拒绝覆盖错误。尚未取得真机失败文件的摘要。

修复在 Rust 安装器中固定 `UV_LINK_MODE=copy`，并将安装缓存切换到 `var/uv-cache-v2`，沿用按 UID 隔离和属主检查。保留旧 `uv-cache`，新缓存首次使用需要重新下载依赖。补丁预检继续核对官方及已知历史摘要。两套现有载荷内容、依赖锁及版本推荐规则沿用双载荷候选。

当前 FPK 为 `build/candidates/1.6.3-cache-copy-debug/qwenpaw-1.6.3-x86-debug.fpk`，63,391,880 字节，SHA256 `3625fb21f4372a6a077f13b0c91d19e7b7f2c36a6fa154bdaaeb2e98ea159bda`。包内两处 musl supervisor SHA256 为 `1e79723500d430e5985d573af2b8b6d0240c5b3939bb26bbb98edca0445d78f6`，post1 1165 与 beta2 955 个文件及压缩内容通过审计，确认无 META-INF 签名。

本轮 Rust 463 项、严格 Clippy/lint、运行环境契约、版本与审计一致性通过。`test-locked-install.py` 改用哈希核验的真实 uv，针对两版各执行旧缓存污染后的安装、补丁更新后同版本重装、未知缓存内容拒绝并恢复原服务与版本钉，保留业务数据标记，核验新缓存与安装文件 inode 独立；父环境显式指定 hardlink 也由监督者覆盖为 copy。该测试已对 release 和 FPK 内 musl supervisor 通过，包内平台回调 59 项通过。日志在 `build/cache-fix-check/`。测试内核使用小型合成 wheel，pip/uv 使用本地已核验制品，未把结果扩展为真实镜像下载或真机安装结论。真机安装复测仍待完成。

## 1.6.3 双载荷调试候选（历史）

保留官方 `2.3.0.post1` wheel（`ee58cb1a64f2b21e825c525f73dc44bc7941edea`）的现有完整统一网关载荷，以及官方 `2.3.1b2` wheel 的独立预发布适配。上游 PR #8719 已获批准，受上游 CI 与版本冻结阻碍尚未合入；参考已核对的 `e2cda8ff` 改动，不将 PR 分支当作正式发行版或替换已安装版本。`2.3.0` 不随包提供完整载荷。前端 FAQ 与 README 说明这一区别；补丁标记不表示推荐，beta2 不预选。

post1 原网关后端、Console、运行依赖锁、历史摘要与删除清单不变，只补了安装器哈希锁与重建输入。升级可接受这一组完全相同的旧运行载荷指纹，不为安装器元数据重建健康环境；陌生指纹仍受既有核验。两版各用自己的锁，精确安装时缺任一必需载荷不降级。先前受管限速 scope 和移动端 safe area 修复属 beta2，不追溯宣称旧 post1 已具备同一实现。

当前 FPK：`build/candidates/1.6.3-dual-payload-debug/qwenpaw-1.6.3-x86-debug.fpk`，63,392,136 字节，SHA256 `0466a254efeaf289c69a1d2bb7535cd109c5e1bf49c7700480b9578a5fe79199`，包内两处 musl supervisor SHA256 `48fce31de23ac6f66ee66dd6658f02d27ea33ed34421116247502a6e422fc71b`。无签名，post1 1165 / beta2 955 个文件及压缩旁路全部通过包审计，未部署、未发布，不代替 fnOS 真机验收。旧单载荷候选仅作历史记录。

本轮隔离验证：两套官方 wheel 用实际 pip/uv 和包内载荷通过哈希安装、版本钉、健康检查及带前缀的深链请求；为避免镜像下载 uv 超时，使用摘要已验证的本地制品和 UV 缓存，不把结果当作纯镜像网络验收。包内 musl supervisor 与两套官方 wheel 的真实鉴权模块在隔离 Gateway UDS 通过注册、入口绑定、深链请求及密码恢复。Rust supervisor 463 项、平台回调 59 项、管理台 268 项、类型检查、严格 Clippy/lint、审计一致性均通过。日志见 `build/dual-payload-check/`。

## 1.6.3 / 2.3.1 beta2 源码适配（历史）

当前 `patches/verified-version` 为 `2.3.1b2`，官方 tag 为 `v2.3.1-beta.2`，提交 `6eea07b32efa766570716ac7dbea8dcb8cd2c182`。官方 wheel SHA-256 为 `3c36cfe6f495523d4b597181e4d6cf5020e137a155a24bdc77e8f2cf0bd25746`。该 wheel 尚无原生子路径实现，因此仍需移植现有适配，而非直接替换旧 Console。对应源码补丁、955 文件完整载荷与 Python 3.12 哈希依赖锁均保存在 `patches/`；生成器支持该版本，安装前核验整套载荷。

外壳升级保留旧内核及版本钉；私有入口校验分别接受完整 beta2 与既有 post1 文件集合，混合版本失败关闭。新增 Voice 0.1.2 仅放行其明确的载荷路径，不扩大为任意 ZIP；独立插件、真实语音和 WebSocket 代理不在本次适配承诺内。源码适配阶段按用户要求不生成 FPK，不执行真实 NAS 安装、部署或上架；后续本地签名候选见下节。

本轮已验证：Rust supervisor 按 UID 前置条件分组 459 项、测试运行时 15 项及严格 Clippy；管理台 267 项、类型检查及生产构建；beta2 Console 68 项适配用例、类型检查及生产构建；载荷摘要/压缩/资源引用和 31 项静态路由契约；54 项平台回调（含 beta2 版本钉保留与精确重建）、真实 venv 契约、哈希锁安装、生命周期/配置及七点 SIGKILL 恢复。隔离真实 beta2 wheel 从阿里源完成全量哈希安装、健康及版本钉、首次注册门禁、原生登录、设置深链刷新、Bearer 预览 Cookie 恢复、重启账号保留和损坏载荷拒绝；飞牛私有入口迁移/密码恢复回归通过。证据在 `build/adaptation-1.6.3/`，不代替 fnOS 真机、语音、长稳或最终 FPK 验收。

真实 uv 0.13.12 不接受哈希锁之外再传重复的无哈希命令行 requirement；安装现在先校验锁中唯一的 `qwenpaw==目标版本`，再仅以该锁执行 `--require-hashes`。beta2 依赖锁沿用 post1 已核验的传递依赖版本，仅更换内核钉，避免无关依赖追新及镜像同步差异。测试运行时同步识别锁中的版本，避免替身误装默认版。

通用 Gateway Chromium 回归使用 `build/adaptation-1.6.3/gateway-snapshot/` 固定测试快照，避免并行会话修改夹具影响结果：先 11 项通过、1 项条件跳过，再修复快照内镜像文件非原子写导致的显示竞态，剩余安装/进度恢复/回执丢失/卸载用例定向通过，清理报告 `ok=true`。假镜像只读索引使用 HTTP，安装输入仍经生产 HTTPS 校验；未修改生产 TLS 信任。证据为 `gateway-snapshot.log`、`gateway-final-flow.log` 和对应 cleanup JSON。这是固定测试快照的分组结果，不表示当前共享工作树或完整 GitHub CI 全绿；共享夹具及工作流的并行改动不纳入本轮生产适配提交。生成器最终重建的 manifest 与全部 955 个出货载荷逐字节/摘要一致。

## 1.6.3 单载荷无签名调试候选（2026-12-06，历史）

`qwenpaw` 尚未完成开发者中心认领，平台手动安装提示安装文件校验失败；继续安装后又发现上一签名候选不接受修复前 beta2 的历史 `fnos_entry.py`，当前源码已增加精确历史集合兼容。应用户决定，先交付无签名调试包，不处理证书或发布。

当前候选为 `build/candidates/1.6.3-local-debug/qwenpaw-1.6.3-x86-debug.fpk`，34,013,096 字节，SHA256 `dfb0ca7bca0d27e1eb4a5fba59a3ac8ea07c375f4b0dc96251f909fa34ea61e2`；包内 musl supervisor SHA256 `a999d48e0d8866f6ed0b2603ac7711c0f7b19f774ccca7586bcb585b04737d5f`。以 `FPK_MODE=debug` 且清除 `FNPACK_KEY/FNPACK_CERT` 构建，未读取签名私钥；确认无 META-INF 签名，内容、执行位、955 个载荷及 SHA256 回读通过。旧 beta2 兼容回归先失败后通过；最终隔离 Rust 全量 461/461、平台回调 59/59、前端 267/267、类型检查和严格 Clippy 通过。真机 101 已定位为默认管理端口 18091 被旧监督者残留占用；卸载/重装现在即使缺 PID、venv 和 Gateway socket，也会只收尾唯一且路径、参数和身份匹配的旧监督者。内核、内部管理及反代启动/修改均有占用回避，实际管理和内核端口原子落盘并供健康检查、状态及后续停止读取；显式内部测试端口仍失败关闭。两类动态端口及丢失登记后的卸载/重装均已在隔离 release 回调中通过。失败安装会清理 `/var/apps/qwenpaw` 及应用日志，且原回调只把汇总错误写入 `TRIM_TEMP_LOGFILE`；当前包已把具体 `service start` 原因接入该平台错误通道。真机随后确认子进程以 101 提前退出，新增回归又证明其输出未进入平台提示；当前包只截取本次启动新增日志末尾最多 4 KiB 一并回传，模拟 101、实际错误文本及历史日志隔离均通过。版本语义已拆分：`adapted_version` 只说明补丁适配范围并驱动标记，`recommended_version` 只负责默认选择；当前 beta2 返回补丁匹配但推荐为 null，新装须由用户明确选择，不再把测试版预选误作稳定推荐。移动端顶部回归另已修复：飞牛默认原生导航栏与根布局顶部安全区重复叠加，现仅在 `FNAppType/` 宿主中取消该顶部内边距，独立全屏页面不变。Console 布局 18 项、生产构建、载荷完整性、源码补丁重放及 Python 3.12 静态契约 31 项通过；真实 beta2 中以 CDP 模拟 48px 顶部安全区后，飞牛根布局实际 padding 为 0，400×800 截图无遮挡。此包只用于本地验证，不可上架；认领后须基于届时当前源码重新签名并重新验收。

## 1.6.3 安全复核修复与本地签名候选（2026-12-06，历史）

外部复核后按实际边界处理：保留上游默认的回环免鉴权白名单，避免破坏本机 CLI 与正常访问；这是用户明确接受的本地信任边界，不作为漏洞修复。独立反代登录限速的断链已修复：只有核验 supervisor PID/UID 的私有 Unix 通道才把 `x-fnos-managed-client-ip` 转为 `fnos_managed_client_ip` scope，直接 TCP 伪造头不进入 scope；限速回归 6 项通过。pip/uv 引导安装只读取随包 `bootstrap.lock` 的唯一条目并启用 `--require-hashes --no-deps`，当前锁为 pip 26.2.2、uv 0.13.12；后续适配按上游 `qwenpaw/utils/runtime_environment.py` 声明重新生成，Rust 不维护固定版本。真实隔离 venv 已核验这两个引导工具及双阶段哈希锁安装。`requirements.in`、`constraints.txt` 和 `bootstrap.lock` 已纳入载荷与生成器。

生产代码中的 `QWENPAW_TEST_REINSTALL_PID` 已删除并加入 FPK 拒绝标记；安装器输出的单行待处理缓冲限制为 4096 字节，更新日志缓存最多 32 项；`.gitignore` 已排除常见签名材料扩展名。真机手动安装发现修复前 beta2 的 `fnos_entry.py` 与当前逐字节白名单不一致，导致已迁移入口的内核被拒绝启动；已按旧文件 SHA256 `d8d710885d84d0f1ed2361285e9ef280c206f72923fd5e338ef2469d378d72f1` 增加历史集合兼容，其余两个文件仍须匹配当前 beta2，混合文件继续拒绝。该用例先在原实现失败、修复后通过。CSP 内联构建、同源 iframe、旧 HTTP 索引查询与公网端口分配等其余记录按原设计或未确认项保留，不把本候选描述为已消除全部审查风险。

最终 FPK 为 `build/candidates/1.6.3-local-signed/qwenpaw-1.6.3-x86.fpk`，34,263,015 字节，SHA256 `fc983a3020d57405ce1c3e2626ea2bc62a2457748dba3274191bc2cde5ba48af`；包内 musl supervisor SHA256 `35f1e0d43191d70300f1bed87e8c2150896756ff3d235bdad5138776cc03ba07`。使用 fnpack 1.3.4 和本机有效开发者证书签名；包内证书与签发原件逐字节一致，SHA256 校验和回读通过。

本轮新增 `META-INF/checksums.json`、`developer.crt`、`signature.json` 的白名单、完整文件摘要及 `FNPACK-SIGNATURE-V1` 编码 RSA-SHA256 验签；构建只清理本次临时目录的默认 ACL 并归一权限，不放宽组/其他用户可写拒绝。审计自测覆盖有效签名、文件/签名篡改、元数据缺失及 owner-only 生成文件。

实际通过：Rust 459 项、严格 Clippy/lint、前端 267 项、类型检查、生产构建、955 个载荷摘要、Python 3.12 Console 静态 31 项、平台回调 54 项、真实 venv、哈希锁安装、Supervisor API、生命周期/配置、七点 SIGKILL 恢复、root Gateway 断连专项及 Chromium Gateway 12 通过、1 项既有条件跳过；浏览器和进程清理核验通过。原生注册/登录/迁移/密码恢复隔离回归全流程通过，覆盖包内 Vue 桌面绑定与密码恢复、重启后账号和加密记录保留、旧密码及旧会话拒绝，以及直连与独立反代登录进入 Console；测试夹具仅同步当前公网未注册失败关闭、跟随系统语言和迁移后静态状态契约，证据为 `build/security-fixes-1.6.3/entry-migration.log`。未执行真实 fnOS 安装/升级/卸载、证书注销状态/账号归属联网校验、真实语音或长稳验收；本地签名候选不是上架放行。

## PR 8719 合入后的内核适配

2026-11-27 核对时，PR #8719 已同步上游 `main`，PR 仍开放，分支头为 `9d2544feb`。fnOS 外壳 `1.6.0` 随包提供的是官方 `2.3.0.post1` 的适配载荷，已移植的 PR 改动记录到 `286c6556`。FPK 从本仓库复制预构建载荷，PR 分支推进不会改变已安装实例或当前重打的包。[上游 PR](https://github.com/agentscope-ai/QwenPaw/pull/8719) · [出货版本](../patches/verified-version) · [打包脚本](../build.sh)

**首次切换以官方发行的 wheel 为准。** PR 合入后，先核实目标 wheel 的确切版本，确认它同时包含子路径后端和配套 Console。对该版本直接使用官方实现，沿用 `2.3.0.post1` 的实例继续按原版本钉使用现有载荷。只替换旧内核的 Console 会导致前后端不匹配，例如新版 Console 从 `qwenpaw-base-path` 元标签取前缀，post1 后端只提供 `<base href>`。

首次接入时验证以下三处：

1. **挂载路径。** Supervisor 和 Gateway 目前都按 `.qwenpaw-base-path-patch` 标记判断内核是否支持子路径。接入官方 wheel 时，两处须识别同一项原生能力，使内核收到 `QWENPAW_BASE_PATH=/app/qwenpaw/web`，Gateway 只对需要兼容的旧内核改写路径。用桌面深链刷新、静态资源和 API 请求确认前缀只出现一次。[内核启动](../supervisor/src/kernel.rs) · [Gateway 转发](../supervisor/src/gateway/web_proxy.rs)
2. **登录。** 飞牛桌面绑定依赖私有 Unix socket 和适配文件校验。用已有绑定重启，确认桌面能进入原账号，同时验证独立反代上的原生登录。[入口兼容检查](../supervisor/src/entry_login.rs)
3. **升级与恢复。** 在隔离环境验证目标 wheel 安装、重启后的健康探测能读到目标版本，覆盖平台回环 `/api/version` 探测。验证安装失败时旧 venv、版本钉和服务能恢复。[安装事务](../supervisor/src/install/mod.rs) · [平台探测与恢复](../supervisor/src/platform.rs)

后续官方版本沿用已验证的子路径接口时，复跑这些兼容回归即可。仅在上游接口或 fnOS 专用行为发生变化时修改对应适配，无需逐版重做 #8719 的移植。

## 历史交接记录

- `1.5.5` iOS 长会话修复候选：在 1.5.4 已验证的移动头部、动态标题与上架材料基础上，同步当前 Console 工作树已有的四项长会话缓解：iOS 关闭逐气泡导航测量与 `content-visibility:auto`、历史恢复补分页标记、收窄输入区 DOM 监听。目标回归 54 项、生产构建、包内 Gateway 2 项、FPK 审计及双构建字节一致性通过。候选 `build/candidates/1.5.5-ios-long-chat/qwenpaw-1.5.5-x86.fpk`，SHA256 `ec4be05988f73ac11d190f5c6909776b45dacfbe5dfe3a28854ddc3423677a11`。真机 iOS 私有属性分支与长会话滚动仍须实机验收，不推进或打包 1.6。

- `1.5.4` 上架筹备（门禁未放行）：当前只使用 1.5.x，门禁全部通过前不得推进或打包 1.6；提前生成的 1.6 候选已作废删除。真机发现的上游聊天页移动头部挤压及控制台原生标题不随页面变化已修复，并通过源码、隔离复测和最终 1.5.4 FPK 包级验证。最终候选 `build/candidates/1.5.4-mobile-title/qwenpaw-1.5.4-x86.fpk`，SHA256 `a7c9841b431348138b01f310e30509562743c71df9286dd07efaae261182fbec`，双构建字节一致；未执行飞牛应用中心验收，不推进或打包 1.6。申请材料和逐项验证状态见 `store-submission-1.6.0.md`。不自动提交上架、部署、commit、push、tag 或发布，本地结果不替代最终 FPK 的飞牛应用中心真机验收。

- `1.5.4` 本地验证基线：候选 `build/candidates/1.5.4-store-prep/qwenpaw-1.5.4-x86.fpk`，SHA256 `baa15a7d7cbee03081bedb0c9bb6021a6cc887ee49ec83cc2b838d9927423bcf`。前端 191 项、Rust 428+13、严格 Clippy/lint、双浏览器 Gateway、真实反代端口、release API、7 个 SIGKILL 断点、平台回调、真实 venv、包内 Chromium 2 项、FPK 审计及双构建字节一致性通过；musl Gateway 26 项中 24 通过、2 项因隔离环境外部属主能力明确跳过。未执行飞牛应用中心验收。

- `1.5.3-5` 候选：`build/candidates/1.5.3-5-frontend-final/qwenpaw-1.5.3-5-x86.fpk`，33,995,813 字节，SHA256 `1ae4d51e6d108b04344cde60fe55e451bb1db7be83546e76b80dc8dad8a3d59c`。收敛主题色同步、日志筛选清除、自动滚底状态及原生安装弹窗焦点循环修复，包含此前组件化、导航、授权回调和 UI 优化。前端 177 项、类型检查、生产构建、preflight、完整 FPK 构建及 1150 个载荷摘要审计通过；未执行飞牛应用中心验收。

- `1.5.3-4` 候选：`build/candidates/1.5.3-4-dropdown-ui/qwenpaw-1.5.3-4-x86.fpk`，33,995,799 字节，SHA256 `474004b54fd6e81d6aa3711c2f0791457728f08d6cd47cada2c0a8583381563a`。优化版本弹层可视定位，移动端下载源改为文档流展开，保留此前组件化、导航与 UI 优化；另包含主题色同步、日志筛选清除、自动滚底状态及原生安装弹窗焦点循环修复。前端 177 项、类型检查、生产构建、preflight、完整 FPK 构建及 1150 个载荷摘要审计通过；未执行飞牛应用中心验收。

- `1.5.3-3` 候选：`build/candidates/1.5.3-3-ui-refinement/qwenpaw-1.5.3-3-x86.fpk`，33,994,602 字节，SHA256 `efd4d8a6f10283a0534a30bb5ed7ada298f4ed5396712b3fd6a39246e838650d`。优化版本列表信息层级、键盘滚动边界与移动端卡片/日志控件，保留此前组件化和导航优化。前端 177 项、类型检查、生产构建、preflight、完整 FPK 构建及 1150 个载荷摘要审计通过；未执行飞牛应用中心验收。

- `1.5.3-2` 候选：`build/candidates/1.5.3-2-navigation-ui/qwenpaw-1.5.3-2-x86.fpk`，33,994,782 字节，SHA256 `3a2afc4ccb60e5f8c0149db2457bf6cfa892b63593ebd4206ef1bae7e01c3048`。合入分区导航历史切换、全屏 Web 宿主返回和授权回调双主题样式，保留组件化与最新 UI。前端 177 项、类型检查、生产构建、preflight、完整 FPK 构建及 1150 个载荷摘要审计通过；包内 Chromium 2 项真实 Gateway 回归与清理核验通过。未执行真实 fnOS App 或应用中心验收。

- `1.5.3-1` 候选：`build/candidates/1.5.3-1-componentized-ui/qwenpaw-1.5.3-1-x86.fpk`，33,994,286 字节，SHA256 `6f67dd895d6e95b22d78b798b95e767936888c75a931bd1b1bfef74792c1e4cc`。合入下载源选择器、原生登录/密码重置对话框、品牌图标与弹窗/外部关闭工具的组件化，保留最新 UI 和文案。前端 177 项、类型检查、生产构建、preflight、完整 FPK 构建及 1150 个载荷摘要审计通过；包内 Chromium 2 项真实 Gateway 回归与清理核验通过。未执行飞牛应用中心验收。

- `1.5.2-1` 候选：`build/candidates/1.5.2-1-ui-polish/qwenpaw-1.5.2-1-x86.fpk`，33,993,049 字节，SHA256 `8806ffec84c5d5055f6f25020f9560f06eb6791de8d5ce37273106a7ad7ccb0c`。打包最新品牌橙、桌面侧栏、卡片与移动磨砂导航美化，保留 DSH 日志阅读布局，并包含安装引导、状态、关于页与 README 文案优化。前端 177 项、类型检查、preflight、完整 FPK 构建及 1150 个载荷摘要审计通过；未执行飞牛应用中心验收。

- `1.5.1` 候选：`build/candidates/1.5.1-dsh-logs/qwenpaw-1.5.1-x86.fpk`，33,991,281 字节，SHA256 `bb67ad95668693486c0b6e89f4b21bd4f8ce3cb068a8a25d2e579deef2928270`。按 DSH 参考布局优化日志页：导出与自动滚底直接可见，筛选、复制、实时刷新和清空默认收进原生展开区；浅色主题使用轻底等宽日志，保留错误、警告与成功语义色。未改变日志窗口、读取、筛选、订阅、导出或清空协议。前端 177 项、类型检查、生产构建、preflight、版本/审计一致性、完整 FPK 构建与 1150 个载荷摘要审计通过；从最终 FPK 提取的页面和 musl supervisor 在 Chromium / WebKit 各通过 2 项真实 Gateway 回归，覆盖管理工具展开、日志追加与退订、清空、安装恢复和卸载，双端清理核验通过。未执行飞牛应用中心验收。

- `1.5.0` 候选：`build/candidates/1.5.0-pr8719-ui/qwenpaw-1.5.0-x86.fpk`，33,992,055 字节，SHA256 `72895c2a4b6cd3f567c58499b922a7afc3d83e94fa8b6e61dae21a480d46db5c`。跟进 PR #8719 至 `e2cda8ff`，只向 2.3.0.post1 载荷新增 Desktop、托管 env CLI 与 PawApp 三处前缀修复；独立 Data 插件不随包更新。管理台合入日志级别/关键字筛选、筛选结果复制、长日志合并与分块渲染优化、弹层和定时器清理、视觉及键盘交互优化；移动端日志控件保持至少 44px 触控目标。上游新增回归 4 项、前端 177 项与类型检查、隔离 root/network namespace 的 Rust 428+13、严格 Clippy/lint、preflight、版本/审计一致性、完整 FPK 构建及 1150 个载荷摘要审计通过。Chromium / WebKit Gateway 各 12 项通过、1 项因自动反代 fixture 未启用而按既有条件跳过，清理核验通过；从最终 FPK 提取的 musl supervisor 与页面另通过包内 Chromium 2 项，清理核验通过。未执行真实语音、独立 Data 插件或飞牛应用中心验收。

- `1.4.7-3` 候选：`build/candidates/1.4.7-3-voice/qwenpaw-1.4.7-3-x86.fpk`，33,992,950 字节，SHA256 `71f0093b27f85ea211c67d6067613b838823d952d6a6cb072891c93a285d7384`。跟进 PR #8719（a890f6c2），保留 fnOS 私有入口和静态缓存，仅更新 `_app.py`、Ingress，新增 `channel_protocol/models.py` 和 bundled Voice ZIP；1147 个载荷文件哈希全部匹配。Chromium / WebKit 包内完整 Gateway 各 13 项通过，Data HTTP 桥接四种前缀通过，Voice 根路径与 `/app` 的 HTTP `200/204`、WS `101` 通过，venv 契约 107 项、管理边界自测、前端 177 项、Rust 428+13、严格 Clippy/lint 和 FPK 审计通过。同绝对路径两次构建字节完全一致。未执行真实语音、Cloudflare/Twilio 或应用中心验收。

- `1.4.7-2` 文案修订：面板按本包是否提供对应适配补丁标记版本，镜像不作速度或适用范围承诺。向导去掉恢复保证并保留删除不可撤销提示。未改变默认选项、安装流程或内核补丁。候选 `build/candidates/1.4.7-2-copy/qwenpaw-1.4.7-2-x86.fpk`，SHA256 `57eba0a84b49905803c808d530538dc355fa4670acc6b3c7ee2dc5ba7b93262a`。前端类型检查、175 个前端用例、FPK 审计和包内 Chromium 版本选择专项通过；未在飞牛应用中心执行本版升级。

- `1.4.7-1` 候选：`build/candidates/1.4.7-1-pr8719-picker/qwenpaw-1.4.7-1-x86.fpk`，SHA256 `b5dbfa5b8fb81fe295608770f716c14d7f9ae726193cb96ea736636e7696e510`。跟进 #8719 到 `15614b27` 对官方 post1 适用的本地客户端改动；相比 1.4.6，仅 8 个后端载荷新增或变化，内核 Console 资源未变。包内 1145 个文件摘要全部符合清单。用包内 Chrome 桥接和官方 wheel 在隔离回环服务中验证无前缀、飞牛前缀、空格和中文路径均取得 101、收到 `hello_ack`。Vue 首页使用单一面板内版本列表，选择不发起安装。前端 175 项、Rust 428+13 项、严格 Clippy/lint、包审计通过。包内选择器在 Chromium 和 WebKit 实测，可见列表在 390/1280px 宽度内且每行至少 44px。Chromium 综合 Gateway 12/13：剩余一项在安装、回执丢失与卸载流程的最后一个网络断言失败，除故意丢弃的 POST 外还观测到分区切换中的 SSE GET 取消，不记作全绿。没有执行本版应用中心升级、独立插件或真实 Chrome 扩展验收。

- `1.4.6` 在配置 → 访问鉴权中为飞牛管理员提供原生密码恢复。新密码直接设置给原账号；不进入首次注册，不改桌面绑定。需已启动的匹配适配内核，不做无人值守的真实账号重置；本版尚未经飞牛应用中心升级验收。最终候选 `build/candidates/1.4.6-native-password/qwenpaw-1.4.6-x86.fpk`，SHA256 `00deaf0af3ae3089d20a6309b47df91a7c77ceca9aef7e102c4c7df32c92d208`。包内页面及监督者配合真实原生鉴权路由在隔离 Chromium / WebKit 完成设置新密码、用原用户名进入聊天、旧密码与令牌拒绝、重启后仍生效的闭环，未使用真实用户账号。前端 175/175、Rust 428+13、严格 Clippy 及 FPK 审计通过。额外的三个管理操作组合 E2E 在密码失败提示断言之后，均因未选目标版本而等待禁用的 `#btnUpgradeAction` 超时；不记为整包全绿。

- `1.4.5-1` 恢复安装修复已实机验收：保留数据卸载后将 var 根精确置为 0770，再通过应用中心安装修复包；根目录收敛为 0750，2.3.0.post1 自动恢复且原测试账号登录聊天成功。随后执行删除数据卸载，应用未安装、进程与 18088 停止，应用目录仅剩空目录。候选 `build/candidates/1.4.5-1-retained-reinstall/qwenpaw-1.4.5-1-x86.fpk`，SHA256 `0c930f1ef444509b78d02144ea3760d69d2150743615d4474d88ad21269afac6`。
- `1.4.5-1` 前端调整：概览两处运行时长统一显示精度：满 24 小时从秒折叠为分钟，资源采样不变。前端 174 项通过；从 `build/candidates/1.4.5-1-uptime/qwenpaw-1.4.5-1-x86.fpk` 提取页面与监督者，在隔离 Chromium 中推进浏览器时钟，验证跨天后两处均按整分钟显示。本轮未部署 NAS。
- `1.4.5` 优化管理台首次打开、手动刷新、概览资源读秒与启停反馈；不改变四分区、原生鉴权、内核版本钉或停止核验。版本元数据慢时先显示进程，版本标为「待确认」。本版未在应用中心升级，继承未决发布门禁。
- `1.4.5` 候选：`build/candidates/1.4.5-monitor/qwenpaw-1.4.5-x86.fpk`，33,912,590 字节，SHA256 `2989bde9912b87378a5ed8b8d7eddd09f9669c30ddadfc89a83ebb0d53564493`。最终包内页面与 supervisor 接入隔离 Gateway 和真实受管测试进程。Chromium / WebKit 各 3 项通过：同一慢探针条件下，从导航到已安装状态分别 111 / 207 ms；手动刷新 60 / 48 ms；连续两次资源帧间隔分别 999、1000 / 1000、999 ms，期间没有额外全量状态 GET；启/停响应到确认显示为 5/3、6/6 ms。这些是单次本地观测，不是 fnOS 桌面、真实 Python 冷启动或远程网络的延迟保证。
- 上一候选 `1.4.4`，在 `1.4.3-2` 子路径修复上优化 Vue 首屏挂载。首次打开配置或授权与备份才创建对应控件，切换后保留；不改布局和后端。本版未做飞牛应用中心升级，继承未决发布门禁。
- `1.4.4` 本地候选 `build/candidates/1.4.4-vue-panel/qwenpaw-1.4.4-x86.fpk`，SHA256 `ba8d88c3bdd469fbf2bf4b4f54a318d57be827f5136f121eabf38ee8996205d5`。同一健康状态夹具中，优化前与包内首页 DOM 元素数为 329 / 274；这不是首屏耗时或内存测量。前端 172/172、类型检查、包审计通过。使用最终包内页面和监督者测试版本选择、备份说明往返及日志追加，隔离 Chromium / WebKit 各通过 2 项。
- `1.4.3-2` 远端实机：全新安装、桌面注册/登录/刷新、1138 个补丁摘要、doctor 与 Chrome URL、保留数据卸载通过；恢复安装因 var 被平台改为 0770 而失败。删除数据卸载未执行，Data 与 Chrome 扩展安装器不在此 FPK 内。不可作为后续版本或完整插件验收证据。
- 上一轮 `1.4.3-1` 的本机真实 Chrome / fnOS 桌面验收：原生会话进入带前缀的聊天页，刷新保持路径；Creator、Data 未安装，语音/WS 未执行。不可作为 `1.4.4` 的实机证据。
- `1.4.3` 退役新设反代密码及空密码清除。保留旧密码直到原账号核验并明确切换。不改变原生首次注册、本机服务端口与飞牛入口绑定；继承以下未决发布门禁。
- 1.4.3 本地候选 `build/candidates/1.4.3-native-auth/qwenpaw-1.4.3-x86.fpk`，SHA256 `92b9e9a3874f5a69d792cb1ba98a5cbc45cb97751df957ae30a92644590084c3`。最终包通过内容审计和隔离 Chromium 原账号登录/退役旧密码回归；前端 166 项、Rust 限并发 424+13 项。此前 WebKit 流程失败：隔离夹具以 shebang 脚本假扮 venv 解释器。PID 缓存过期后强制读取状态，可稳定得到内核 HTTP 200 而监督者报告 PID 0。夹具改为 venv 路径下的真实解释器启动 `-m qwenpaw`，保留到期后重新识别的断言。未调整生产身份核验、未换包。最终 FPK 在 Chromium 与 WebKit 上均通过原账号登录、旧密码升级、取消/失败保留、确认/重启与敏感业务请求拒绝的隔离回归；不是 fnOS 真机验收。隔离证据 `build/validation/1.4.3-native-auth/confirmed-{chromium,webkit}.log`。
- 1.4.3 飞牛测试机升级：经官方 HTTPS 应用中心手动上传同一 FPK；升级前 manifest 为 1.3.5-3，原生账号已初始化；升级后 manifest 为 1.4.3、内核返回 2.3.0.post1，已安装 supervisor SHA256 `d07d2fa0e19b288cac33c841b2cdd22d3fbb9925689e7de9472990b95d91fb59` 与包内一致。管理员从应用中心打开控制台，在「配置」读取到原生账号、管理员已创建、外部监听未选中。两个实际入口均仅监听回环，分别使用原生会话验证：匿名 401、原账号登录及核验均为 200。未修改测试机外部访问范围、未专门构造旧密码、未测试数据恢复或长稳；测试机结果不替代这些门禁。未正式发布。
- `1.4.2` 新增可选安装前 tar 备份及离线恢复指引；概览常显统一版本选择框。继承以下未决发布门禁。
- 1.4.2 候选 `build/candidates/1.4.2-panel-backup/qwenpaw-1.4.2-x86.fpk`，SHA256 `ffe2c44f5e5a1c249b8a8d512643442557a75de1aa11a63e63676efefd012986`。前端 165/165，类型检查、Clippy 与 FPK 审计通过；从包内取 supervisor 和首页，在隔离 Gateway 上 Chromium / WebKit 各通过新流程 1 项。Rust 限并发 424+13 全过；默认并发首轮有两项非本次功能的失败（启动测试脚本 ETXTBSY、日志订阅空闲断言），不视为已修复。备份测试经过失败的安装器、离线解 tar 和重复安装不覆盖验证。证据在 `build/validation/1.4.2-panel-backup/`，不是手机真机或完整发布验收。
- 上一候选：`1.4.1`，未发布；Vue 与 DSH 的功能边界、保留策略及差异见[管理契约](management-contract-inventory.md#141-与-dsh-的功能对照)。下文 `1.3.x` 的候选、摘要及平台验证均为历史记录，不属于 `1.4.1` 的真机证据。
- 1.4.1 发布暂缓：面板 163 项、Rust 422+13 项以及包内密码迁移通过，但隔离 Gateway 联调出现安装子进程身份未能确认、事务进入恢复状态。不要绕过身份检查或把重跑成功当作修复。证据在 `build/validation/1.4.1-vue/`；未做本版飞牛真机升级。
- 本文只保留当前状态、有效边界和下一步。历史平台证据见 `platform-validation-2026-11-03.md` 与 `unified-gateway-migration-plan.md`，不再重复粘贴旧候选摘要。

## 当前本地专项

- 当前修复候选为 `1.3.3-2`，以官方 `2.3.0.post1` 为适配基线，只携带一套完整 Console；健康 2.3.0 在升级时经现有 venv 事务迁移到 post1，失败回滚并保留用户数据。镜像明确缺少 post1 时，仅本次迁移使用官方 PyPI，原镜像设置不变。
- 登录页不再初始化聊天插件；管理日志按 50 行分组跳过屏外绘制。post1 登录页实测 24 个资源请求，真实 Rust 反代与 WebKit 隔离测量通过。
- FPK `build/candidates/1.3.3-2-mirror-fallback-20261118/qwenpaw-1.3.3-2-x86.fpk`，33,512,246 字节，SHA256 `a72ab37a62f23a0440ecefa78371d48696d73f212c20437c594cb6ca2446e575`。post1 Console 693 个测试文件、8926 项通过（2 项预期失败），Rust 406+13、静态路由 31、平台 51 项及 FPK 审计通过。
- 本机已安装 `1.3.3-1` 并迁移到 post1，`1.3.3-2` 尚未部署；真实 iOS、生产网络与 24 小时稳定性未覆盖。旧候选结果只作为历史证据。
- 本轮不自动 commit、push、发布或部署；只读现场和独立目录、端口、容器的隔离测试不等同于授权替换已安装服务。

## 历史候选（1.2.7-7）

- manifest：`1.2.7-10`。
- FPK：`build/candidates/1.2.7-10-console-cleanup-20261117/qwenpaw-1.2.7-10-x86.fpk`。
- 稳定路径：`build/candidates/latest/qwenpaw-latest-x86.fpk`。
- 大小：23,854,964 字节。
- FPK SHA256：`2034c7034047e420ec0669e0463c4948f71d2fdb44e68766330538c7782bc373`。
- 包内 musl supervisor SHA256：`b7229a4c2159627dfc2f74022ef133b0b8452b1987e9a3586e677eeee2dae722`。
- 这是测试候选，不是生产发布。旧候选和重复输出已清理，历史文档中的旧路径仅作审计记录。

## 当前实现

- 生产管理层使用 Rust，控制台在 1.3 候选使用 Preact + TypeScript，1.4 工作树已开始迁移至 Vue 3 + TypeScript；管理页面和上游 Web 均经 fnOS Gateway，生产 CGI 已退役。
- 外壳与内核版本双轨。升级保留可用内核环境，不隐式改变用户配置、记忆或认证。
- 手机固定底栏和桌面侧栏切换概览、配置、授权与备份、日志；版本管理常显在概览内，`#version` 是该卡片的深链。
- 工作区目录以 QwenPaw `project_dirs` 为登记来源。授权恢复和连续添加已由用户实机确认可用；解绑不删除文件。
- manifest 按官方 JS SDK 要求声明 `micro_app=true`，打开目录使用 `TrimApp.ready() → openFileManager(path)`。此前 `1.2.6-5` 的双端原生打开验收保持，不自动扩展到本候选手机 App。
- Console 以官方 v2.3.0 `0a21644e90d8ba37e20035b3bfb63880872cc2a2` 为基线，源码补丁 SHA256 `aa2528c63af7078fe4d4d30e37e3eb1d4ae854f99344a9f59e470d0223766441`，动态预加载并发为 16，保留运行时 base-path 与浏览器 Cookie 清理；不再回退下载其他版本源码。`/assets` 通过内核既有 `CompressedStaticFiles` 使用 Brotli/gzip 和一年 immutable 缓存，公共静态文件缓存 300 秒，HTML 保持 no-store。删除清单包含 1,683 个新版不再使用的官方文件（原始 35,112,988 字节），删除前核验官方 SHA256 和实际父目录，变化、越界或符号链接失败关闭。生成器只接受完整 dist，并逐项验证 Vite manifest 引用存在；差异载荷目录会被拒绝。
- 历史补丁清单合并各版本 `sha256` 与 `previous_sha256`，覆盖现场旧 venv。`/proc/exe` 权限受限时回退完整 `cmdline` 并规范化两侧路径，PID、starttime 和不匹配拒绝规则不变。
- 已登记且与当前目标一致的 supervisor 直接复用，路径变化才停止旧实例；没有登记时，需存在 venv 或 Gateway socket 等历史安装证据，且只接受唯一、当前目标路径与 `serve` 参数均匹配的 orphan，二次核验后 SIGTERM。健康内核不因重装被停止，多实例或身份不明失败关闭。
- QwenPaw 2.3.0 使用原生 base-path 补丁与完整预构建 Console，代理保留配置前缀。WebSocket 仍返回 501，不宣称完整支持。

当前管理契约见 `management-contract-inventory.md`，事务与测试设计见 `management-refactor-plan.md`。

## 本轮验证

- 干净源码 Console 为 683 个测试文件、8744 项通过（2 项预期失败）；后端相关 52 项通过，新增覆盖 Brotli、gzip、identity、强缓存、公共文件短缓存与 HTML no-store。生产构建首屏 2.921 MiB raw、0.792 MiB Brotli。
- 真实 2,149,160 字节入口资源经完整 ASGI 应用验证：Brotli 593,644 字节、gzip 668,878 字节，三种编码解码后的内容一致；`/settings/models` 深链保持 no-store。
- Rust 390+13 在启用 loopback 的隔离 user/network namespace 中通过，严格 Clippy 和严格 lint 通过。一次测试 socket 冲突经定向及全量复跑后全绿，不计为远程功能回归。
- preflight、完整 FPK 构建和内容审计通过，915 个补丁文件哈希一致；版本同步、`AUDIT_REPORT.md` 和除补丁文本自身外的 `git diff --check` 通过。
- 无旧 PID 登记的隔离重装回调 8.9 秒完成，内核 2.3.0 正常运行、认证保留、无需恢复。
- `-7` 保留数据卸载隔离验收通过：supervisor 与内核进程停止、`home/venv` 删除，版本钉、共享数据及认证测试文件保留；随后按 2.3.0 版本钉重装恢复成功。证据 `/tmp/qwenpaw-127-keep-uninstall.json`。
- 远程应用中心从 `1.2.7-7` 升级到 `1.2.7-8` 成功；内核 2.3.0 `running=true`、认证保留、`recovery_required=false`。补丁指纹变化触发了内核安装事务，日志出现获取 uv 和安装依赖，不写成无重建升级。
- 同组 80 个资源直连重放：`-7` identity 4,539,601 字节、0.356 秒、CPU 0.340 秒；`-8` Brotli 1,197,132 字节、0.357 秒、CPU 0.380 秒。传输减少 73.63%，单次 CPU 未下降。
- 真实浏览器 `-8` 冷加载 139 个资源、2,929,397 编码字节、页面错误 0；warm 的 139 个资源全部有 immutable，编码传输为 0。`-7` warm 同数为 127/139 有 immutable、625,829 编码字节。冷加载样本的资源数和等待窗口不同，不比较其总耗时。
- 两版各自 10 秒空闲采样均为 0.020 秒 CPU；报告中的启动期高占用不能作为当前稳定空转基线。`-8` warm 另有 1 个无对应响应的 aborted 请求，页面错误为 0。
- 证据汇总：`build/validation/1.2.7-8/summary.json`。未发送模型请求或删除用户数据。
- 中间 `-9` 因把差异载荷作为完整 Console 输入，误删 `internalFileLinks-CvVEwrm1.js` 等必要文件并出现 404，已明确拒绝。`-10` 改用完整生产 dist，并增加 manifest 引用完整性门禁。
- 本地真实 `-8 → -10` 升级回调 21.6 秒，2.3.0 running、无需恢复；Console 为 1,145 个文件，必需资源存在。
- 远程 `-9 → -10` 升级成功，认证 protected、recovery_required=false，聊天页资源/API/页面错误均为 0。资源文件 2,809→1,126，du 242→111 MB，表观 85→52 MB。证据 `build/validation/1.2.7-10/summary.json`。

## 待验收与已知边界

- 本轮真实浏览器为桌面 Chromium；不等同真实手机 fnOS App 复测。此前 `1.2.6-5` 的双端原生打开结论不自动扩展到本候选。
- 动态预加载本身限制为 16，但深链导航重叠时历史实测总资源峰值为 18；不宣称全局严格 16。
- fnOS logout 后旧会话仍有效是已知平台问题，用户确认不阻塞应用验收；不称会话已撤销或问题已修复。
- 官方 PyPI 直连曾出现 15 分钟无输出超时；阿里云真实上游安装/卸载通过不等于官方 PyPI 直连通过。
- 历史候选、远端 `running` 和局部平台证据均不能写成当前版本生产发布结论。

## 工作树与操作纪律

- 保留当前未提交修改；后续继续时先核对工作树，不得只依据 HEAD。
- 不用 reset、checkout 或 clean 覆盖既有修改；不自动 commit、push、tag、发布或部署。
- 隔离测试使用临时目录并核验进程身份；本轮远程升级经过用户明确授权，未发送模型请求或删除用户数据。
- `build/`、`web/dist/`、`app/www/`、`app/bin/`、`supervisor/target/` 是生成目录，不手改。
- 当前候选为 `1.2.7-10`，`latest` 指向 `-10`。保留 `-7`、`-8` 作为历史升级回归输入；`-9` 仅保留作缺陷审计，不可安装。`fpk/qwenpaw-1.2.3-7-proxy-prefix-x86.fpk` 继续作为旧版升级回归输入保留。
- 2026-11-17 已清理临时源码、测试 venv、过期 FPK 和多余 worktree；`ui-refactor` 已并入 main 后删除。上游未提交改动备份于 `build/cleanup-backup-20261117/`，远程证据归档于 `build/validation/1.2.7-7/`、`1.2.7-8/` 与 `1.2.7-10/`。两个 `/tmp/qwenpaw-payload-*` 目录因属主权限保留，未提权删除。

## 文档索引

- 项目约束与开发命令：根目录 `AGENTS.md`。
- 用户安装、功能与候选：`README.md`。
- 当前管理契约：`management-contract-inventory.md`。
- 整改架构与测试门禁：`management-refactor-plan.md`。
- Gateway 迁移和回退：`unified-gateway-migration-plan.md`。
- 平台证据：`platform-validation-2026-11-03.md`。
- 历史后端提案：`backend-design.md`，不作为当前实现依据。
