# 管理和调试接口

Tong.Bot React 管理台只调用 `/admin/api`，不依赖 旧管理网页 API。JSON 字段使用 camelCase。管理 Cookie 为 HttpOnly、SameSite=Strict、8 小时绝对期限；生产 HTTPS 强制 Secure。会话不持久化。

所有写操作要求同源 Origin 和 `X-Tong-Admin: 1`；若设置 `TONG_BOT_ADMIN_ORIGIN` 则精确匹配该值。未设置时允许 IP/localhost HTTP 或 HTTPS 同源访问。除登录与首次设置外还要求 `X-CSRF-Token`。API、二维码、导出及流响应 `Cache-Control: no-store`。登录全局每分钟最多 5 次、密码哈希串行验证，活跃会话最多 64 个。

| 路由 | 方式与用途 |
| --- | --- |
| `/session` | GET 认证状态、初始化状态；已登录返回 csrf、username |
| `/setup` | POST `{username,password}`，仅首次成功；返回 `{initialized:true,username,csrf}` 并签发管理会话 Cookie，无需再次登录；并发或重复初始化返回 409 |
| `/auth/password` | POST `{currentPassword,newPassword}`，成功后撤销全部会话 |
| `/settings/sign` | GET 返回 url/hasToken/configured/revision，仅适配 Tong.sign，不返回密钥；PUT `{url,token?,revision}` 保存并应用 |
| `/settings/sign/test` | POST 同保存参数，仅测试不保存；密钥省略只允许保留同地址的已存密钥 |
| `/auth/login` | POST `{username,password}`，返回 csrf、username |
| `/auth/logout` | POST 撤销当前会话与迁移预览 |
| `/sign/status` | GET Tong.sign 配置、健康状态和固定协议路径；后台探测并共享 15 秒缓存，首次立即返回 `state:checking`；`state` 为 `unconfigured/checking/healthy/unhealthy`，`checkedAt` 为最近完成检测的 Unix 毫秒时间或 null；失败不回退本地 |
| `/instances` | GET 安全状态列表；POST `{displayName,profile,deviceName?}` 新建离线实例；最多 3000 个，创建和迁移导入共用此上限 |
| `/instances/{id}` | PATCH `{displayName?,deviceName?,packetDebug?}`；绑定后禁止修改设备；`packetDebug` 为本账号独立的完整收发包记录开关，默认 `false`，在线修改不重连 |
| `/instances/{id}/start` | POST 发起真实登录/票据恢复 |
| `/instances/{id}/renew-qr` | POST 为已停止的实例重新发起扫码登录；保留原账号、设备与旧票据，新登录成功后更新票据 |
| `/instances/{id}/stop` | POST 停止连接并保留恢复票据 |
| `/instances/{id}/logout` | POST 退出本客户端账号并清理票据 |
| `/instances/{id}` | DELETE 停止并删除实例及本机数据、关联 OneBot 连接；无需签名服务可用 |
| `/instances/{id}/qr` | GET 当前登录尝试二维码：200 PNG；202 正在生成/认证，继续轮询；204 已在线；409 未启动或登录失败（含具体错误码）；禁止缓存 |
| `/instances/{id}/resume` | POST 在管理员确认后恢复已导出源账号的本机使用权；不会自动启动 |
| `/catalog` | GET 实际实现的 action、参数、返回结构和示例 |
| `/debug/call` | POST `{instanceId,action,params,echo?}`；与外部 OneBot 共用分发器 |
| `/debug/call-stream` | POST 与 `/debug/call` 同格式；使用同一真实分发器，返回 `application/x-ndjson`，逐行呈现流式帧；仍要求管理 Cookie、Origin 和 CSRF |
| `/debug/activity` | GET SSE；合并所有账号的 OneBot 事件和 API 调用，供开发者工具实时活动使用；与 `/events` 诊断流独立 |
| `/debug/upload` | POST multipart `file`；最多 512 KiB PNG/JPEG/GIF/WebP，返回标准 image 段可用的 base64 file；上传本身不发送 QQ |
| `/events?after={seq}&streamId={id}` | GET 认证实时 SSE；可检测续接缺口，不支持历史回放；支持 Last-Event-ID，断开后重新认证 |
| `/logs` | GET 当前内存 QQ 消息日志快照（最近 128 条保留协议事件中的消息部分） |
| `/streams/status` | GET 实时流缓冲容量、回放能力和内存快照保留策略 |
| `/audit` | GET 动作、结果和脱敏账号；不含正文、密码或票据 |
| `/nodes` | GET 实际 OneBot 节点状态；全局连接按账号展开，不含凭据 |
| `/onebot/connections` | GET 网页连接配置及状态（全局配置只返回一条汇总）；POST 新增连接并应用 |
| `/onebot/connections/{id}` | PUT 完整配置加 revision；DELETE `{revision}`，关闭并删除此配置对应的连接 |
| `/onebot/defaults` | GET `{revision,connections}` 默认节点模板；PUT `{revision,connections}` 整体保存，支持四类多节点，仅供首次生成账号配置使用 |
| `/instances/{id}/export` | POST `{password,stopSource:true}`，停止并挂起源账号，下载 Tong Envelope `.tongaccount` |
| `/migration/preview` | POST multipart `file`、`password`，验证后返回 10 分钟会话绑定 previewId |
| `/migration/import` | POST `{previewId}`；只创建新实例，QQ 或设备冲突会拒绝，不覆盖 |

