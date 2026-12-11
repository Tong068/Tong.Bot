# Tong.Bot

基于 Rust 的独立 QQ 协议客户端，内置 Web 管理台，通过 OneBot v11 接入机器人应用。

无需运行官方 QQ 客户端；登录与通信签名依赖外部 **Tong.sign** 服务。

项目处于早期阶段 目前有很多功能需要慢慢完善。
## 功能

- **账号管理**：多实例、扫码登录、LinuxQQ / MacQQ 协议选择。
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
3. 新建 QQ 实例，扫码登录。
4. 在“OneBot 连接”中添加连接，对接机器人应用。

配置和账号数据默认保存在 `.private/tong-client/`，重启后保留。监听地址、端口及部署路径可通过 `--host`、`--port`、`--data-dir`、`--ui-dir` 调整。

服务重启后会在后台自动恢复此前通过“启动 / 登录”发起运行、且已保存登录态的账号，最多同时恢复 5 个。运行意图保存在 `accounts/startup-state.json`，正常关闭服务不会清除；手动停止、退出登录、删除或导出迁移会取消自动恢复，导入或恢复本机使用权后仍需手动启动一次。首次升级到此功能时没有历史运行记录，需要在新版中手动启动所需账号一次。保留同一数据目录和设备即可复用票据；无票据不会自动发起扫码，失效票据或设备验证仍可能需要人工处理。

恢复登录的首次连接准备阶段遇到网络或签名服务暂不可用时，以 1、2、4、8、16、30 秒间隔重试，可随时停止账号；鉴权、设备、协议或票据错误沿用现有失败处理，不无限重试登录。Web 管理员会话仍在服务重启后失效，需要重新登录管理台，不影响 QQ 自动上线。

恢复登录提示 `SSO_AUTHENTICATION_MISMATCH` 等需要重新登录的错误时，在账号页点击“重新扫码登录”，使用原 QQ 账号完成扫码确认。该操作保留账号、设备及 OneBot 连接配置，成功取得新登录票据后才替换旧票据；二维码过期或取消后可以重新获取，无需删除实例。

需要排查协议问题时，进入对应账号的“配置”，勾选“Debug：记录此账号完整收发包”并保存。开关按账号持久化，在线修改立即生效，无需重连；其他账号仍按各自设置运行。记录覆盖该账号 QQ SSO 主连接的登录、恢复、心跳、业务请求、应答及主动推送，包含原始完整帧和可解码响应的完整正文，坏包及部分收发也会标记并保留实际收到或发出的字节。记录从启用时开始，不包含 Sign HTTP、媒体上传下载 HTTP 或 OneBot 流量。

数据包按账号保存在数据目录的 `accounts/<实例 UUID>/packet-debug/packets-*.jsonl`，账号配置里显示实际目录。每条含时间、连接 ID、方向、命令、序号、原始 `frameHex`；响应的 `decoded.bodyHex` 为解码后的完整正文。文件约 64 MiB 分卷（单条记录不会拆开），不采样、不截断、不自动删除旧文件。记录可能含消息与认证信息，仅写入服务器私有目录，不进入普通日志或网页日志流；排查后可关闭 Debug 并自行清理文件。磁盘故障或写入队列超过 128 包 / 64 MiB 时会明确报告“Debug 记录异常”并停止记录，QQ 连接继续运行；排除问题后重新保存启用设置即可恢复。

运行中的账号支持在 Tong.sign 更新或重启后自动恢复，无需重启 Bot。检测到签名上下文失效或服务不可用后，账号会暂时离线，自动重建上下文、验证保存会话并恢复在线；空闲时每 15 秒检查服务启动标识，失败后以 1、2、4、8、16、30 秒间隔重试。恢复期间的业务请求会返回失败，已发送或结果未知的消息不会自动重发。旧 QQ 票据被明确拒绝、鉴权失败或协议不兼容仍需处理相应错误。部署此功能只需更新 Bot 一次，保留原设备和账号数据，后续 Sign 重启无需手动重启 Bot。

## 自动构建与发布

