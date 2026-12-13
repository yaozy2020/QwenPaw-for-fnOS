# 模块地图与判断案例

以下路径相对仓库根目录，是排查起点。文件存在不代表已检查，历史修复不代表当前测试已通过。任务开始时核对当前源码；不要仅复查最近修改过的控制器。

## 管理前端

| 范围 | 源码入口 | 重点检查 | 现有验证入口 |
|---|---|---|---|
| 请求与响应 | `web/src/api.ts`、`web/src/apiResult.ts` | 超时是否覆盖响应体；CSRF；错误分类；写请求是否意外重放 | `web/test/apiClient.test.mjs` |
| 状态与资源指标 | `web/src/statusPanel.ts`、`web/src/statusStore.ts` | 单一写入；未知鉴权；快照淘汰旧 GET；PID/启动时刻匹配；销毁后不再写入 | `web/test/statusSnapshot.test.mjs` |
| 服务与配置 | `web/src/serviceActions.ts`、`web/src/settingsPanel.ts` | 确认后的条件复核；重复提交；读取与保存竞争；延迟刷新清理 | `web/test/serviceActions.test.mjs`、`web/test/ui-1.2-behavior.test.mjs` |
| 版本与安装 | `web/src/versionPanel.ts`、`web/src/installCoordinator.ts`、`web/src/installProgressPanel.ts`、`web/src/installTask.mjs` | 确认目标固定；版本动作时效；seq + instance；迟到响应；观察失败不等于安装失败 | `web/test/versionPanel.test.mjs`、`web/test/installCoordinator.test.mjs`、`web/test/installTask.test.mjs`、`web/test/installProgressPanel.test.mjs` |
| 日志与轮询 | `web/src/logPanel.ts`、`web/src/pollingLifecycle.ts` | 单窗口合并；前台订阅；清空须确认成功；销毁和切页淘汰旧请求 | `web/test/pollingLifecycle.test.mjs`、浏览器行为测试 |
| 目录授权与回调 | `web/src/authorizedDirs.ts`、`web/src/authorizedDirsPanel.ts`、`web/src/auth-callback.html` | 列表读取失败禁止写回；state 匹配；关闭与结果查询竞争；监听器收尾；页面恢复 | `web/test/authorizedDirs.test.mjs`、浏览器授权场景 |
| 装配、导航与宿主 | `web/src/main.ts`、`web/src/navigation.ts`、`web/src/hostTitle.ts`、`web/src/modal.ts` | 业务是否堆积在入口；完整单页降级；历史与焦点；事件解绑 | `web/test/main-type-safety.test.mjs`、`web/test/hostTitle.test.mjs`、`web/test/webEntry.test.mjs`、浏览器导航场景 |
| 组件、主题与语言 | `web/src/views/`、`web/src/theme.ts`、`web/src/i18n.ts`、`web/src/locales/` | DOM 操作归属；派生状态；键盘和焦点；语言变化；存储不可用时保留内存选择 | `web/test/themeAndI18n.test.mjs`、浏览器行为测试 |

`web/test/ui-1.2-behavior.test.mjs` 是现有跨模块浏览器回归入口，名称中的版本号不表示它只检查旧版本。

## Rust、平台与交付

