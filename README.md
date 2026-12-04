# Tong.Bot

独立 QQ 协议客户端。ASP.NET Core 承载账号实例、管理 API、OneBot v11 和 React/Vite 生产静态资源。客户端不需要官方 QQ 进程、注入、Hook 或 `wrapper.node`。Tong.sign 是独立部署的签名服务，不包含在本项目中。

## 开发运行

需要 .NET SDK 10 和 Node.js 24（Node 仅用于构建网页）。

```powershell
npm ci --prefix web
npm run build --prefix web
dotnet build src/Tong.Bot/Tong.Bot.csproj -c Release -p:IsAotCompatible=false
dotnet run --project tests/Tong.Bot.Tests -c Release -p:IsAotCompatible=false
```

通过私有环境设置 `TONG_BOT_ADMIN_USERNAME` 和 `TONG_BOT_ADMIN_PASSWORD`（至少 12 个字符），首次启动生成管理员哈希。已有管理员不会被环境变量覆盖。

```powershell
$env:ASPNETCORE_URLS = 'http://127.0.0.1:8080'
$env:TONG_BOT_ADMIN_ORIGIN = 'http://127.0.0.1:8080'
$env:TONG_BOT_DATA = 'F:\private\tong-bot-data'
dotnet run --no-build --project src/Tong.Bot/Tong.Bot.csproj -c Release
```

打开 `http://127.0.0.1:8080/admin/`。配置好 Tong.sign 后，在管理台新建实例并启动，使用本轮生成的二维码登录。

`TONG_BOT_SIGN_URL` 使用部署地址的 `/api/` 前缀；固定 Bearer token 使用 `TONG_BOT_SIGN_TOKEN` 或 `TONG_BOT_SIGN_TOKEN_FILE`。网页只调用本后端。`TONG_BOT_ONEBOT_TOKEN` 是旧兼容入口的独立机器人接口凭据，至少 16 个字符；没有配置时旧兼容入口不开放。网页节点使用各自的独立凭据。真实环境不要使用测试凭据。

OneBot 连接现在可直接在网页“OneBot 连接”中新增、编辑、启停和删除。按账号配置 HTTP API / 正向 WS / 反向 WS / HTTP 上报、地址/端口、独立 token 和连接参数，保存即生效并在重启后恢复。网页节点不依赖上述旧环境变量入口，详见 [网页配置说明](docs/onebot-web-config.md)。

## 部署与接口

- [Linux / Docker 部署](docs/deployment.md)
- [管理与调试 API](docs/admin-api.md)
- [OneBot v11 支持矩阵](docs/onebot-v11.md)
- [网页配置 OneBot 连接](docs/onebot-web-config.md)
- [协议能力与签名生命周期](docs/protocol.md)
- [加密登录态迁移](docs/migration.md)
- [来源与许可](THIRD_PARTY_NOTICES.md)
- [验证记录](docs/validation.md)

本轮本机实机部署运行在 `http://127.0.0.1:18084/admin/`，使用 `.private/migrated/app-web-connections` 发布目录与 `.private/migrated/private-data` 独立数据目录。初始管理员用户名及随机密码在忽略的 `.private/migrated/settings.json`，不提交、不公开。源实例已停止，只有迁移后的账号运行。重新启动此本机部署使用 `scripts/start-live.ps1` 的 `-ConfigurationFile .private/migrated/settings.json -DeploymentDirectory .private/migrated/app-web-connections`，另通过 `-Dotnet` 指定已安装运行时。脚本拒绝重复启动同一已记录进程。

QQ profile 和宿主 OS 是两个概念。客户端目标宿主为 .NET 10 支持的 Linux x64、Windows x64、macOS；实际验收范围以验证记录为准。Tong.sign 完整 Linux/Mac profile 能力要求 Linux x64 签名宿主。健康、QQ 在线、签名 token 就绪和 OneBot 节点连接分别展示。

不实现 Milky、OneBot v12、MCP、QQ 注入或 SnowLuma 原生组件。原创前端按用户确认参考功能独立实现，不包含 SnowLuma 受限源码和品牌资源。尚未实现的 OneBot action、消息段及字段明确拒绝，不返回伪造成功。
