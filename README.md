# Tong.Bot

基于 Rust 的独立 QQ 协议客户端，内置 Web 管理台，通过 OneBot v11 接入机器人应用。

无需运行官方 QQ 客户端。登录与通信签名由外部 **Tong.sign** 服务提供。

**加入 QQ 群 [1025919424](https://qm.qq.com/q/o4BTD6TqZa)**，按群内说明获取 Tong.sign 服务地址并申请个人 Key。请勿在群内发送个人 Key。

项目处于早期阶段 目前有很多功能需要慢慢完善。
## 功能

- **账号管理**支持多实例、扫码登录、账号密码登录、手动人机验证和短信验证，可选择 LinuxQQ 或 MacQQ 协议。
- **消息收发**：私聊、群聊及多种消息类型，具体范围见 [OneBot 支持矩阵](docs/onebot-v11.md)。
- **OneBot 连接**：HTTP API、正向 / 反向 WebSocket、HTTP 上报，均可在网页配置。“系统设置 → 默认节点”支持四类多节点模板，账号首次生成配置时复制并独立管理；原全局反向 WS 仍适用于所有现有及未来账号。
- **Web 管理台**：运行状态、实时日志、接口调试、加密登录态迁移，支持深色模式和手机访问。

## 快速开始

准备 Rust **1.97.1**、Node.js **24**，以及可用的 Tong.sign 服务地址和密钥。Node.js 仅用于构建管理网页。

```sh
git clone https://github.com/Tong068/Tong.Bot.git
cd Tong.Bot
npm ci --prefix web
npm run build --prefix web
cargo run --locked --release -p tong-server
```

打开 [管理台](http://127.0.0.1:8080/admin/)，依次完成：

1. 创建管理员账号，密码至少 12 个字符。
2. 填写 Tong.sign 地址和密钥，测试连接并保存。
3. 新建 QQ 实例，选择“启动 / 登录”扫码，或点“密码登录”输入 QQ 号和密码。
4. 在“OneBot 连接”中添加连接，对接机器人应用。

Bot 的所有账号共用一条 WebSocket 连接，向 Tong.sign 上报注册和账号心跳结果。支持 v2 时，这条连接还接收任务提示并检测服务重启。原有签名地址和密钥继续使用，HTTPS 地址自动使用 WSS。签名服务管理员能关联 QQ 号并查看在线时间，请使用可信服务并在跨主机时启用 HTTPS。升级时请检查[代理设置、上报字段和确认窗口](docs/protocol.md#tongsign-控制通道与在线状态)。

配置和账号数据默认保存在 `.private/tong-client/`，重启后保留。监听地址、端口及部署路径可通过 `--host`、`--port`、`--data-dir`、`--ui-dir` 调整。

## 文档

- [部署指南（Linux / Docker）](docs/deployment.md)
- [内存策略与可重复基准](docs/memory.md)
- [消息历史查询优化与实测](docs/query-performance.md)
- [性能优化与实测](docs/performance.md)
- [OneBot 连接配置](docs/onebot-web-config.md)
- [管理 API 与调试](docs/admin-api.md)
- [加密登录态迁移](docs/migration.md)
- [Linux / Mac QQ 协议支持与限制](docs/mac-protocol.md)

## 来源与许可

管理网页使用了 [SnowLuma](https://github.com/SnowLuma/SnowLuma) 的大部分组件与资源。\
项目参考了 [LagrangeV2](https://github.com/LagrangeDev/Lagrange.Core)和[LuckyLilliaBot](https://github.com/LLOneBot/LuckyLilliaBot) 的协议定义与实现思路\
项目未声明统一许可证，第三方内容保留各自的版权和许可，详见 [来源与第三方声明](THIRD_PARTY_NOTICES.md)。
