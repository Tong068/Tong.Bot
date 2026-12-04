# OneBot v11 与 EventHub

本模块只使用 .NET 10 / ASP.NET Core 内置库。协议按 [OneBot 11 官方仓库](https://github.com/botuniverse/onebot-11) 的 HTTP、WebSocket、反向 WebSocket、HTTP POST、鉴权、消息段和元事件规范实现；当前功能是明确列出的子集，不声称完整覆盖标准全部动作。

## 主程序集成

网页配置多节点另外注册 `IOneBotConnectionStore`，再调用 `services.AddOneBotConnections()`；该扩展将 `OneBotConnectionManager` 注册为单例，并让 `IOneBotConnectionManager` 和 hosted service 指向同一个实例。管理层持久化 Save/Delete 后调用 `await manager.ApplyAsync(id, CancellationToken.None)`，避免请求断开后旧凭据继续工作。启动时自动加载 store 快照。兼容环境变量入口继续使用原 `AddOneBot()/MapOneBot()`，由主程序决定是否开启。

新节点 `http_api` / `forward_ws` 使用独立 Kestrel Host/Port，仅暴露该种传输的标准根路径，不暴露任意实例路由、管理 API 或静态页面；反向 WS/HTTP POST 每节点独立 worker。节点状态 ID 等于 config.Id。configured forward WS 的 `listening` 是**监听器状态，不代表有客户端连接成功**。Apply 串行门等待上限15秒；Kestrel启动、Stop、Dispose各最多5秒，worker关闭最多5秒且核实ExecuteTask完成；旧代不能确认关闭时不启动替代节点。保存错误端口或连接失败通过稳定错误码显示，不把配置成功说成连接成功。

节点 token 或绑定 InstanceId 更新会先取消并关闭旧 WS/监听器，再启新代；禁用释放端口，删除移除节点状态，不调用 QQ runtime 的 Start/Stop。各节点心跳直接发送给自己的连接，过滤全局 heartbeat，不重复写全局 EventHub；ReportSelfMessage=false 过滤 message_sent 及 user_id=self_id 的 message。HTTP POST AccessToken可空，有值发送 Authorization Bearer；HttpSecret仍只用于HMAC。已发出的 POST（包括新节点 enable）结果未知不重放。EventHub通过可选 IOneBotConnectionStore 读取动态 secret，长度不足16字符仍不做自由文本子串过滤。

集中 runner 增加 `await OneBotConnectionChecks.RunAsync();`，本机测试覆盖真实独立监听、token轮换关闭旧连接、账号重绑定隔离、端口释放/冲突、多个worker、POST Authorization/HMAC/未知结果不重放、self过滤、心跳不污染全局hub、动态secret，以及runtime忽略取消时Apply仍有界。

```csharp
using Tong.Bot.OneBot;

builder.Services.AddSingleton(clientSettings); // ClientSettings
builder.Services.AddSingleton<IRuntimeManager, RuntimeManager>();
builder.Services.AddOneBot();
var app = builder.Build();
app.UseWebSockets();
app.MapOneBot();
```

`OneBotEndpoints.AddOneBot(IServiceCollection)` 注册 `EventHub`、`IEventSink`（同一单例）、`ActionDispatcher`、`IActionDispatcher`、`OneBotNodeRegistry`、`OneBotTransportOptions`、`EventHubOptions` 以及 `OneBotTransportService` 后台服务。不要另行注册不同的 `IEventSink` 实例，否则 runtime 与管理 SSE 无法共用事件流。

可在 `AddOneBot()` 前注册自定义 `EventHubOptions` / `OneBotTransportOptions` 实例。`OneBotEndpoints.MapOneBot(IEndpointRouteBuilder)` 返回原 route builder。主程序集成独立的管理鉴权、CSRF 和 SSE 会话续检；本模块不读取管理 cookie。

## EventHub / 管理 SSE

```csharp
HubSubscription<QqLog> SubscribeQq(long? afterSequence = null, string? instanceId = null);
HubSubscription<DiagnosticEvent> SubscribeDiagnostics(long? afterSequence = null, string? instanceId = null);
HubSubscription<JsonObject> SubscribeOneBot(long? afterSequence = null, string? instanceId = null);

IReadOnlyList<HubItem<QqLog>> SnapshotQq(string? instanceId = null, int limit = 100);
IReadOnlyList<HubItem<DiagnosticEvent>> SnapshotDiagnostics(string? instanceId = null, int limit = 100);
IReadOnlyList<HubItem<JsonObject>> SnapshotOneBot(string? instanceId = null, int limit = 100);
HubStatistics GetStatistics();
```

`HubItem<T>` 包含 `Sequence / Time / InstanceId / Data`。`HubSubscription<T>` 包含 `ChannelReader<HubItem<T>> Reader`、`DroppedCount`、`Exception? Error`、`CancellationToken Disconnected`，实现 `IDisposable` 和 `IAsyncDisposable`。每个订阅单独消费，禁止多个 HTTP 请求共享同一订阅。

三个通道各自拥有递增序列。管理 `/events` 只订阅 diagnostics，并把 `item.Data` 序列化为 `{sequence,time,kind,instanceId,data}`，把该序列写入 SSE `id`。`Qq()` 同时写独立 QQ 日志和 `Publish("qq_log", ...)`；`OneBot()` 同时写独立业务事件和 `Publish("onebot", ...)`；所以管理 UI 只有一个全局游标。每次 API 调用（含参数拒绝、成功、失败和未知动作）会产生 `kind=activity`，data 只有 action、retcode、duration/duration_ms（毫秒）；未知动作名称归一成 `unsupported`，不记录参数、echo、消息内容或凭据。

`afterSequence=null` 表示只接收订阅之后的事件；提供游标则在同一锁内完成历史回放与实时订阅，避免先快照后订阅的竞争窗口。快照和订阅中的可变 JSON 都是独立副本。快照按升序返回最近 `limit` 条。重订阅游标限当前进程当前通道，重启后应丢弃旧游标。

默认每通道历史 **512 条 / 4 MiB**、每订阅队列 **512 条 / 1 MiB**，每通道全部订阅队列合计 **16 MiB**，单个事件封装最多 **1 MiB**，每通道最多 **256 个订阅**。字节预算以序列化 UTF-8 大小计算，同时受条数、深度32、节点数8192限制，并非 CLR 堆占用的精确数值。队列共享私有快照，读取时才复制 JSON，读出/丢弃/断开/Dispose 均释放预算。日志**默认不持久化**：保留至重启，或条数/字节预算触发淘汰。配置为 `MaxEventBytes / HistoryByteCapacity / SubscriberByteCapacity / TotalSubscriberByteCapacity`。统计额外提供 `RetainedBytes / QueuedBytes / Rejected`，订阅提供 `QueuedBytes`。

QQ/OneBot 属于不可静默丢弃的业务流。队列满时立即移除该订阅，以 `HubGapException("slow_consumer")` 完成 reader，并取消 `Disconnected`；客户端收到错误后需重新订阅。历史不再覆盖游标时返回带 `history_gap` 的已断开订阅。负数/未来游标返回 `invalid_cursor`。超出订阅数量直接抛 `subscriber_limit`。过滤实例时历史缺口按全通道保守判断，不保证被淘汰的每条都属于目标实例。

Diagnostics 允许丢弃最旧队列项，`DroppedCount` 与通道 `Dropped` 累计丢失数；重订阅越过历史也计数。`Evicted` 记录历史淘汰，`SlowConsumerDisconnects` 记录业务订阅因队列满断开，`Published / Retained / Subscribers / OldestSequence / LatestSequence` 提供管理统计。Dropped 是订阅投递缺口累计值，多个订阅或重复恢复可能分别计数，不是去重事件总数。

管理 SSE 必须把请求取消、session 撤销、`subscription.Disconnected` 链接到读取和响应写入 token；每次续检验证当前 session，logout 应立即取消该 session 的撤销 token。诊断流可丢弃，因此管理层应把 `DroppedCount` 变化通知前端，并支持快照恢复。该鉴权逻辑由主程序集成，不在 OneBot 层实现。

## 动作与 runtime 契约

`ActionDispatcher(IRuntimeManager, IEventSink) : IActionDispatcher` 支持：

| 动作 | 必需参数 | 可选参数 | runtime 返回 data |
| --- | --- | --- | --- |
| get_login_info | 无 | 无 | user_id、nickname |
| get_status | 无 | 无 | online、good |
| get_version_info | 无 | 无 | app_name、app_version、protocol_version |
| get_friend_list | 无 | 无 | 好友对象数组 |
| get_group_list | 无 | 无 | 群对象数组 |
| get_group_info | group_id | no_cache | 群对象 |
| get_group_member_list | group_id | 无 | 群成员对象数组 |
| get_group_member_info | group_id、user_id | no_cache | 群成员对象 |
| send_private_msg | user_id、message | auto_escape | message_id:int32 |
| send_group_msg | group_id、message | auto_escape | message_id:int32 |
| send_msg | message、唯一目标 ID | message_type、auto_escape | message_id:int32 |

全部动作调用 `IRuntimeManager.InvokeAsync(instanceId, 原action名, normalizedParameters, ct)`，不伪造登录、好友、群、版本或发送结果。runtime 未实现应抛 `NotSupportedException` / `NotImplementedException` / `ClientFault("...unsupported...", 501)`，dispatcher 返回 `status=failed, retcode=1404, message=unsupported`。未知动作同样返回 1404；不支持 `_async` / `_rate_limited` 后缀。

ID 接受十进制正 int64 数字或数字字符串，不接受小数、指数形式字符串、空值、空白、加号、溢出。布尔接受 JSON 布尔、0/1、`true/false/yes/no`。参数键区分大小写，未知键、重复键、冲突目标都拒绝；`send_msg` 不能同时填 user_id 和 group_id。no_cache 会明确传给 runtime。

消息可为 CQ 字符串、单个段对象、段数组。`auto_escape=true` 只接受字符串，原样变为 text 段；false 时解析 CQ。dispatcher 消化并移除 auto_escape，再传已验证的段数组给 runtime，避免二次解析。支持 `&amp; / &#91; / &#93;` 转义，CQ 参数额外支持 `&#44;`，只解码一次。

| 段 | data 唯一允许字段 | 约束 |
| --- | --- | --- |
| text | text | 1..65536 字符 |
| at | qq | 正 int64 或 all，标准化成字符串 |
| face | id | 0..65535，标准化成字符串 |
| image | file | 仅 base64://；规范 Base64，无空白；解码后≤512 KiB；PNG/JPEG/GIF/WEBP 文件标识检查 |
| reply | id | 有符号 int32 或十进制字符串，标准化成字符串 |

image 的 URL、文件路径、额外字段、其它格式均明确拒绝，不下载远程资源。文件标识检查不等同于完整像素解码；实际上传/图片处理由 runtime 完成。reply 的索引存在性和实例隔离由 runtime 验证，必须真实引用本次运行已知消息。CQ 也支持 `[CQ:image,file=base64://...]` 和 `[CQ:reply,id=...]`。消息最多100段，文本合计最多32KiB UTF-8，编码 JSON 最多900Ki字符，HTTP/WS 请求整体最多1MiB；不支持的段会整条拒绝，绝不发送剩余部分。

## 收尾审计补充

短凭据防误判：长度不足16字符的配置秘密不参与自由文本子串替换或业务事件拒绝，依赖敏感字段和显式凭据标记（如 `sign_token=Tong`）处理。`SignToken="Tong"` 下普通 Tong 消息、实例标识和 QQ 日志保持原文；长配置秘密仍进行已知值匹配。该行为有独立回归测试。

QQ/diagnostic 在入口递归脱敏凭据字段（包括持久化票据名称）、配置中的 SignToken/OneBotToken/HttpEventSecret、常见 Bearer/token/password 文本和内嵌 Base64；日志字符串长度有上限，C0/C1/DEL 和 Unicode format 控制字符转为可见转义。任意自由文本中的未知秘密不保证都能识别，因此调用方仍不得写原始协议包或秘密。OneBot 业务事件保持原文；若含已知配置秘密或敏感字段则整条拒绝，相关业务订阅错误断开，计 Rejected/缺口并发布 diagnostic，避免静默改写协议。请求 echo 与此日志通道隔离，所有类型（包括未知动作响应中的秘密样式字符串、控制字符、null）按原值返回。token 配置/请求限制为1..4096个可见 ASCII，无空白或控制字符，节点 DTO 的实例标识也脱敏。

2026-12-04 只读核对 runtime 后，dispatcher 已对齐100段、32KiB文本、face≤65535。runtime 当时仍有两个需其负责人处理的差异：reply 使用正数 Number 解析器而非 signed int32；image 的完整 Base64 字符串上限699060少算1（512KiB合法完整长度699061）。未改动 runtime；get_msg/delete_msg 当时也使用正数解析器，但未加入本模块初始动作目录。

独立项目位于 `C:\Users\Administrator\AppData\Local\Temp\TongBot-OneBot-compile\OneBotCompile.csproj`，只链接 Domain/Contracts.cs、OneBot/**/*.cs、OneBotChecks.cs，Probe.cs 仅调用 OneBotChecks.RunAsync；不依赖 runtime 或第三方库。原始验证命令：

```powershell
& 'F:\备份\Tong.sign\.private\dotnet\dotnet.exe' build 'C:\Users\Administrator\AppData\Local\Temp\TongBot-OneBot-compile\OneBotCompile.csproj' --no-restore --nologo
& 'F:\备份\Tong.sign\.private\dotnet\dotnet.exe' run --project 'C:\Users\Administrator\AppData\Local\Temp\TongBot-OneBot-compile\OneBotCompile.csproj' --no-launch-profile
& 'F:\备份\Tong.sign\.private\dotnet\dotnet.exe' build 'F:\备份\Tong.Bot\src\Tong.Bot\Tong.Bot.csproj' --no-restore --nologo
```

检查覆盖按字节溢出/历史淘汰/全通道预算/读取和Dispose释放、敏感字段与已知秘密拒绝、日志控制字符、业务原文不改写、缺口游标、signed int32规范化、精确512KiB图片接受及URL/path拒绝、原样echo和真实本机HTTP/正反向WS/HMAC。整项目编译不能证明真实QQ发送/图片解码/消息索引端到端正确；由父级完成最终总测。

Catalog 逐项给出中文说明、参数类型/必需性、示例参数和成功返回样例。发送动作的 `parameters.message.messageSegments` 提供五种段定义。发送示例用 `<填写QQ号>` / `<填写群号>` 作为无效占位符，UI 必须要求用户输入并显式执行，不应自动运行示例。

结果封装为 `{status,retcode,data,echo}`，失败增加稳定 message/wording。echo 任意 JSON 深拷贝原样回传，不做字符串转换。参数错误 1400；unsupported/实例不存在 1404；runtime 错误 1500；超时/取消 1504。发送成功必须拿到真实 int32 message_id；缺回执返回 `invalid_runtime_result_outcome_unknown`。默认 30 秒 action 超时，通过 `ActionDispatcher.ActionTimeout` 初始化属性可调整；runtime 即使忽略取消，调用者也有超时界限。超时、取消或未知异常发生于已调用 runtime 的发送操作后，必须说明 `outcome_unknown`，不声称未发送，不自动重试。

## HTTP 与正向 WebSocket

实例路径：`GET/POST /onebot/{instanceId}/{action}`。配置 `ClientSettings.OneBotInstanceId` 后同时启用 `GET/POST /{action}`。HTTP 接受 query、urlencoded form、JSON 对象；query 与 body 同名参数明确拒绝，重复 JSON 属性（含嵌套）拒绝。HTTP 的 echo 作为传输保留字段剥离，不传给 runtime。

正向 WS：`/onebot/{instanceId}/api`、`/onebot/{instanceId}/event`、`/onebot/{instanceId}`、`/onebot/{instanceId}/universal`。根实例绑定后也支持标准 `/api`、`/event`、`/` 和别名 `/universal`。API 连接只收发动作，Event 连接只推事件并按标准忽略响应，Universal 同时支持两者。WS 接受文本 JSON `{action,params?,echo?}`；支持分片，拒绝二进制、超限数据、无效 JSON，发送操作串行化。慢消费者以 policy violation 关闭连接并记录错误。

鉴权只使用独立 `OneBotToken`。支持 `Authorization: Bearer ...` 或标准 `access_token` query；同时提供时必须一致。缺 token 请求返回 401，错误 token 返回 403。管理 cookie 无效。出于本应用的配置策略，未配置非空 OneBotToken 时 HTTP/正向 WS 返回 503，节点显示 disabled/token_required；不启用匿名 API。这个默认策略比标准允许空 token 的方式严格。

HTTP 内容类型不支持返回 406、格式/参数错误返回 400、未知动作返回 404；操作失败/超时返回 HTTP 200 和失败 envelope。请求过大返回 413。WS 调用用相应 retcode，echo 原样保留。所有 HTTP 响应 no-store。

## 反向 WS、HTTP 上报与节点

`ClientSettings.ReverseWebSocketUrl` 只建立 Universal 连接，需要绑定 OneBotInstanceId 和非空 OneBotToken。请求包含 `Authorization: Bearer ...`、`X-Self-ID`、`X-Client-Role: Universal`。断线默认每 3 秒重连，单次连接期限 15 秒。恢复时从上次本地写成功序列回放有界历史；历史缺口明确计入节点 Lost/Failures 和 diagnostic，然后从当前序列重新连接。WS 没有业务 ACK，因此不能保证 exactly-once，网络中断时接收方应自行去重。

`ClientSettings.HttpEventUrl` 向配置地址 POST 原始事件 JSON；需要绑定实例，`X-Self-ID` 与事件一致。若配置 `HttpEventSecret`，`X-Signature` 为 `sha1=` 加**实际发送正文 UTF-8 字节的 HMAC-SHA1 小写十六进制**。secret 按官方标准保持可选：**未配置时无签名**。公网接收方应配置 secret 并校验签名；本模块不会把 OneBotToken 当作 POST secret。

仅连接显式配置的出站 URL，接受 HTTP(S)/WS(S) 对应 scheme，拒绝 URL 用户信息和 fragment。禁止自动重定向、系统代理和 cookie；不探测其它站点。上报超时或非 2xx 记为失败/结果未知，不自动重发可能已经处理的 POST；未消费事件仍尝试有界历史恢复。HTTP POST 快速操作当前**不支持**，非空对象整体拒绝并产生 `onebot.quick_operation.error` / 1404 和节点错误，不静默忽略回复或部分执行管理操作。WS/HTTP 事件分发独立，当前不保证“先完成 HTTP POST 快速操作再推 WS”的完整标准顺序。

连接成功在事件型 WS 上发送 lifecycle/connect；HTTP 上报启动发送 enable、停止尽力发送 disable，禁用事件关闭期限 2 秒。后台每 15 秒为实例产生 heartbeat，interval 使用毫秒，status 来自 runtime 的 get_status；查询失败时 online=null/good=false。API-only WS 不发送事件。

`OneBotNodeRegistry.Snapshot()` 返回 `IReadOnlyList<OneBotNodeStatus>`，字段为 Id、Transport、InstanceId、State、UpdatedAt、Error、Sent、Failures、Lost。含 HTTP API/正向 WS 的 listening/disabled 状态、正向连接状态、reverse_ws 和 http_post 的状态，最多保存 256 条节点记录。DTO 不包含 URL、token、secret 或原始异常消息，可直接用于管理只读 `/nodes`。URL 未配置显示 disabled，配置错误显示 error；发送数指本地成功交付到传输层，不等同于远端业务确认。

## 验证

集中 runner 调用 `await Tong.Bot.Tests.OneBotChecks.RunAsync();`，无需测试框架或第三方包。检查真实 runtime 接口调用路径（测试使用可控 runtime）、严格参数与段拒绝、echo、发送超时未知状态、activity 脱敏、catalog、并发序列、历史回放/缺口、业务溢出断开、diagnostic 丢失计数，并在本机启动真实 Kestrel 检查 GET/form/JSON/鉴权/正向 WS/反向 WS/HTTP POST/生命周期/heartbeat/HMAC 标准向量/禁止重定向/缺 token 拒绝连接。

这些测试不登录 QQ、不连接真实配置服务、不声称验证过实际 QQ 发送。实际 QQ 能力与 reply 的索引解析应由 runtime 集成测试验证。

官方核对来源：[HTTP](https://github.com/botuniverse/onebot-11/blob/master/communication/http.md)、[正向 WS](https://github.com/botuniverse/onebot-11/blob/master/communication/ws.md)、[反向 WS](https://github.com/botuniverse/onebot-11/blob/master/communication/ws-reverse.md)、[HTTP POST/HMAC](https://github.com/botuniverse/onebot-11/blob/master/communication/http-post.md)、[鉴权](https://github.com/botuniverse/onebot-11/blob/master/communication/authorization.md)、[API](https://github.com/botuniverse/onebot-11/blob/master/api/public.md)、[消息段](https://github.com/botuniverse/onebot-11/blob/master/message/segment.md)、[元事件](https://github.com/botuniverse/onebot-11/blob/master/event/meta.md)。
