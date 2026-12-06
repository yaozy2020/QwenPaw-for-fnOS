# QwenPaw for fnOS 审计与安全审阅报告（2026-12-03）

## 元信息

- 范围：仅主项目 `QwenPaw-for-fnOS/`（分支 `ci/production-workflow`，HEAD `7619fe2`，manifest `1.6.0`）。
- 不在范围：`QwenPaw-pr8719/`、`QwenPaw-pr8719-fix/`、`QwenPaw-pr8963/`、`QwenPaw-for-fnOS-pip-bootstrap/`（上游跟踪与分支副本，非交付物）。
- 方法：**全部本地**。云端 L4 全仓扫描与 SCA 依赖 CVE 由用户明确拒绝，未执行。
- 手段：静态源码审阅（主会话 + 只读子代理复核，结论逐条回到代码验证）、单元测试、一致性门禁、只读读取本机已安装 wheel 源码。
- 纪律：未 commit、未暂存、未 tag、未 push、未发布；未运行 `build.sh`、未构建 FPK、未执行任何生命周期/运行时回归脚本；未与生产 `qwenpaw-supervisor`（PID 8296）及内核（PID 8409，127.0.0.1:18088）发生任何读写交互；用户的未提交改动（含 `web/src/theme.ts` 中删除 `syncDocumentUiStyle` 的 4 行）全程保留未动。

## 结论摘要

| 级别 | 数量 | 要点 |
|---|---|---|
| 阻断发布 | 1 | 补丁载荷 700 个文件未纳入版本控制，且 FPK 版本未递增 |
| 高 | 3 | 公网匿名可写的 `/crons/*` 鉴权绕过；依赖锁缺失时 fail-open；历史 HTTP 下载源使自动修复永久失败 |
| 中 | 12 | 账号记录可被非原子写毁掉、管理面无 CSP、任意路径探测、限速单桶、CI 失败遮蔽等 |
| 低 / 卫生 | 8 | 死代码、死导出、测试时序抖动、工作区遗留物 |

已确认**未被削弱**的核心契约：安装事务与回滚顺序、互斥与 409、PID/starttime 核验、UDS 对端身份、`TRIM_*` 删除约束、0600 原子写、`test-hooks` 不入包、scrypt 与一次性初始化密钥。

---

## 整改进展（2026-12-04，当前工作树）

- H1–H3 已修复并加入定向回归：未知非 `/api/` 路径默认要求上游鉴权；适配载荷缺锁硬失败且锁安装保留精确版本；历史 HTTP 下载源在自动恢复前迁移为同地址 HTTPS。
- 中危 M1–M6、M9–M12 已处理：认证记录错误态禁写和原子写、HTML CSP、共享根目录检查、POST 一次性消费授权结果、按 TCP 客户端分桶及有界表、sibling 属主检查、初始化密钥只读注入、错误码本地化、同请求 SSE 失败豁免和独立 CI 检查。M7 当前代码已按实时公网契约执行，无需另改；M8 的每请求实时探测性能问题未通过缓存规避，仍保留。后续复核补齐了 supervisor 覆盖注入的实际 TCP 客户端地址与伪造头拒绝，非受管 X-Forwarded-For 不会直接用于分桶。
- 后续发布复核修复：回调测试契约同步现有 `-O` 属主检查；公网登录白名单改为实际存在的 `online.svg`、`qwenpaw.png`、`logo-dark.svg`、`logo-light.svg`；Release 的崩溃注入构建补 `id: hooks`；post1 安装前缺少补丁目录时拒绝安装，健康历史环境保留仍走原有补丁更新判断。平台回调 52/52 通过。
- 三个 Python 测试依赖已更新至 anyio 4.14.2、idna 3.15、opentelemetry-api 1.45.2；OSV 复核为 0，隔离 Console 31/31 通过。
- 历史 Rust 全量为 451 通过、2 个既有 root/固定端口环境失败。后续最新全量为 453 通过、同样 2 项环境失败；前端 267/267、类型检查、严格 lint/Clippy、preflight、release 构建、载荷 1162 文件清单与 SHA-256 均通过。
- B1 的版本已推进至 1.6.1；700 个既有未跟踪载荷后来已在 `a9b0ac9`（`fix: 更新 2.3.0.post1 适配载荷`）纳入版本控制，1162 个载荷全部可追踪且摘要一致，当前未跟踪载荷为 0。真实载荷测试已在一次性 Docker 隔离环境通过，覆盖 `/crons/*` 拒绝、管理员注册、密码恢复、损坏记录禁写、迁移与重启；真实锁安装已覆盖精确版本、哈希锁、暂存 venv 和载荷应用；运行时契约已通过本地 HTTPS 索引、安装、升级、初始化保护、失败回滚与进程清理。当时 FPK 构建因官方 fnpack 1.3.4 尚未录入人工核验摘要而被门禁阻断。后续已核对官方下载来源和两次下载摘要，将 1.3.4 加入固定 SHA-256 白名单，并通过 6 项解析器回归与真实工具解析。使用工作区 musl 工具链后，完整构建已通过 preflight、Rust 静态编译、前端构建和 1.3.4 无签名封装，1162 项包内载荷摘要一致；首次整包审计因 6 个生命周期薄入口的旧白名单尚未同步退出码和属主检查而失败；后续只修正审计契约、不回退生产安全检查，9 个入口自测、6 个真实篡改包拒绝场景、严格 lint 和完整调试 FPK 构建审计通过。调试候选 `build/candidates/1.6.1-fnpack134-audit/qwenpaw-1.6.1-x86-debug.fpk`，SHA256 `f9be41978689dc045bca34f59c2a1eeb946d4973d769315af7361dc19bcb6181`。签名元数据审计仍未接入，正式签名包与真机验收仍未通过；一次性自签名测试证书被 fnpack 拒绝，不能作为有效开发者证书验收。

