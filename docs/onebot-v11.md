# Tong.Bot OneBot v11

OneBot 由 Rust `crates/server/src/onebot.rs`、`onebot/` 和 `onebot_net.rs` 实现。管理台调试、HTTP API 和 WebSocket 共用同一动作注册表与账号运行时。

## 能力与合同

- [动作支持矩阵](ONEBOT11_MATRIX.md)：逐项动作、参数、实现位置和边界。
- [协议与执行说明](ONEBOT11.md)：SSO、消息、分页、结果语义和验证记录。
- [迁入与实现证据](tong-api-support.md)：来源、增量实现及验收范围。
- [运行时目录快照](onebot-runtime-catalog.json)：规范动作、别名、参数和返回 schema；在线实例以 `GET /admin/api/catalog` 为准。

`docs/onebot-actions.json` 和 `docs/onebot-local-extensions.json` 在编译时合并到服务中，构建与 Docker 镜像都需要这两个文件。未知动作、无效参数和缺少运行条件返回明确失败。支持声明按有效合同判断，不表示每种账号权限和网络条件都能成功。

目录包含 38 个官方公开标准动作和第三方扩展；名称已注册不等于标准全部符合，不能将本地合同的“已实现”计数当作认证结果。

## 连接与鉴权

在管理台为账号配置 HTTP API、正向 WebSocket、反向 WebSocket 或 HTTP 事件上报。每条连接拥有独立凭据、监听/目标地址和启用状态，保存后应用，重启后恢复。管理端口提供 `/admin/api`，外部 OneBot 使用所配置连接的地址与端口。

管理会话使用 Cookie、Origin 和 CSRF 校验；OneBot 连接使用自己的 Access Token，HTTP 事件上报可配置 HMAC Secret。管理 Cookie 不替代 OneBot token，签名服务凭据也不作为 OneBot token。

动作调用使用 `{action,params,echo}`；结果及 `echo` 由共享分发器返回。对已经开始的业务请求，失败或超时可能意味着结果未知；调用方应按返回字段判断，不能自动重发消息、审批或其他写操作。完整配置步骤见 [网页配置](onebot-web-config.md)。

正向 WS 支持标准 `/api`、`/api/`（仅动作）、`/event`、`/event/`（仅事件）与 `/`（通用）；`/ws`、`/universal` 为通用兼容入口。HTTP 与 WS 的凭据由对应监听器固定选择，不依据客户端路径或伪造请求头切换。

各 HTTP POST / WS 连接独立投递，不承诺“等待 HTTP POST 快速操作完成后才发 WS”的跨连接顺序；这是与官方文档描述的已知差异，慢接收端不会阻塞其他连接。

## 消息兼容

普通私聊消息中的 `at` 段会转换为普通文字 `@QQ号 `（`qq=all` 为 `@全体成员 `），保留相邻消息段的内容和顺序，不解析群成员 UID，也不发送群聊专用的提醒元数据。`auto_escape=false` 时，CQ 字符串和结构化消息段行为一致；群聊 `at` 不受影响。

合并转发参数支持 `news:false`，与省略 `news` 一样自动生成预览。显式 `news:[]` 仍表示空预览，自定义 `[{"text":"预览文字"}]` 保留；其他非法类型仍返回参数错误。

## 音乐卡片

音乐卡片：支持 `music` 消息段，包括平台歌曲 ID（如 `{"type":"music","data":{"type":"163","id":"185"}}`）以及自定义音卡（`type: "custom"`，必填 `url`、`audio`、`title`，可选 `image`、`content`）。也兼容带平台名、无 ID 的自定义数据；有 ID 时优先按平台歌曲处理。`content` 映射为音卡 API 的 `singer`。群聊、私聊、临时会话、混合文件消息和合并转发节点共用转换流程，CQ 字符串同样支持。

在管理台“系统设置 → 音乐卡片”设置全局音卡 API，留空使用 `https://api-arksign.9e.nz:442/music_card/card?key=snowluma-wing-tong`。可填写完整 HTTP(S) 路径和 query；保存立即生效，所有账号共用，配置写入私有目录的 `music.json` 并在重启后恢复。该配置独立于 Tong.sign 登录签名服务。

