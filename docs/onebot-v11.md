# Tong.Bot OneBot v11

OneBot 由 Rust `crates/server/src/onebot.rs`、`onebot/` 和 `onebot_net.rs` 实现。管理台调试、HTTP API 和 WebSocket 共用同一动作注册表与账号运行时。

## 能力与合同

- [动作支持矩阵](ONEBOT11_MATRIX.md)：逐项动作、参数、实现位置和边界。
- [协议与执行说明](ONEBOT11.md)：SSO、消息、分页、结果语义和验证记录。
- [迁入与实现证据](tong-api-support.md)：来源、增量实现及验收范围。
- [运行时目录快照](onebot-runtime-catalog.json)：规范动作、别名、参数和返回 schema；在线实例以 `GET /admin/api/catalog` 为准。

`docs/onebot-actions.json` 和 `docs/onebot-local-extensions.json` 在编译时合并到服务中，构建与 Docker 镜像都需要这两个文件。未知动作、无效参数和缺少运行条件返回明确失败。支持声明按有效合同判断，不表示每种账号权限和网络条件都能成功。

## 连接与鉴权

在管理台为账号配置 HTTP API、正向 WebSocket、反向 WebSocket 或 HTTP 事件上报。每条连接拥有独立凭据、监听/目标地址和启用状态，保存后应用，重启后恢复。管理端口提供 `/admin/api`，外部 OneBot 使用所配置连接的地址与端口。

管理会话使用 Cookie、Origin 和 CSRF 校验；OneBot 连接使用自己的 Access Token，HTTP 事件上报可配置 HMAC Secret。管理 Cookie 不替代 OneBot token，签名服务凭据也不作为 OneBot token。

动作调用使用 `{action,params,echo}`；结果及 `echo` 由共享分发器返回。对已经开始的业务请求，失败或超时可能意味着结果未知；调用方应按返回字段判断，不能自动重发消息、审批或其他写操作。完整配置步骤见 [网页配置](onebot-web-config.md)。

## 音乐卡片

音乐卡片：支持 `music` 消息段，包括平台歌曲 ID（如 `{"type":"music","data":{"type":"163","id":"185"}}`）以及自定义音卡（`type: "custom"`，必填 `url`、`audio`、`title`，可选 `image`、`content`）。也兼容带平台名、无 ID 的自定义数据；有 ID 时优先按平台歌曲处理。`content` 映射为音卡 API 的 `singer`。群聊、私聊、临时会话、混合文件消息和合并转发节点共用转换流程，CQ 字符串同样支持。

在管理台“系统设置 → 音乐卡片”设置全局音卡 API，留空使用 `https://api-arksign.9e.nz:442/music_card/card?key=snowluma-wing-tong`。可填写完整 HTTP(S) 路径和 query；保存立即生效，所有账号共用，配置写入私有目录的 `music.json` 并在重启后恢复。该配置独立于 Tong.sign 登录签名服务。

发送时向音卡 API POST JSON，再将返回的原始 UTF-8 JSON 卡片按现有 LightApp 协议压缩编码。单次请求超时 15 秒，卡片上限 64 KiB。HTTP 错误、错误响应对象或畸形卡片会返回 `MUSIC_SIGN_*` 和 `delivery: "not-sent"`，不自动重试或回退未签名卡片；混合消息中已完成的发送仍由 `completed_message_ids` / `batch_delivery` 表示。自动化测试验证参数、HTTP、配置及编码，实际 QQ 展示和播放需要真实客户端验证。

## 本地验证

```powershell
cargo test --locked -p tong-server
pwsh -File scripts/start-test-deployments.ps1
```

隔离部署与 HTTP 检查流程见 [验证记录](validation.md)。默认自动测试不进行真实 QQ 登录或消息发送。

协议参考：[OneBot 11 官方规范](https://github.com/botuniverse/onebot-11)。