响应失败包含稳定错误码，不回显异常消息、请求正文或签名返回秘密。未知 JSON 顶层字段及重复字段被拒绝。迁移文件最大 2 MiB，账号数据、加密方式与错误码见[登录态迁移](migration.md)。上传不接收路径，不读取客户端指定主机文件。

恢复登录返回 `SSO_AUTHENTICATION_MISMATCH`、`LOGIN_QR_REQUIRED` 或 `TONG_SIGN_FRESH_QR_REQUIRED` 时，账号页提供“重新扫码登录”，调用 `/instances/{id}/renew-qr`，不再重复恢复旧登录态。该接口沿用管理会话、同源和 CSRF 校验，不接受正在运行或已迁移挂起的实例。扫码必须使用原绑定账号；取消、过期或登录失败不会删除旧票据，也不会重置设备或 OneBot 连接。认证错误仍保留原错误码，不放宽 SSO 响应校验。

新建实例的 `pendingLogin` 在首次注册和 D2 心跳验证成功前保持 `true`，收到登录票据不代表绑定成功。成功证据单独保存在实例私有目录的 `login-success.json`，不改变票据格式。未完成首次登录但已有票据时，`/start` 和网页重试会重新扫码，而非反复恢复失败票据；失败或停止清理当前二维码并释放本次 QQ 登录占用，设备、消息和 OneBot 配置继续保留。

扫码前不知道 QQ，因此不以历史实例限制登录。扫码识别账号后，仅拒绝该 QQ 已在线（`ACCOUNT_ALREADY_ONLINE`）或另一任务正在登录（`ACCOUNT_LOGIN_IN_PROGRESS`）的情况；同 QQ 的离线、失败和历史实例不会阻止新扫码登录，也不会自动被删除、接管或重置。注册表允许同 QQ 的多个历史记录，按 QQ 调用时优先定位唯一在线实例；若均离线且有多个候选，则仍需明确选择实例。迁移导入的防重复规则保持不变。

实例 DTO 的 `packetDebug` 是已保存的账号开关，`packetDebugStatus` 包含 `enabled`、`recording`、`error`、`directory`、`packets`、`bytes`、`pendingPackets`、`failedPackets`（计数为本进程当前 Recorder 生命周期内的值；尚未载入账号时为 0）。开启后记录该账号所有 QQ SSO 主连接原始帧，包括登录、重连、心跳、请求、应答与推送；能解码的响应同时记录完整 body 和 SSO 头字段。Sign / 媒体 HTTP、OneBot 流量不在此范围。数据写入该实例私有目录下 `packet-debug/` 的 JSONL 分卷，不在 DTO、SSE 或普通日志中返回 payload。