---

## 一、高危

### H1 公网匿名可写：`/crons/*` 绕过全部鉴权（已确认可利用路径，未实测利用）

两级边界共用同一假设"非 `/api/` 即免鉴权"，且豁免判断压在访客兜底之前，纵深失效：

1. 内核侧 `patches/qwenpaw-2.3.0.post1-base-path/payload/app/auth.py:882-890`：`_should_skip_auth` 中 `or not path.startswith("/api/")` 直接 `return True`；`auth.py:891-892` 的 `if request.scope.get('fnos_native_proxy'): return False`（注释即"转发访客不是本机 supervisor"）**永远不会被执行到**。
2. Rust 侧 `supervisor/src/gateway/web_proxy.rs:367-370`：`requires_upstream_auth` 对 `!path.starts_with("/api/")` 返回 `false` → 公网门禁（`supervisor/src/gateway.rs:424-430`，只要求上游"已启用鉴权且已注册账号"）放行后，转发时不再验会话。
3. 转发无路径白名单：`supervisor/src/gateway/web_proxy.rs:61-67` 的 `forward_root` 对通过 `validate_path`（`web_proxy.rs:1101-1108`）的任意路径原样送上游。
4. 内核确实存在 `/api/` 之外的写路由（取自本机已安装 2.3.0.post1 wheel，只读核对）：
   - `qwenpaw/app/crons/manager.py:100` `endpoint_prefix = "crons"`
   - `crons/manager.py:330-337` `POST /crons/jobs` → `create_or_replace_job`
   - `crons/manager.py:358-364` `DELETE /crons/jobs/{job_id}` → `delete_job`
   - `qwenpaw/app/_app.py:340-362` 在 lifespan 调 `register_http_routes`；`app/_api_action_routes.py:131-138` 挂载时不加任何鉴权依赖
   - `qwenpaw/app/_app.py:1069-1073` 的 SPA 兜底是 **GET-only** 且注册更早，因此写方法不会被它吞掉（GET 读会被遮蔽）
5. 影响面已收敛：扫描整个已安装 wheel，非 `/api/` 的 `http_path` **仅 3 条**，其中 2 条为写方法。

后果：开启公网访问后，匿名访客 `POST /app/qwenpaw/web/crons/jobs` 即可创建/改写定时任务；任务驱动具备 shell 与文件工具的 Agent，等价于延迟触发的越权代码执行。未开公网时，能访问反代端口的 LAN/本机进程同样可打。