GitHub Actions 在 `master` 提交、PR 和手动运行时自动测试并构建 Windows x64 exe、Linux x64 可执行文件及 Docker 镜像。可在 Actions 的运行详情中下载 `release-windows-x86_64` / `release-linux-x86_64`，发布包包含管理网页与 `tong-media-tool`，无需安装 Rust 或 Node.js。

推送 `v0.1.0` 这类版本标签后，流水线自动创建 [GitHub Release](https://github.com/Tong068/Tong.Bot/releases)，附带发布包和 SHA-256 校验文件。Docker 镜像发布到 `ghcr.io/tong068/tong.bot`：`edge` 跟随 master，`latest` 跟随正式版本，预发布标签不会覆盖 `latest`。完整触发规则、下载运行方法和权限要求见[流水线说明](docs/ci-cd.md)。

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

## 日志

日志统一显示中文摘要、等级、分类、账号、错误码和请求 ID。消息按 ICQQ 的消息段顺序显示：Web 摘要使用 `[图片]`、`[语音]`、`[视频]`、`[文件]`、`[表情:ID]`、`[回复]` 等标记；终端使用 `recv from: [Group: 群名(群号), Member: 昵称(QQ号)] {image:MD5}` 样式，存在已验证媒体哈希时附上哈希，缺少时保留类型标记。分类包含系统、账号、登录、消息、签名、OneBot、HTTP 和协议。

- `TONG_LOG_FORMAT=text`（默认）：终端、重定向输出及容器均使用中文单行文本。文本时间使用 UTC，带 `Z`；Web 按浏览器本地时区显示，详情包含完整时间。
- `TONG_LOG_FORMAT=json`：使用结构化 JSONL；`TONG_LOG_FORMAT=auto`：交互终端使用可读文本，重定向输出及容器使用 JSONL。已有环境变量会覆盖默认值，升级后如需文本输出，请将原来的 `auto` / `json` 改为 `text` 或移除该变量。
- `RUST_LOG=info`（默认）：关键状态、消息收发及异常。`RUST_LOG=debug` 可查看登录阶段耗时、正常 HTTP 读取、签名成功和协议请求细节。
- `NO_COLOR=1` 关闭终端颜色。非终端文本输出始终不含颜色控制符。
- `--log-messages=false` 关闭消息正文记录，仍记录方向、目标和发送结果。昵称与消息中的控制字符会被转义，长摘要会截断。

Web「QQ 日志」提供全部活动、消息收发、异常视图，并支持账号、等级、分类和请求 ID 搜索。详情中的「查看关联日志」可串起同一操作；一次操作产生多条消息时，每条消息有独立请求 ID，并通过父请求 ID 关联。

已知的客户端标志（ElemFlags2/字段 9）、发送者附加信息和普通通用标志不计入消息正文；未知内容、畸形元素或未展开的长消息仍显示 `[未解析消息]`，详情的 `unsupportedFields` 保留对应字段编号。未支持的推送会附带数字类型、子类型和 C2C 命令号；未知 OneBot action 保留合法接口名并记为警告，便于识别机器人框架的能力探测。

Mac 的在线设备列表由 `RegisterProxy.PushParams` 初始化、设备变化推送更新；`get_online_clients` 在没有快照或 `no_cache=true` 时发起有界刷新，等待当前连接的新快照，兼容服务器省略广播序号。消息推送 ACK 是单向确认，日志仅记“确认已写出”，不会等待不存在的 ACK 回复，也不代表用户发送的消息已被服务端接受。群聊及私聊撤回推送可转换为 OneBot 撤回通知；原消息不在当前账号索引中时返回 `message_id=0, message_id_available=false`，保留 QQ 消息序号。

发送结果分为服务端已确认、未发送、服务端拒绝、结果未知；服务端确认不代表收件人已阅读。正常心跳不会反复记录上线，相同后台异常在 30 秒窗口内合并计数，后续变化会附上此前重复次数。带独立请求 ID 的消息和操作结果不合并。

服务端与 Web 各保留最近 2000 条活动日志，服务端缓存仅在内存中，重启后清空；事件流仍不支持历史回放，重载快照只能补回缓冲区内的记录。导出只包含当前筛选结果。