JSONL 每条含 `schemaVersion:1`、`timeMicros`（Unix 微秒）、`accountId`、`connectionId`、`generation`、`peer`、`direction`（`send` / `receive`）、`size`、`expectedSize`、`complete`、`error`、`command`、`sequence`、完整 `frameHex`，以及可解码响应的 `decoded`（含完整 `bodyHex`、`reserveHex`、`sessionIdHex`、`errorMessageHex`、`errorTrailerHex`）。`send` 仅证明字节被本机 TCP 写入接口接受；`complete:false` 保留部分收发的真实字节，不把中断发送标记为成功。每卷约 64 MiB、单条不拆分，不自动删除旧卷。磁盘或有界写入队列异常会设置 `error`、停止记录并累计 `failedPackets`，不关闭 QQ 连接；排除故障后 PATCH `{"packetDebug":true}` 可重试。开关在服务重启后保留；导入迁移账号默认关闭。

账号当前固定使用 Linux profile；不接受 macOS profile。自定义设备名为 1–64 个 ASCII 字母、数字、下划线或短横线，首次登录绑定后不可编辑。

`/debug/activity` 依次发送 `ready` 及 `{kind:"event",uin,event}` / `{kind:"action",uin,action,params,response,ms}`。调用内容沿用 OneBot 现有公开字段和脱敏规则。服务端广播队列最多 128 帧，订阅者落后时发送 `{kind:"dropped",count}`；该接口不回放断线历史。每帧发送前及空闲每 2 秒复核会话，登出或过期会关闭流。前端最多保留 300 行，暂停会断开订阅，继续时只收新活动，导出当前筛选结果。

消息构建器的文件上传通过所选实例的 `upload_file_stream` action 分片完成（256 KiB/片），完成帧确认后才把文件引用填回消息段。上传不会发送消息，失败和取消不自动重试；URL、服务器路径仍由 OneBot 的文件来源规则处理。

下文描述 `/events` 管理诊断流。其 SSE 业务帧为 `{streamId,sequence,time,kind,instanceId,data}`，`id` 为 `{streamId}:{sequence}`。同一服务实例内，所有管理事件共享递增序号；服务重启会生成新的 streamId。非空 `Last-Event-ID` 优先于 URL 游标（浏览器自动重连时 URL 不会更新），非法游标返回 400。

该接口只提供实时流，明确声明 `replay: "none"`，不从内存历史回放事件。首次 `after=0` 且无 streamId 时发送 `stream_ready/STREAM_STARTED`，以原子订阅时的 `baseline` 建立起点，不把连接前历史算作丢失。同实例游标恰好续上时为 `STREAM_RESUMED`；断线期间确有新事件时为 `stream_gap/EVENT_REPLAY_UNAVAILABLE`，给出 `from/to/missed`。旧式纯数字游标不能确定所属实例，仅提示不支持回放、遗漏范围未知。不同实例返回 `stream_reset/EVENT_STREAM_RESTARTED`；同实例超前游标返回 `EVENT_CURSOR_AHEAD`。

每个订阅缓冲 128 条事件；慢客户端溢出时发送 `stream_gap/EVENT_BUFFER_OVERFLOW` 和精确丢失区间。所有控制帧均无 `sequence`、无 SSE `id`，不占用业务序号。前端将握手 `baseline` 与已接收业务游标分开保存，控制帧不参与业务去重；重连使用二者较大值和 streamId。重启时清除旧实例的事件和日志，并使旧快照请求失效。

运行时 `message` 在管理 SSE 中转换为 `qq_log`，与 `/logs` 使用同一转换及 `streamId/eventId` 身份；同内容的两条消息不会被误合并。快照仅补充当前内存日志，不恢复全部历史事件，也不清除丢失提示。`--log-messages false` 的正文隐藏策略继续生效。流连接、会话检查和快照等读取请求不向自身诊断流发布事件，避免重连人为制造缺口；HTTP tracing 仍保留。管理页访问和静态文件请求不会生成 QQ 日志。

登录态预览最多保留 64 项，10 分钟失效；管理员退出或会话过期会清理预览与密码缓冲，成功导入后移除预览。导出无需临时明文文件；密码和票据不写入浏览器存储或审计。活跃 QQ 内容仅向认证管理员及配置了独立凭据的 OneBot 应用提供。