注意：`_api_action_routes.py` 与 `crons/manager.py` 属上游 wheel，不在补丁载荷内——这是外壳随包发布的上游面，修复必须落在外壳可控的两处（Rust 转发门禁 + 载荷 `auth.py`）。

### H2 依赖锁缺失时静默 fail-open

`supervisor/src/install/base_path_patch.rs:82-93`：`requirements_lock` 遇 `NotFound` 返回 `Ok(None)`；`supervisor/src/install/pip.rs:31-42` 随即退回不带 `--require-hashes` 的灵活解析，**无日志、无告警、无失败**。与 B1 叠加：载荷不完整时不会硬失败，而是降级为哈希未锁定的安装。

附带：锁分支的 argv 只有 `pip install --upgrade --require-hashes --requirement <lock>`，**丢掉了 `qwenpaw==<channel>`**（`pip.rs:33-40`），实际安装版本完全由锁文件决定；且该分支没有任何端到端用例覆盖——`supervisor/src/install/tests.rs:1105` 的替身断言 `$5 == --python`，说明从未走过锁分支。

### H3 历史 HTTP 下载源使自动修复永久失败，且无迁移

`supervisor/src/platform.rs:391` 的 `mirror_for_install` 用宽松 `resolve_mirror` 读出旧记录，`platform.rs:221-228` 交给 `control::install_and_wait`，最终被 `supervisor/src/management.rs:103` 的 `resolve_secure_mirror` 拒绝。契约要求"安装前必须迁移"，代码只实现了拒绝。

同类诊断缺陷：`platform.rs:748` 的 `mirror_set` 用宽松 `validate_mirror` 放行 `http://`，真正的拒绝发生在服务端 `mirror.rs:27`，而客户端把它报成 `platform.rs:764` **"下载源写入失败(权限?)"**，真实原因只落在 `error` 字段。

- 2026-12-05 外部复核补充：回环白名单是上游为 CLI 保留的设计，不能强行删除正常功能；用户已明确接受该本地信任边界，README 改为如实披露。限速分桶的头到 scope 断链、bootstrap 未锁版本/哈希、生产测试 PID 与无界输出/缓存另在当前工作树修复并回归；详见会话交接。签名材料扩展名及锁生成输入已纳入仓库卫生处理。当前锁定的 uv 0.13.12 在 `UV_DEFAULT_INDEX=''` 下可进入正常依赖解析，未复现空值解析错误；这不代替官方源真实安装验收。历史 Release 的 Secrets 引用只证明旧流程曾读取并临时写入私钥，不能据此断言实际上传或泄露。

---

## 二、中危

