# 管理和调试接口

内部接口以 `/admin/api` 为前缀，不属于 OneBot。JSON 字段使用 camelCase。管理 Cookie 为 HttpOnly、SameSite=Strict、8 小时绝对期限；生产 HTTPS 强制 Secure。会话不持久化。

所有写操作要求精确匹配 `TONG_BOT_ADMIN_ORIGIN` 的 Origin 和 `X-Tong-Admin: 1`；除登录外还要求 `X-CSRF-Token`。API、二维码、导出及流响应 `Cache-Control: no-store`。登录全局每分钟最多 5 次、最多 2 个并行密码哈希，活跃会话最多 64 个。

| 路由 | 方式与用途 |
| --- | --- |
| `/session` | GET 认证状态、初始化状态；已登录返回 csrf、username |
| `/auth/login` | POST `{username,password}`，返回 csrf、username |
| `/auth/logout` | POST 撤销当前会话与迁移预览 |
| `/instances` | GET 安全状态列表；POST `{displayName,profile,deviceName?}` 新建离线实例 |
| `/instances/{id}` | PATCH `{displayName?,deviceName?}`；绑定后禁止修改设备 |
| `/instances/{id}/start` | POST 发起真实登录/票据恢复 |
| `/instances/{id}/stop` | POST 停止连接并保留恢复票据 |
| `/instances/{id}/logout` | POST 退出本客户端账号并清理票据 |
| `/instances/{id}/qr` | GET 当前登录尝试二维码，禁止缓存 |
| `/catalog` | GET 实际实现的 action、参数、返回结构和示例 |
| `/debug/call` | POST `{instanceId,action,params,echo?}`；与外部 OneBot 共用分发器 |
| `/debug/upload` | POST multipart `file`；最多 512 KiB PNG/JPEG/GIF/WebP，返回标准 image 段可用的 base64 file；上传本身不发送 QQ |
| `/events?after={seq}` | GET 认证 SSE；支持 Last-Event-ID 续订，断开后重新认证 |
| `/logs` | GET 最新 QQ 消息与账号事件，独立来源通道 |
| `/streams/status` | GET 队列、丢失、慢订阅者与保留策略 |
| `/audit` | GET 动作、结果和脱敏账号；不含正文、密码或票据 |
| `/nodes` | GET 实际 OneBot 节点状态；不含凭据 |
| `/onebot/connections` | GET 网页连接配置及状态；POST 新增连接并应用 |
| `/onebot/connections/{id}` | PUT 完整配置加 revision；DELETE `{revision}`，关闭并删除节点 |
| `/instances/{id}/export` | POST `{password,stopSource}`，加密下载流 |
| `/migration/preview` | POST multipart `file`、`password`，验证后返回 5 分钟会话绑定 previewId |
| `/migration/import` | POST `{previewId,overwriteId?}`；明确覆盖且目标必须离线，原子落盘 |

响应失败为 `{error:稳定错误码}`，不回显异常消息、请求正文或 sign 返回秘密。未知 JSON 顶层字段及重复字段被拒绝。上传限制在后端验证，迁移输入上限约 256 KiB；不接收路径，不读取客户端指定主机文件。

SSE 内容为 `{sequence,time,kind,instanceId,data}`。`qq_log` 和 `onebot` 为已分类的业务来源，`api_call` 为调用活动，诊断溢出用 `dropped` 和准确计数报告。业务事件慢消费者会被断开，不伪装已送达；日志与诊断历史是有界内存窗口，默认不落盘。管理页访问和静态文件请求不会生成 QQ 日志。

登录态预览只保留 8 项，5 分钟失效；管理员退出、完成导入及服务退出清理。导出无需临时明文文件，密码和票据不进入浏览器存储或审计。活跃 QQ 内容仅向认证管理员及配置了独立凭据的 OneBot 应用提供。

## 网页 OneBot 配置契约

写入字段：`name, instanceId, kind, enabled, host, port, url, accessToken?, httpSecret?, heartbeatSeconds, reconnectSeconds, requestTimeoutSeconds, reportSelfMessage`。更新必须带当前 `revision`，新建禁止传 revision；服务端生成 id。kind 为 `http_api | forward_ws | reverse_ws | http_post`，创建后不变。

`accessToken` / `httpSecret` 省略保留旧值，传空字符串请求清空，null 拒绝。HTTP 上报可无 token，其余类型必须有至少 16 字符 token。响应只包含 `hasAccessToken`、`hasHttpSecret`，不会包含秘密原值；`status` 为对应节点真实运行状态。节点列表、保存、更新均返回同一安全 DTO。

`ONEBOT_REVISION_CONFLICT`、`ONEBOT_PORT_CONFLICT`、`ONEBOT_NAME_CONFLICT` 返回 409；未找到节点返回 404；32 节点上限返回 429；非法输入返回 400。写入失败不修改内存配置或运行实例。已落盘但监听启动失败时保存返回节点 error 状态，可编辑修复；保存成功不等于连接成功。详情见 [网页配置说明](onebot-web-config.md)。
