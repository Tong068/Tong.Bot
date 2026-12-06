# Tong.Bot

独立 QQ 协议客户端。生产后端使用从 SnowLuma.sign 迁移并适配的 Rust 协议与 OneBot 实现，提供 Tong.Bot 管理 API，并由 Rust 服务托管 React/Vite 静态页面。客户端不需要官方 QQ 进程、注入、Hook 或 `wrapper.node`。签名只调用外部 API，仅使用 Tong.sign；仓库不包含内置 sign 算法或签名服务。

## 项目结构

仓库根目录是 Rust Cargo workspace，后端统一位于 `crates/`，前端位于 `web/`。下述命令都在仓库根目录执行。

```text
Cargo.toml / Cargo.lock / rust-toolchain.toml
crates/
  core/          QQ 协议编码、登录/传输加密和外部签名响应类型
  runtime/       账号、登录、网络、存储与签名服务连接
  server/        Tong.Bot 服务入口、管理 API、OneBot 与静态页面
  client/        辅助 Rust 客户端
  media-tool/    音频转换辅助工具
web/             React 管理台，构建输出 web/dist/
docs/            接口合同、部署说明与验证记录
scripts/         启动和集成检查脚本
```

默认 Cargo 成员是 `tong-server`，构建产物位于根目录 `target/`；测试按 crate 放在源码单元测试和各自的 `tests/` 中。

项目自身统一使用 Tong 命名：Rust 包和程序为 `tong-*`，前端组件位于 `web/src/tong/`，账号迁移文件为 `.tongaccount`。辅助客户端使用 `TONG_RESTART_ACCOUNTS` 和 `TONG_BUILD_ID`，合成对端使用 `TONG_SYNTHETIC_PORT` 和 `TONG_SYNTHETIC_WEB_PORT`。本项目尚未投产，不提供旧名称或旧数据格式的兼容支持；迁入代码的来源、版权和许可声明保留原名称。

## 开发运行

需要 Rust 1.97.1 和 Node.js 24（Node 仅用于构建网页）。可选音频工具 `tong-media-tool` 还需要 C 编译环境和 libclang；默认后端构建不包含该工具。

```powershell
npm ci --prefix web
npm run build --prefix web
cargo build --locked -p tong-server
cargo test --locked -p tong-core -p tong-runtime -p tong-server
```

直接启动，无需配置管理员或签名环境变量：

```powershell
cargo run --locked -p tong-server
```

打开 `http://127.0.0.1:8080/admin/`，首次访问创建管理员账号与密码（至少 12 个字符），登录后填写Tong.sign API 根地址和密钥。可先测试连接，再保存并进入控制台；也可稍后在“系统设置 → 签名服务”完成。随后新建 QQ 实例并扫码登录。

数据默认保存在当前目录 `.private/tong-client`，静态目录默认 `web/dist`。可用 `--data-dir`、`--ui-dir`、`--host`、`--port` 指定部署路径与监听地址。管理员哈希与签名配置落盘，重启恢复；系统设置支持修改管理员密码并撤销旧会话。

签名仅调用 Tong.sign，旧签名适配已删除。更换签名服务前必须停止所有运行中的账号。旧环境变量仅在尚无持久化配置时导入，之后以网页保存值为准。已有 Tong.sign 配置继续有效；已保存的旧签名配置会停用，需在网页重新填写 Tong.sign 地址和密钥。

OneBot 连接现在可直接在网页“OneBot 连接”中新增、编辑、启停和删除。按账号配置 HTTP API / 正向 WS / 反向 WS / HTTP 上报、地址/端口、独立 token 和连接参数，保存即生效并在重启后恢复。旧环境变量入口已经移除，详见 [网页配置说明](docs/onebot-web-config.md)。

管理台默认进入运行概览，集中展示账号、连接、签名服务和最近日志。账号使用紧凑表格，连接按账号与类型筛选，调试提供请求/响应工作区与接口目录；支持浅色、深色及手机布局。

## 部署与接口

- [Linux / Docker 部署](docs/deployment.md)
- [管理与调试 API](docs/admin-api.md)
- [OneBot v11 支持矩阵](docs/onebot-v11.md)
- [网页配置 OneBot 连接](docs/onebot-web-config.md)
- [协议能力与签名生命周期](docs/protocol.md)
- [加密登录态迁移](docs/migration.md)
- [来源与许可](THIRD_PARTY_NOTICES.md)
- [验证记录](docs/validation.md)

本机开发和 HTTP 验证使用 Rust `tong-server`；`scripts/start-live.ps1` 从私有配置启动已构建的 Rust 发布版，`scripts/start-test-deployments.ps1` 可启动两个隔离实例验证管理 API。测试凭据保存在忽略的 `.private` 目录中，不要提交或公开。

QQ profile 和宿主 OS 是两个概念。实例可选择 LinuxQQ 3.2.35-54395 或 MacQQ 7.0.3-54395；Mac 使用独立 Tong.sign SDK 生命周期，需远端 Linux x64 完整能力。Bot 宿主、QQ 协议和签名宿主分别处理。Mac 当前验收为本地合成测试，范围与限制见 [Mac 协议支持](docs/mac-protocol.md)。健康、QQ 在线、签名可用和 OneBot 节点连接分别展示。

不实现 Milky、OneBot v12、MCP、QQ 注入或 SnowLuma 原生组件。前端迁入并适配 SnowLuma 的主题、基础控件、登录背景及控制台框架；保留其原始许可和来源声明，详见 [前端来源记录](docs/frontend-source.md)。尚未实现的 OneBot action、消息段及字段明确拒绝，不返回伪造成功。