| 范围 | 源码入口 | 判断边界 | 验证入口 |
|---|---|---|---|
| HTTP 与控制通道 | `supervisor/src/api/`、`supervisor/src/control.rs`、`supervisor/src/management.rs` | 传输适配共用管理核心；输入约束不能在不同通道漏检 | Rust 对应模块测试、`scripts/test-supervisor-api.py` |
| 服务和进程 | `supervisor/src/service.rs`、`supervisor/src/procfs.rs`、`supervisor/src/kernel.rs` | PID/starttime/executable 核对；互斥；进程组；监督者关闭期间禁止新启动 | Rust 对应模块测试、`scripts/test-lifecycle.sh` |
| 配置与认证事务 | `supervisor/src/runtime_settings.rs`、`supervisor/src/settings_transaction.rs`、`supervisor/src/auth_reset.rs`、`supervisor/src/entry_login.rs` | 回滚和通知标记；凭据原子写；缓存失效与通道收尾 | Rust 对应模块测试、`scripts/test-config-callback.sh`、Supervisor API 回归 |
| 安装与恢复 | `supervisor/src/install/`、`supervisor/src/runtime.rs` | staging、版本钉和实际版本一致。失败先停新实例，确认恢复后才允许变更 | `scripts/test-venv-recovery.sh`、`scripts/test-runtime-venv-contract.py`、`scripts/test-locked-install.py` |
| 版本与载荷 | `supervisor/src/version_index.rs`、`supervisor/src/install/base_path_patch.rs`、`scripts/shipping_patch.py`、`patches/verified-version`、`patches/retained-versions` | 正式基线与手动预适配分开。按版本核对 wheel、锁、清单、共享资源还原和对应 Console | `scripts/test-base-path-source.py`、`scripts/check-console-payload.mjs`、`scripts/run-console-static-tests.py`、`web/test/versionPanel.test.mjs` |
| 网关与静态资源 | `supervisor/src/gateway.rs`、`supervisor/src/gateway/`、`supervisor/src/web_static.rs` | 区分管理鉴权与原生鉴权。核对 UDS、缓存、路径前缀和文件预览 | `scripts/test-gateway-uds.py`、`scripts/test-entry-migration.py`、Gateway 浏览器测试 |
| fnOS 薄入口与卸载 | `cmd/`、`wizard/`、`config/`、`supervisor/src/platform.rs`、`supervisor/src/uninstall.rs` | 回调执行位和属主、向导选项、进程归属、目录边界、保留数据重装与完整删除重试 | `scripts/test-callback-ownership.py`、`scripts/test-platform-callbacks.py`、`scripts/test-config-callback.sh` |
| 构建与 CI | `.github/workflows/ci.yml`、`scripts/lint.sh`、`build.sh`、`scripts/audit-fpk.sh`、`tools/` | 展开共享步骤与脚本调用。核对失败传播、产物身份、无签名候选包和本机签名边界 | actionlint、严格 lint、`scripts/test-fnpack-resolver.py`、包级审计 |

核对依赖与分发边界时再查看 `web/package.json`、`web/package-lock.json`、`supervisor/Cargo.toml`、`supervisor/Cargo.lock` 和 `rust-toolchain.toml`。不要把上游 Python/Node 运行依赖误删为外壳冗余。

## 可复用的判断案例

### 多个模块写同一份服务状态

症状：状态面板写共享对象，同时调用版本面板 setter；主入口用延迟回调绕过初始化顺序。

处理：状态模块独占快照，配置模块独占操作状态，版本模块从只读接口读取当前版本。入口顺序装配，通过观察派生值触发页面加载。

验证：离线与重连、当前版本变化、版本查询未返回时外部版本改变、健康首页不预取版本、首次安装及导航降级仍可用。

### 业务控制器依赖页面元素

症状：日志请求成功，但因终端元素不存在而丢弃数据；控制器和组件同时管理焦点。

处理：数据接收独立于挂载状态，DOM 逻辑归组件；相关展示布尔值从一个状态派生。已核验终态与当前连接展示保持区分。

验证：未挂载仍保留日志；后台任务重开；完成时聚焦关闭按钮；关闭恢复触发按钮焦点；空的最终日志不覆盖已有输出。

### “正在查询”不能代替“等待查询结果”

症状：定时轮询用布尔值防重入，窗口关闭时再次调用查询立即返回，于是误报取消。

处理：用在途 Promise 合并调用，使关闭检查等待同一结果。导航失败与正常完成共用收尾逻辑。

验证：关闭时查询仍在途，稍后返回有效结果仍被接收；结果不存在才取消；导航抛错后不再轮询。

### 异常响应伪装成空集合

症状：`json().catch(() => ({}))` 或缺字段回退 `[]` 被用于后续读改写。

处理：统一有响应体 deadline 的请求入口；在业务边界验证写回所需数据。保留有意义的可选字段兼容，不对所有字段机械增加校验。

验证：截断 JSON、空对象、null 列表或无效条目时没有 PUT/DELETE；合法空数组仍能绑定；原有目录和标签得以保留。

### 较早响应覆盖新任务或重新打开已销毁页面

处理：沿用请求序号或任务代次，检查成功和失败两条路径，以及消息、存储、定时器等副作用。仅取消 HTTP 请求不一定足够。

验证：旧成功、旧失败都不改变当前身份或产生过时提示；销毁后不会重建计时器。不要为每个 await 无依据地创建新的锁或状态机。

### 综合脚本遮蔽重复 CI

症状：工作流显式跑前端测试，lint 又跑同一套；web 为 lint 内的运行时测试编译 Rust；相同 API 回归执行两次。

处理：静态 lint、前端测试和 runtime 各有入口。移走测试时同时补上执行步骤、二进制依赖和候选阻断；检查完整调用链后再删除重复。

验证：工作流语法正确；移出的测试可以独立运行；required checks 与候选依赖保持；普通 release/test-hooks/musl 没有混用。
