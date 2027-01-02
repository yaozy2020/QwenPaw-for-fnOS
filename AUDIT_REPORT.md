# QwenPaw FPK — 审计报告

> ⚠️ 本文件由 `scripts/gen-audit.py` 自动生成，请勿手工编辑。
> 数据源：manifest / cmd / wizard / app / supervisor Gateway testdata / .github / git tags。

## 当前版本：v1.8.5-1

- **生成时间**：2027-01-02 19:59:27 +0800
- **应用名**：qwenpaw
- **显示名**：QwenPaw
- **依赖**：nodejs_v24:python312
- **服务端口**：未声明固定端口（`checkport=false`）
- **fnOS 最低版本**：1.2.1200

## 工程统计

| 项目 | 数据 |
|:-----|:-----|
| 生命周期脚本 | 9 个 |
| 向导清单 | 4 个 |
| 上游 Python 文件 | 0 个，0 行 |
| 上游 Plugins | 0 个 .py |
| CI Workflow | 1 个 |

## 生命周期脚本清单

| 脚本 | 说明 |
|:-----|:-----|
| `cmd/config_callback` | 配置变更后回调（fnOS 控制台修改配置时触发） |
| `cmd/config_init` | 配置初始化 |
| `cmd/install_callback` | 安装完成回调 |
| `cmd/install_init` | 安装前环境检查 |
| `cmd/main` | 应用启动 / stop / status 入口 |
| `cmd/uninstall_callback` | 卸载完成回调 |
| `cmd/uninstall_init` | 卸载前清理 |
| `cmd/upgrade_callback` | 升级完成回调 |
| `cmd/upgrade_init` | 升级前环境检查 |

## 向导清单

| 文件 | 阶段 |
|:-----|:-----|
| `wizard/config` | config |
| `wizard/install` | install |
| `wizard/uninstall` | uninstall |
| `wizard/upgrade` | upgrade |

## QwenPaw base-path 与预构建 Console 补丁载荷

### QwenPaw 2.3.1.post1

- 上游子路径支持（PR #8719）已包含在该正式基线中，本清单为 fnOS 适配，安装时按本版清单校验。
- Console 使用 `2.3.1.post1` 的随包适配资源。
- 完整清单含后端和预构建 Console 共 927 个文件，去重压缩前合计 54,874,556 字节。
- manifest SHA256：`6168af3acf59a2917605e6581c68e9c680135a32893323b0d7a005f0350d8148`

### QwenPaw 2.3.0.post1

- 随包适配参考上游 PR `#8719`，安装时按本版清单校验。
- Console 使用 `2.3.0.post1` 的随包适配资源。
- 完整清单含后端和预构建 Console 共 1162 个文件，去重压缩前合计 54,782,484 字节。
- manifest SHA256：`bb8b01b09f6e8a8772a2f0a712304e769d6db14e538fd6b98db88c104bb18e51`

### QwenPaw 2.3.1

- 随包适配参考上游 PR `#8719`，安装时按本版清单校验。
- Console 使用 `2.3.1` 的随包适配资源。
- 完整清单含后端和预构建 Console 共 964 个文件，去重压缩前合计 55,297,343 字节。
- manifest SHA256：`fa7dde8f1d02b59468ee7621c34c37123c630eb651fba5b8326416b7a55c67cd`

- FPK 携带后端补丁和完整预构建 Console；安装时不再下载源码或运行 npm/Vite

## 内置可选对话前端 dsh-web

仅 `www/dsh-web/` 下列只读文件入包。构建输入和回执由 `scripts/shipping_console.py` 核验。

