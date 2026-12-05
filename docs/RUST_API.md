# Rust 服务入口与 API

仓库根目录的 Cargo workspace 默认构建 `crates/server`，可执行文件为 `tong-server`。该进程提供 Tong.Bot 管理服务，签名仅通过外部 API 完成。辅助 `crates/client` 不属于默认部署路径。

```powershell
cargo build --locked --release -p tong-server
cargo test --locked -p tong-server
```

二进制位于 `target/release/`。React 管理台构建到 `web/dist/`；启动时用 `TONG_BOT_WEB_DIR` 指向该目录，容器中静态资源位于 `/app/wwwroot`。

| 接口 | 用途与鉴权 |
| --- | --- |
| `/healthz` | HTTP 进程健康，不表示 QQ 在线 |
| `/admin/` | Tong.Bot React 管理台 |
| `/admin/api/*` | 管理员会话、账号、OneBot 配置、迁移、调试及事件；Cookie / Origin / CSRF |
| `/readyz` | 外部签名 API 能力检查，不可用返回 503 |
| `/v1/capabilities` | 仅描述 Bot 客户端能力，`coldSigning/postLoginSigning=false` |
| `/v1/contexts*` / `/api/sign/*` | 本地签名接口已移除，返回 404 |
| 网页配置的 OneBot 监听器 | 所属账号的 HTTP / WebSocket；各连接独立 token |

旧浏览器管理 `/api` 路由已经移除。外部签名 API、管理会话与 OneBot 连接的凭据分别校验。

完整配置见 [部署说明](deployment.md)，管理字段见 [管理 API](admin-api.md)，账号与签名模块见 [协议运行时](protocol.md)，业务动作见 [OneBot 文档](ONEBOT11.md)。

日志使用 `tracing`，记录固定操作、状态与错误码。排查账号问题时应分别检查 HTTP 健康、QQ 在线、签名健康和 OneBot 连接状态；日志与请求结果不能替代真实消息送达确认。