1. **`auth.json` 读失败会毁掉账号记录**：`payload/app/auth.py:304-305` 异常返回 `{"_auth_load_error": True}` → `auth.py:406-408` `has_registered_users()` 变假 → `auth.py:180-188` 生成新 `jwt_secret` 并用 `auth.py:309-318` 的 `open("w")` 非原子写回，`user` 字段丢失。同目录 `payload/app/fnos_entry.py:92-107` 采用临时文件 + `os.replace` + fsync，载荷内部标准不一致。
2. **管理台主页面响应没有 CSP**：CSP 仅在 `GET` 且状态为 `401 UNAUTHORIZED` 时下发（`supervisor/src/gateway/tcp_policy.rs:65-74`），正常 200 的控制台 HTML 只有 `X-Content-Type-Options: nosniff`（`supervisor/src/web_static.rs:46`、`:332`）。同时上游原生 Bearer 长期驻留 localStorage `qwenpaw_auth_token`（`web/src/authorizedDirs.ts:103`、`web/src/settingsPanel.ts:232`）——同源一旦出现注入即可窃取，无 CSP 兜底。
3. **`/authorized-dirs/check` 可对任意路径做读写探测**：`supervisor/src/api/authorized_dirs.rs:119-121` 只校验非空与 ≤4096，随后 `canonicalize` + `access(R_OK/W_OK)`（`authorized_dirs.rs:78-98`），并回显规范化绝对路径与原始 OS 错误（`:124-131`），未收敛到 `TRIM_DATA_SHARE_PATHS`。前端 `web/src/authorizedDirs.ts:66-74` 的绝对路径/`..` 校验只是装饰。利用前提是已持管理 token（`:109-111`），属门禁缺口。
4. **变更型 GET**：`supervisor/src/api/authorized_dirs.rs:165-181` 用 GET `take` 消费授权结果，而 CSRF/同源判定只覆盖 mutation，抢读需猜中 `crypto.randomUUID` 的 `state`。
5. **登录限速坍缩为单桶**：`payload/app/rate_limiter.py:28-31,121-122` 的 IP 桶（50 次失败 → 15 分钟锁定）对反代流量全部落在同一 `127.0.0.1`，任一人可对全站做 15 分钟登录 DoS，无按客户端分桶。退避本身有界合规（`:81-89`）；`:14-25` 的 `defaultdict` 以攻击者可控键累积且从不淘汰。
6. **生命周期入口 exec 前不校验 sibling 属主**：`cmd/upgrade_callback:2`、`cmd/uninstall_callback:2`、`cmd/upgrade_init:3` 只做 `[ -x ]`，与 AGENTS.md"只执行包内 root 所有的 cmd sibling"不符；运行时无属主核验，依赖 `build.sh` 与 FPK 审计的静态保证。`cmd/main:3-5` 还把 `TRIM_APPDEST` 派生的 socket 路径 export 给核心。需先取得包用户写权，同用户执行不提权。
7. **公网省略 `public` 字段被误拦**：`supervisor/src/api/settings.rs:248-251` 在 `request.public` 省略时取当前状态，于是"公网早已开启、这次只换端口"也会命中 false→true 门禁而 409（`settings.rs:253-259`）。
8. **公网模式每请求探测上游**：`supervisor/src/gateway.rs:424-429` → `supervisor/src/api/status.rs:76-99` 新建 TCP + `read_to_end`（connect/read 各 300ms），`spawn_blocking` 无复用；与转发内 `verify_upstream_session` 重叠。首屏几十个资源即几十次额外上游往返，并与 `/status` 共用 blocking 池。
9. **初始化密钥缺失时被重建**：`supervisor/src/gateway/web_proxy.rs:174-183` 调 `ensure_init_token`，而 `supervisor/src/entry_login.rs:39-46` 在文件缺失时**生成并写入新值**。若内核带旧 token 运行中而 var 文件被清理，注入值与内核 env 不一致 → 注册恒 403，只能重启自愈。该路径应"缺失即 503，不创建"。新测试预置了合法文件，未覆盖缺失/模式不符/软链接分支。
10. **新错误码未本地化**：`web_proxy_auth_required`（`supervisor/src/gateway.rs:478`、`settings.rs:257`）未登记进 `web/src/locales/en.ts` / `zh-CN.ts`（只有 `web_proxy_disabled`、`web_proxy_port_changed`），`web/src/i18n.ts:167-171` 未命中即回落原始中文 message → 英文界面显示中文，违背"后端提示本地化"交付契约。
11. **e2e 把真实 SSE 失败吃掉**：`web/e2e/gateway.spec.ts:962-967` 的豁免按 URL 集合（`:638`/`:664` 以 `response.url()` 为键）而非"同一次请求"，同 URL 的新订阅以 `terminated unexpectedly` 失败会被放过；`:972` 还断言意外失败只允许 1 项。与 AGENTS.md"同 URL 的新订阅建连失败仍须报错"直接冲突。
12. **历史 CI 失败遮蔽**：当时 `.github/workflows/ci.yml` 只有 runtime 作业使用 `!cancelled()`；旧 Release 工作流全 30 步无 `if:` → 前序步骤失败即跳过其余独立检查。后续 CI 已拆分独立门禁；旧 Release 工作流已移除，GitHub 不再生成上架包。

补充（前端逻辑正确性，非漏洞）：`web/src/installCoordinator.ts:106-112` 仅 `kind === "network"` 才 `progress.attach()`，`non-json`/截断响应直接 `close()` 报失败，而"响应丢失不能猜测成功"的镜像情形（后端已受理）会被误报；`web/test/` 无 installCoordinator 用例。`web/src/statusPanel.ts:108` 的 `String(data.port || 18088)` 把"后端未上报端口"显示成真实端口（SSE 路径 `statusStore.ts:37` 是严格要求）。