发送时向音卡 API POST JSON，再将返回的原始 UTF-8 JSON 卡片按现有 LightApp 协议压缩编码。单次请求超时 15 秒，卡片上限 64 KiB。HTTP 错误、错误响应对象或畸形卡片会返回 `MUSIC_SIGN_*` 和 `delivery: "not-sent"`，不自动重试或回退未签名卡片；混合消息中已完成的发送仍由 `completed_message_ids` / `batch_delivery` 表示。自动化测试验证参数、HTTP、配置及编码，实际 QQ 展示和播放需要真实客户端验证。

## 事件

群聊和私聊消息可带顶层扩展字段 `sub_appid`（正整数）。它来自该条消息发送端的 QQ 客户端标识，可通过 `get_msg` 回读。推送或历史消息没有提供有效标识时字段缺省，不能据此推断其他消息的客户端版本。

消息、通知、请求和元事件都由当前账号连接产生，按各连接配置的 `event_types` 过滤后投递。字段以 OneBot 11 为准，附加字段是本实现的可选扩展。

| 事件 | 关键字段 | 说明 |
| --- | --- | --- |
| `message`（群） | `time`、`self_id`、`post_type`、`message_type`、`sub_type`、`message_id`、`user_id`、`group_id`、`anonymous`、`message`、`raw_message`、`font`、`sender{user_id,nickname,card,role}` | `sender.role` 为 `owner` / `admin` / `member`；`card` 是群名片，`nickname` 是 QQ 昵称。扩展字段：`message_seq`、`message_random`、`client_sequence`、`nt_sequence`、`qq_message_id`、`completeText`、`unsupportedFields` |
| `message`（私聊） | 同上，`sub_type` 为 `friend` 或 `group`，另有 `target_id` | `sender` 只有 `user_id` 与 `nickname` |
| `message_sent` | `sender` 与消息事件同形 | 扩展事件；普通发送与文件发送都带 `sender` |
| `notice` | `group_increase`(approve/invite)、`group_decrease`(leave/kick/kick_me)、`group_admin`(set/unset)、`group_recall`、`friend_recall`、群 `notify/poke` | 操作者未知时 `operator_id=0` 并标 `operator_id_available=false`；撤回未索引时 `message_id=0` 并标 `message_id_available=false` |
| 扩展通知 | 私聊 `notify/poke`（`peer_id`）、`group_msg_emoji_like` | 不属于官方 V11 标准通知 |
| `request` | `friend`、`group`(add/invite) | `flag` 可用于申请处理；好友附言保留推送值，群申请 `comment` 暂为空 |
| `meta_event` | HTTP POST：`lifecycle/enable`、`disable`；正/反向 WS：`lifecycle/connect`；两者都有 `heartbeat` | `status` 与 `get_status` 同源，`interval` 为毫秒 |

群聊和私聊的戳一戳均投递 `post_type="notice"`、`notice_type="notify"`、`sub_type="poke"`。`user_id` 是发起者，`target_id` 是被戳者。群聊带 `group_id`，私聊带会话对端 `peer_id`，即使自己戳自己也保留该对端。`action`、`action_img_url`、`suffix` 分别表示动作、动作图片地址和后缀，缺省为空字符串。原有 `raw_info` 仍包含动作和后缀。重复推送只投递一次，同一对用户连续戳可分别投递。仅当本账号发起且推送提供完整撤回信息时，事件才带 `poke_id` 和 `recall_mode`。

`sender.role`、`sender.nickname` 与 `sender.card` 并不都在推送里：群消息推送只带群名片，昵称和成员身份取自所属账号的群成员名单。默认优先复用有效缓存（最长 60 秒）；首次消息、缓存过期、重连或名单失效时，会读取真实名单，在补全 `sender.role` 后入库投递。可在账号配置中关闭“群消息 sender 优先使用缓存”，关闭后每次补全都请求新名单。

- 管理员升降、成员进出通知使对应群的成员名单、群详情及账号群列表失效，其他群的成员名单继续有效。通知队列溢出、无法定位群的名单变更或可能修改名单的请求仍保守地使全部缓存失效。变更前发起的旧查询不能写回失效名单。
- 名单中找不到发言人时，等待 200 毫秒后再查一次，避免入群与名单同步的时间差。启用缓存时，同一份名单上的发送者补查有 5 秒冷却，名单失效后重置，不影响显式 `no_cache` 查询。已确认是 `member` 的用户不会因权限不足而重查或被提升权限。
- 同群并发读取合并；成员名单请求短暂超时、队列满或分页出现重复成员时，在原请求时限内最多重试一次。群消息补全整体最多等待 20 秒，期间 QQ 心跳、消息 ACK 和控制推送继续处理。最终无法确认身份时保留消息并记录警告，`role` 缺省，不沿用旧权限，`card` 保留推送值，`nickname` 回退为该群名片。