## 网页 OneBot 配置契约

默认节点使用独立的 `/onebot/defaults` 接口和 `onebot-defaults.json` 私有文件。文件不存在时返回 `{revision:0,connections:[]}`。GET 中各节点沿用连接 DTO，`instanceId:"defaults"`、`status:null`，不回显凭据。PUT 每个节点包含唯一 UUID `id`、`instanceId:"defaults"` 及连接输入字段；整体 `revision` 必须匹配。`accessToken` / `httpSecret` 省略保留原值，空字符串清空；不要把 GET 的 `status`、`hasAccessToken` 等只读字段放入 PUT。保存不创建运行连接、不修改已有账号，空数组可清空模板。

新建、导入或首次初始化账号时，将模板复制为新的账号级连接 ID；监听端口从模板值向上跳过已配置的监听端口。账号已存在 `onebot.json` 或中央账号级节点时不会再继承，空账号配置也代表已初始化。账号创建的继承失败会回滚；重启恢复、删除最后节点及修改模板不会覆盖已有账号配置。原 `instanceId:"*"` 的全局反向 WS 契约保持不变。

写入字段：`name, instanceId, kind, enabled, host, port, url, accessToken?, httpSecret?, heartbeatSeconds, reconnectSeconds, requestTimeoutSeconds, reportSelfMessage`。更新必须带当前 `revision`，新建禁止传 revision；服务端生成 id。kind 为 `http_api | forward_ws | reverse_ws | http_post`，创建后不变。`instanceId` 为账号 UUID；仅 `reverse_ws` 可以使用 `"*"`，表示所有现有和未来账号。

全局反向 WS 的 POST 示例：

```json
{
  "name": "共享机器人应用",
  "instanceId": "*",
  "kind": "reverse_ws",
  "enabled": true,
  "url": "wss://bot.example/onebot",
  "accessToken": "optional-token"
}
```

全局配置允许在零账号时创建。启用、修改、停用和删除会应用到所有账号，但各账号只在真实上线后建立自己的连接；新建/导入账号自动继承配置，不自动启动 QQ。账号专属配置仍共存，删除账号只撤销该账号的连接。可在保持 kind 不变的情况下，将反向 WS 配置在账号 UUID 与 `"*"` 之间切换。

全局响应的 `status` 包含 `accounts`（逐账号状态）、`accountCount, onlineCount, connectedCount, waitingCount, errorCount, connections`。汇总 `connected` 表示至少一个账号已连接；`healthy` 仅在有在线账号且所有在线账号均已连接时为 true。`state` 可以为 `partial`，表示部分在线账号已连接。`/nodes` 返回逐账号状态而非全局汇总，`instanceId` 始终是具体账号 UUID；全局节点的 `id` 为 `global:{connectionId}:{instanceId}`，`connectionId` 指向原配置，避免多账号节点 ID 冲突。

`accessToken` / `httpSecret` 省略保留旧值，传空字符串请求清空。所有连接类型的 `accessToken` 均可选，不设最小或最大长度；填写时仅支持可见 ASCII 字符，不含空格。未设置 token 的 HTTP API / 正向 WS 不要求认证，反向 WS / HTTP 上报不发送 Authorization 头。响应只包含 `hasAccessToken`、`hasHttpSecret`，不会包含秘密原值；`status` 为对应节点真实运行状态。节点列表、保存、更新均返回同一安全 DTO。

`ONEBOT_REVISION_CONFLICT`、`ONEBOT_PORT_CONFLICT`、`ONEBOT_NAME_CONFLICT` 返回 409；未找到节点返回 404；请求格式错误返回 400，参数校验失败返回 422。全局配置使用其他 kind 时返回 `ONEBOT_GLOBAL_REVERSE_WS_ONLY`（422），包括未启用的配置。名称在同一账号或全局范围下唯一。OneBot 连接数量不设固定上限，连接配置文件也不设总大小上限，实际容量取决于机器资源。保存失败时回滚已尝试的账号配置和连接；未改变的连接不重启。离线保存不占用端口，上线后若启动失败，通过节点 error 状态报告；保存成功不等于连接成功。详情见 [网页配置说明](onebot-web-config.md)。