---

## 三、阻断发布项

- **历史问题，已由 `a9b0ac9` 解决：补丁载荷 700 个文件未纳入版本控制**：`git ls-files` 统计 `patches/qwenpaw-2.3.0.post1-base-path/payload` 下 tracked 1159 / untracked **700**，含该目录 `manifest.json:93,99,115` 已声明的 `app/requirements.lock`、`app/rate_limiter.py`、`app/routers/auth.py`。从干净 checkout 构建会在 `supervisor/src/install/base_path_patch.rs:234-235` 报"base-path 补丁源文件缺失"。
- **版本未递增**：`manifest` 仍为 `1.6.0`（HEAD 亦 1.6.0），而正式标签 `v1.6.0` 已存在（`b3d6e77`, 2026-11-25）。`supervisor/Cargo.toml:3` 为 `1.6.0-rc.1`，`sync-version.py --check` 不覆盖 Cargo 版本所以未报错。
- 载荷文件与 `AUDIT_REPORT.md` 自身是一致的（`gen-audit.py --check` 通过），问题只在"未提交"和"版本未递增"。

---

## 四、低危与工作区卫生

1. 死代码：`supervisor/src/install/pip.rs:45-50` 的 `pip_trusted_host` 与 `pip.rs:221-222` 的 `PIP_TRUSTED_HOST`，在镜像强制 HTTPS 后恒为 `None`；`supervisor/src/install/channel.rs:165` 仍断言 `validate_mirror("http://…").is_ok()`，易被误读为安装允许 http。
2. 重复哈希与两套信任模型：`base_path_patch.rs:83` 的 `requirements_lock` 再跑一次 `for_channel`（触发 1162 项全量 SHA256），`supervisor/src/install/mod.rs:552` 又算一次；且返回**路径**交给 uv 事后读取，而 `apply()`（`base_path_patch.rs:254-255`）刻意使用已核验内存字节并注明"预检后不得复制可能变化的源"。
3. 测试时序抖动：`supervisor/src/install/tests.rs:659-724` 的 `lifecycle_restores_before_terminal_and_holds_running_slot` 在全量并发下曾失败 1 次（`"old" != "new"` + Timeout），单跑 3/3 通过、整套复跑亦通过 → 判定为并发抖动而非回归。建议改为等待标记事件而非固定超时。
4. 前端死导出（实测 13 处）：`web/src/api.ts` 9 个（`ApiMessageResponse`、`VersionListResponse`、`MirrorResponse`、`InstallStatusResponse`、`LogsResponse`、`ApiResult`、`ApiClientErrorKind`、`FetchLike`、`ApiClientOptions`）、`web/src/modal.ts` 3 个、`web/src/theme.ts` 的 `systemDark`。
5. `web/src/api.ts:234` 的 `seq=${seq}` 未编码（同行 `instance` 已 `encodeURIComponent`）；来源经 `installTask.mjs:23` 整数校验，实际不可注入。
6. 依赖范围：`web/package.json` 中 `@trimjs/web-app` 用 `^0.5.0` 松散范围（vue/vue-router/vite 均精确锁版）；`package-lock.json` 129 包全部 registry 来源且带 integrity，无 git/本地 link。
7. 工作区遗留：`.pr8719-adaptation-work/` 2.1G，未跟踪且**未 gitignore**，内含测试残留 `run/tmp/qwenpaw-platform-upgrade-permissions-2581244-8/share/.qwenpaw.secret/auth.json` 与同目录 `var/supervisor-token`（仅按文件名核对，未读取内容）；仓库根存在空目录树 `wizard,app/ui/images,app/bin}/`（brace 未展开的 `mkdir` 产物，0 文件）。
8. `cmd/config_callback`、`config_init`、`main`、`upgrade_init` 找不到 supervisor 时 `exit 1`，其余回调 `exit 127`，不一致（契约只硬约束 upgrade/uninstall）。

---

## 五、确认未被削弱（含依据）