当前不产生的标准事件：`group_upload`（群文件上传）、`group_ban`（群禁言）、`friend_add`、`notify/honor`、`notify/lucky_king`。这些通知尚缺 QQ 推送解码，未实现前不伪造。目标 UID 无法解析为数字 QQ 时不产生对应通知/请求；操作者未知不再丢弃已识别目标的事件。匿名群消息未解码，`anonymous` 为 `null`。

### QQ 掉线如何感知

官方 OneBot V11 **没有单独的 QQ 掉线 notice**。应用应观察 `meta_event_type="heartbeat"` 中的 `status.online`，或调用 `get_status`。`enable/disable` 表示 OneBot 连接启停，不代表 QQ 上下线；WS 的 `connect` 仅表示 WebSocket 建连成功。

连接第一次启动仍等待实例确认登录，避免扫码前用未知身份拨号。启动后 QQ 掉线、停止或重连不关闭已启用连接；心跳持续报告 `online=false`，状态变化额外触发心跳（事件唤醒，1 秒轮询兜底）。接收端缓慢或网络不可达时不能保证立即送达；WS 自身断开时应用也应判定失联。配置停用/删除/轮换、账号删除/迁移/身份更换及服务关闭才撤销连接。进程重启后仍等待确认登录，不假定历史账号在线、不重放历史事件。元事件遵循 `event_types` 过滤。

### HTTP POST 快速操作

成功的 2xx 响应可返回 JSON 对象，`Content-Type` 不强制。消息支持 `reply/auto_escape/at_sender/delete/kick/ban/ban_duration`；请求支持显式 `approve` 及对应 `remark/reason`。204、空响应、空对象不操作；非 2xx、非法 JSON 或非对象不执行。响应体最多 12 MiB；操作复用 `.handle_quick_operation` 身份校验和部分失败语义，失败不重放事件。HTTP `disable` 停用时尝试一次，最多额外等待 2 秒，强杀进程无法保证投递。

### 标准 API 补充与限制

- 群荣誉接受 `all/talkative/performer/legend/strong_newbie/emotion`，仍取决于真实 Web 会话及权限。
- 成员输出补齐 `sex/age/area/unfriendly/card_changeable/title_expire_time`。未知字段使用兼容默认值并以扩展 `unknown_fields` 标记，不持久化为真实资料；单成员补充信息优先。
- 成员 API 和已解析的群消息发送者额外提供 `is_owner` / `is_admin`，仅由真实 `role` 派生；群主同时具有管理员权限，角色未知时不伪造标志。上层框架仍需把成员 API 和消息中的角色正确写入自己的成员缓存。
- 群详情兼容数字群主 QQ 与 `owner_uid`，优先使用已有真实身份或成员名单，必要时进行有界 UID 查询补出 `owner_id`。补充查询失败时保留群资料，并返回 `owner_id_available=false` 和 `owner_error`，不使用假群主账号。
- 群人数上限优先采用 NT 群列表，旧群详情作为回退；`max_member_count_source` 和 `max_member_count_available` 标明来源及可用性。真实接口若报告现有人数超过上限，会保留原值并标记 `member_count_exceeds_max`，不猜测 1000/2000 等容量。群详情另提供头像 URL、群备注别名以及服务端实际返回的全群/本人禁言时间戳。
- `set_restart.delay` 为毫秒（0–60000），立即返回 `status=async, retcode=1`，保留 `echo`。
- `set_group_leave.is_dismiss=true` 明确返回 `GROUP_DISMISS_UNSUPPORTED`；`false` 走普通退群，不忽略解散参数、不冒充成功。
- `get_image.file` / 未转换的 `get_record.file` 仍为资源 URL，而非标准本地路径；语音转换以 `converted_file` 上传句柄扩展返回。这三项动作标记为部分支持。媒体工具、旧匿名功能及部分发送段仍有限制，见矩阵。

## 本地验证

```powershell
cargo test --locked -p tong-server
pwsh -File scripts/start-test-deployments.ps1
```

隔离部署与 HTTP 检查流程见 [验证记录](validation.md)。默认自动测试不进行真实 QQ 登录或消息发送。

协议参考：[OneBot 11 官方规范](https://github.com/botuniverse/onebot-11)。