| 文件 | SHA256 |
|---|---|
| `LICENSE` | `28118f2cccef3f0870558f7c719f4825cd3dd1e56593e401aa0c2cf3733b0655` |
| `THIRD_PARTY_NOTICES.md` | `6b1d74f5c27ac0c74819b0727c1a9549d62a337d4e33c3b9e2200abc62b9cf78` |
| `assets/Pages-0JjHmv6J.js` | `28b0333b1a3229e29616462602fb945379a7f5b990d9231a4cfb1272bc93decd` |
| `assets/PagesMore-DDOy35ci.js` | `fa24a586229b6fc957db211d815a33ca6a8a042137216b5f319289c31c7303ca` |
| `assets/addon-fit-wK_HjVSr.js` | `835be04eeac3b4391f250d8c41c16fe8c450b21be710c5199fab0c38a86395dd` |
| `assets/hero-paw-BHR2nm5S.svg` | `424724340022bc63e7b5f0c957300a245af03b3ba71b58e13421254d2ebf3864` |
| `assets/index-CNsc7e2x.js` | `02d92ea62fabd1d423fd81d99499e7a35a8be737f759771858ada696517c310c` |
| `assets/index-DLl6DYqV.css` | `54a44ce1e258de7d1c5650f257fe6bf8cdaa9f56a72f850c5367dac1b3b87477` |
| `assets/vendor-markdown-CkxcBglE.js` | `cb05e38a1f30d49a95e60b7254fc5faef8878a1c614628b1bcb413a3d8d3c240` |
| `assets/vendor-react-BG5THqhU.js` | `a4334addd26eb79497154fa28a042d158bc2dacc9fa0ed2e5c4dbea04b959035` |
| `assets/xterm-CYFzKaIE.js` | `7678cc3bd36d9468b6b5e65759285b942003fe3529d56fd8df406356415aa7e0` |
| `assets/xterm-LZoznX6r.css` | `74bc98ddf724be047787ec218ca121f98e81e79978d18c0b37a3aba938ccb880` |
| `index.html` | `ca5032956569e5782429dccb36ced4c7054dbad8e76487471fc748469016ca14` |
| `manifest.json` | `a805c34ea706fe63f11e15d892c2fc36b8198b7da0ad64cf6e382bc3d475e659` |

## Gateway 源码回归夹具

> 以下文件是源码测试夹具，不属于 FPK 物料清单。

| 文件 | SHA256 | 用途 |
|:-----|:-------|:-----|
| `supervisor/src/gateway/testdata/qwenpaw-2.2.2.post1-chat.css` | `ffdc67228cded582e85575fd3e6d69f6b4fb381392e540a39c16646384e0fc87` | Gateway 上游路径/协议回归夹具 |
| `supervisor/src/gateway/testdata/qwenpaw-2.2.2.post1-entry.js` | `e35db2c040031038762fc91d0f08b1747d1c346e20140c1b5ae13b6a90da9354` | Gateway 上游路径/协议回归夹具 |
| `supervisor/src/gateway/testdata/qwenpaw-2.2.2.post1-index.html` | `7c2f6cc4bdc8bbd242d41c998bd841884b26a12a5c4eb5d4dc8feffdb80400ef` | Gateway 上游路径/协议回归夹具 |
| `supervisor/src/gateway/testdata/qwenpaw-2.2.2.post1-login.js` | `b2b0449357aaec831093bf65ffc78d1e10f92ed2b5faeb9ab37cf39f0e2e3969` | Gateway 上游路径/协议回归夹具 |
| `supervisor/src/gateway/testdata/qwenpaw-2.3.0-chat.js` | `b37737563f7518211bd1f06ffd1bf5a54d9d05c5f536a84af42ee9991a8f2473` | Gateway 上游路径/协议回归夹具 |
| `supervisor/src/gateway/testdata/qwenpaw-2.3.0-login-logo.js` | `0e76446ec7641a8543a7b3bb582abc000cb149038b0d8627405746551de9bb47` | QwenPaw 2.3.0 登录 Logo 路径回归；不代表完整 base-path 契约 |

## CI/CD

| Workflow | 触发 |
|:---------|:-----|
| `ci.yml` | 面向 main 的 PR、推送到 main 或手动触发。五项检查通过后上传无签名候选 FPK，保留 14 天。 |

## 最近发布记录

| 版本 | 发布日期 |
|:-----|:----:|
| `v2.1.0-rc.3` | 2026-11-03 |
| `v2.1.0-rc.2` | 2026-11-03 |
| `v2.1.0-rc.1` | 2026-11-02 |
| `v2.0.1` | 2026-11-02 |
| `v2.0.0-rc.1` | 2026-11-02 |

---

生成命令：`python3 scripts/gen-audit.py`