- 补丁载荷路径穿越防护：`supervisor/src/install/base_path_patch.rs:330-356` 白名单根 + 拒绝空段/`.`/`..`/反斜杠/冒号/控制字符 + 逐段 `Component::Normal`，并有 `app/..\escape`、`../escape` 负向用例（`:970`、`:1150`）。
- UDS 对端身份：`supervisor/src/gateway.rs:269-283` 取 `SO_PEERCRED` 的 pid/uid 后回读 `/proc/{pid}/stat` 的 starttime 抑制 PID 复用；`supervisor/src/entry_login.rs:76-84` 同时校验 pid、uid 与身份存活；`supervisor/src/control.rs:180-199` 校验 `ucred` 长度，私有控制通道请求体上限 4 KiB（`control.rs:21,699`）。
- 伪造入口头不可能：`web_proxy.rs:928` 先剥离全部 `x-fnos-entry-*`，再用 `insert` 覆盖。
- 鉴权状态 fail-closed：`supervisor/src/api/status.rs:31-50` 要求成功码 + `enabled`/`has_users` 均为布尔，否则 `unknown`；`gateway.rs:426` `unwrap_or(false)`；仅 `protected` 放行。
- `test-hooks` 无法进入出包：feature 非 default、`build.sh` 不带该 feature，`scripts/audit-fpk.sh:659-666` 对 `QWENPAW_ENABLE_CRASH_POINT`、`QWENPAW_CRASH_POINT`、`QWENPAW_TEST_GATEWAY_PEER_EXE` 做包内二进制拒收，并强制 musl 静态（无 PT_INTERP）、0755、与 release 源 SHA256 一致（`:668-673`）。
- XSS 面干净：`web/src` 全仓零 `v-html`/`innerHTML`/`insertAdjacentHTML`/`document.write`（日志高亮走 `<mark>{{ part.text }}`）。
- CSRF/会话：重名 CSRF cookie 双侧 fail-closed；token 不进 URL query；`Origin`/`Sec-Fetch-Site` 走唯一头校验，缺 Origin 由 `gateway.rs:589` 兜住；无开放重定向。
- Shell：9 个生命周期入口变量全加引号、无 `eval`、无 `rm`、无 `find -delete`；唯一转发参数的 `cmd/main` 由 `supervisor/src/cli.rs:33-42` 固定白名单拒绝未知动作；临时文件一律 `mktemp` 随机模板 + `trap`。
- 前端资源回收：ThemeToggle/LocaleToggle/authorizedDirs/navigation/main 增删对称，statusPanel/logPanel/installProgressPanel 均有 destroyed 门 + 序号淘汰。
- 本轮 CSS 改动（`web/src/styles/miuix.css`，+21/−16）：5 个新变量全部被消费，桌面/窄屏半径与内间距逐值等价，`@supports not (backdrop-filter)` 降级与 `env(safe-area-inset-*)` 在位，未新增任何 `outline` 移除。

---

## 六、本轮实际执行的检查

| 命令 | 结果 |
|---|---|
| `STRICT_CI=1 bash scripts/lint.sh` | PASS（含钉住 shellcheck 0.10.0，实测 SHA256 与 `scripts/lint.sh:8` 一致；`/vol*` 删除门禁、`.sha256` 纯文件名门禁、`test-management-boundary.py` PASS 0 blocker） |
| `TMPDIR=/tmp cargo test --locked --offline --bin qwenpaw-supervisor` | 448 passed / 2 failed，两失败均为环境门禁：`gateway/tests.rs:1204` 需 root 隔离测试环境、`web_proxy_manager_tests.rs:89` 的 19091 被真实服务占用 |
| 单跑 `install::tests::lifecycle_restores_before_terminal_and_holds_running_slot` ×3 | 3/3 PASS（据此判定 H 级失败为并发抖动） |
| `cargo clippy --locked --offline --all-targets -- -D warnings`（先 `cargo clean -p qwenpaw-supervisor` 强制重分析） | 0 告警，exit 0 |
| `cargo fmt --manifest-path supervisor/Cargo.toml --check` | PASS |
| `STRICT_CI=1 npm test --prefix web` | 263/263 PASS（含浏览器行为套件） |
| `npm run typecheck --prefix web`（vue-tsc） | PASS |
| `python3 scripts/gen-audit.py --check`、`python3 scripts/sync-version.py --check`、`git diff --check` | 全部 PASS |
| 伪凭证 grep（`supervisor/src`、`web/src`、`cmd`、`scripts`） | 3 处命中全为测试替身：`api/settings.rs:593`、`gateway/tests.rs:2452/4231/4252`、`scripts/test-entry-migration.py:196/202/262/264` |
| `git ls-files` / `git status --porcelain` 统计 | payload tracked 1159 / untracked 700；`.pr8719-adaptation-work` 未被 ignore |
| 只读读取已安装 wheel | `/vol2/@apphome/qwenpaw/venv/.../qwenpaw/app/{crons/manager.py,_api_action_routes.py,auth*}`，用于确认 H1 路由真实存在 |

日志：`build/validation/audit-20261203/`（`frontend-full2.log`、`cargo-test-tmp.log`、`cargo-rerun.log`、`clippy-forced.log`）。

---

## 七、未覆盖（不得当作已通过）

- 云端 L4 全仓扫描与 **SCA 依赖 CVE**（用户明确拒绝执行，完全空缺）。
- `bash build.sh`、完整 FPK 构建与包级审计实际执行。
- 隔离运行时回归：`scripts/test-lifecycle.sh`、`test-config-callback.sh`、`test-venv-recovery.sh`、`test-supervisor-api.py`、`test-gateway-uds.py`、`test-runtime-venv-contract.py`、`test-platform-callbacks.py`（需 release/test-hooks 二进制、root 隔离环境或空闲端口，会触碰真实服务身份门禁，本轮全部未跑）。
- `web/e2e/*`（Gateway Chromium/WebKit）、`npm run build --prefix web`、`actionlint`（未安装）。
- Chromium 84 / Safari 16.4 / Firefox 114 真实渲染与降级路径。
- 真实 fnOS 应用中心安装/升级/卸载与真机手机验收。
- H1 **未做实际利用验证**（未向运行中的内核发任何请求），证据链为静态代码 + 已安装 wheel 源码。
- 载荷其余约 1150 个 Python 文件未逐一审阅，尤其 `routers/providers.py`、`hub/static_files.py`、`security/secret_store`、通道实现与 Twilio/voice 回调签名校验；`payload/console/**` 按要求未读。
- 运行时 `config.json` 是否覆写 `security.allow_no_auth_hosts` / `trusted_proxies` 未查（未触碰真实环境）。
- SPA 兜底的穿越行为基于本机 starlette 1.3.1 推断，而 `payload/app/requirements.lock:3070` 钉的是 1.10.0，版本差异未验证。

---

## 八、建议处置顺序

1. 先补 B1：`git add` 载荷文件并按版本节奏递增（`manifest` → `1.6.1` 或按规则），恢复可复现构建。
2. 修 H1（外壳可控的两层）：Rust 侧把 `requires_upstream_auth` 改为 fail-closed 白名单（仅静态资源/首页豁免，其余要求上游鉴权）；载荷侧把 `fnos_native_proxy` 判定提到 `not path.startswith("/api/")` 之前，做纵深。
3. 修 H2/H3：依赖锁缺失改为硬失败并记日志；锁分支保留版本钉；为锁分支补真实端到端用例；补历史 HTTP 镜像的迁移或明确的用户可见修复指引，并让 `mirror_set` 回显真实拒绝原因。
4. 中危按面收：CSP 覆盖 200 响应、`/authorized-dirs/check` 收敛到 TRIM 数据路径、`auth.json` 改原子写且错误态不得改写记录、限速按真实客户端分桶、i18n 登记 `web_proxy_auth_required`、e2e 豁免改为同请求语义、CI 步骤补 `if: !cancelled()`。
5. 低危与卫生项随手清理（死代码、死导出、`.gitignore` 补 `.pr8719-adaptation-work/`、删除空目录树、统一回调退出码）。

本报告为新增未跟踪文件，未纳入 `AUDIT_REPORT.md`（该文件由 `scripts/gen-audit.py` 生成，未手工修改），未提交、未推送。
