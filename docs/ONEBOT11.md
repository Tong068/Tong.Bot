# Rust SSO 通道与 OneBot 11

> 官方 V11 符合性不同于下方历史本地合同验收。目录含标准及扩展，已注册不等于标准语义全部完成；最新掉线心跳、HTTP POST 元事件/快速操作及尚缺的解码见 [标准核对与边界](onebot-v11.md)。

## 当前验收结果（2026-12-05）

以重新取得的隔离 HTTP `/admin/api/catalog` 为准，并已与编译注册表逐项相等：**223 个规范动作、8 个别名、231 个可执行名称；223 项完整支持、0 项部分支持、0 项未支持**。本任务启动时的42项部分支持已逐项完成实现和验收；全目录保留37种非空 `reason`，描述运行条件、资源预算或用户明确接受的范围。完整支持按有效合同判断，不表示每个账号、权限和网络条件都能成功，也不表示全部动作做过真实QQ写测试。

逐项的原限制码、缺口、实现证据、验收条件和结论见 [42项验收清单](onebot-completion-worklist.json)；参数、返回字段、别名和失败语义以 [实际catalog导出](onebot-runtime-catalog.json) 及合并后的本地合同为准。本文下方折叠的旧阶段记录只代表当时状态，旧计数和“尚未实现”不覆盖当前结论。

保留并公开的范围：私聊合并转发每节点最多一个文件，不拆分或丢弃；临时会话普通媒体和普通合并转发已实现，文件及含文件转发明确拒绝且不改走好友。群成员缺真实来源的可选权限字段表示未知；回应汇总为已观察代码加显式 `emoji_ids`，仍返回 `summary_complete=false`。空间权限修改仅图文，其他富媒体在写入前拒绝。这些均有用户明确决定；普通评论带图、楼中楼文字及链接/位置收藏则是启动时已有合同范围。

新增实现与合成验收覆盖：文件/普通段有序发送及真实多回执，媒体批次预检和上传未知状态，引用/嵌套转发与来源身份，群Code/Uin、成员角色与真实扩展字段，双收件箱审批续取和一次性结果，历史/点赞/回应/空间分页中断、去重及停滞，快捷操作部分成功，SSO及PTT同步/作用域回调、匿名和机型旧接口回执，图文发布/评论/权限的本地HTTP对端，受限媒体续读，以及Tong.sign EasyLogin生命周期。完成结果在失败/超时/取消时保留；有副作用且结果未知的请求不自动重试。

| 最终检查 | 结果 |
| --- | --- |
| `cargo test --locked -p tong-server` | 156通过（146单元、10集成），1个授权实机探针默认忽略，0失败 |
| `cargo test --locked -p tong-runtime` | 44通过，0失败 |
| `cargo test --locked -p tong-core` | 93通过，0失败 |
| `npm run typecheck --prefix web` / `npm run build --prefix web` | 通过；构建未部署 |
| `npm test --prefix web` | 6文件、53通过；管理台显示完整状态、保留reason、别名、返回文字/schema和失败结果 |
| 隔离 HTTP catalog 导出 | 与编译注册表一致；相关HTTP集成5项通过 |
| `cargo fmt --check` | 与开工输出完全一致：仅 `core/src/sso.rs:43`、`server/src/lib.rs:505`、`server/tests/http.rs:131` 的既有格式差异 |
| 本次64个Rust文件逐文件 `rustfmt --check` | 63通过；`sso.rs`仅保留上述原有一行差异，无新增格式差异；未格式化无关文件 |
| `cargo build --locked --release -p tong-server` | 通过（3分23秒）；仅构建，未运行产物 |

真实QQ证据限定于用户授权：原账号登录、心跳、本人资料、群列表、最近联系人、资料点赞、群详情/成员、历史与get_msg、已有媒体元数据、指定回应代码、机型候选，以及空间列表和动态首/续页读取。媒体仅元数据成功，不宣称字节下载成功。PTT得到业务拒绝/回调超时，未宣称真实转写成功；旧探针出现的群身份或成员补充错误，新修复仅合成验证。按明确授权尝试过一次合成图片上传，回执解析失败且上传结果未知，没有自动重放；没有调用说说发布，创建说说0条、权限修改0次。没有执行消息发送、撤回、审批、好友/群设置、收藏或评论等其他真实业务写操作。

当前隔离探针保持同一代次登录，最终状态 `D2_AUTHENTICATED / online=true`；它早于最新代码，不能作为新补丁的实测证明。EasyLogin密钥交换与签名已实际走通，但QQ拒绝保存A1，之后在用户授权下同进程扫码成功；不能据此宣称免扫码恢复已在QQ成功。Tong.sign 源码未修改。后续已删除客户端的旧 `/v1` 签名适配，当前仅使用 Tong.sign。工作区继续使用原master/HEAD；不暂存、提交、新建分支/worktree、部署或启动生产Bot。所有此前无关改动保留。

Tong.Bot 生产后端为本目录 Rust `tong-server`，当前包版本 **0.3.1**。迁入来源标识 `all-actions-20261130-r2-12aec8b` 仅用于历史来源追溯，不是本轮部署或发布记录。Windows Rust 客户端持有 QQ 设备、票据、TCP、消息索引和订阅；Linux 仅提供本项目签名。固定目标 LinuxQQ 3.2.35-54395 x64，wrapper SHA-256 `dc5209e20002735e31a20c9cded0a807d1db4779277dec66c9221ea28a870328`。

当前有效合同由 [参考合同](onebot-actions.json) 与 [本地扩展](onebot-local-extensions.json) 合并；旧94项迁移记录仅用于来源追溯。实际注册状态、42项验收证据及最新测试结果以上述当前章节为准。

## send_packet / .send_packet

两个名称调用同一 Rust action：`cmd` 必填字符串，`data` 默认为空字符串，接受偶数长度大小写 hex，最多 1 MiB；`rsp` 默认为 true。成功时 rsp=true 返回小写 hex 正文（可以为空字符串），rsp=false 返回 null。**两种 rsp 都等待同一次请求的响应**；后者仅丢弃成功的响应正文，超时、SSO 拒绝仍返回失败。一般错误采用 OneBot 信封，保留 echo 的 JSON 类型。参数错误 1400，执行失败 100。

调试台、外部 HTTP/正反向 WS、名册、群/私聊发送与管理 action 共用 `runtime/business::Channel::dispatch`、当前账号连接及客户端 sequence 分配器。先分配实际 SSO sequence，再向外部签名 API 传递相同 sequence；密码学算法由外部签名服务维护。D2/TEA 封包、账号身份、命令+序号匹配、15 秒交换超时、取消、迟到响应及断线不重放均已验收。普通拒绝、参数错误与超时不无条件结束整个账号。

SnowLuma.native 的 136 条 send admission 命令已完整导入。该列表用于来源和兼容检查，不限制 raw 调用。签名策略另来自固定 wrapper 的 manager/provider 静态集合（167 条）：mode0 不自动签名；mode1 对所有普通命令签名；mode2 对集合精确成员签名。认证响应 reserve25 按实际接收顺序更新，迟到回包同样更新；未知 mode 显式失败。不能以业务 API 实现清单代替签名策略。`scripts/sso-commands.py --check` 检查 native 列表、签名表哈希；`--research --check` 从 ignored 静态证据重新提取。原项目命令来源清单 `sso-command-sources.json`（未随本仓库迁入）

登录、维护和 O3 安全回调保留专门生命周期；raw 对这些命令返回 `SSO_LIFECYCLE_COMMAND`。目前 mode1 的普通业务可签名，Register/D2/ACK 的既有维护路径没有补入 mode1 签名，若实际服务器持续要求该策略会显式 `SIGNATURE_REQUIRED`，不能宣称完整 mode1 生命周期。实际账号策略由登录后的服务端状态决定；实际隔离会话已通过认证心跳，最新代码路径仍分别验证。安全握手/报告使用各自 extra，普通签名用 QUA 与已认证 token；失败绝不降级为空签名或借用样本。

原始 hex 只返回主动调用方。调试广播只包含 `{redacted:true,bytes:N}`；不广播 cmd、data 或 echo，签名日志仅保留固定命令标签/other。真实原文、票据、签名和静态反编译均在 ignored `.private/sso-api-20261130/`。

## 业务能力与执行边界

| 能力 | 当前行为 |
|---|---|
| 消息与索引 | 群/好友/临时私聊文本、图片、语音、视频；文件独立发布和混合消息真实多回执。接收 legacy/NT 媒体、文件与闪传；own push/发送回执/历史回查共用稳定 ID。临时文件按用户接受范围拒绝；旧媒体需有效来源上下文，否则明确失败；bus102/104 文件已使用独立发布，可与普通段有序组合。 |
| 媒体资源 | 本地路径、HTTP(S)、base64、当前 owner 上传句柄；NT 下载地址刷新和内容校验。磁盘上传总1.5GiB、块1MiB，下载有背压、取消、截断/哈希检测。HTTP只有强ETag一致时自动续读，最多两次，严格核对206/Content-Range/总长/最终URL；未知长度以file_size_known=false标明。旧PTT和视频使用54395原生服务的独立Rust编码。独立 SILK helper 与随 Windows 包交付的 FFmpeg/ffprobe 提供8种音频输出及视频转换。 |
| 文件与相册 | 群/私聊文件 Highway71/95、完成确认与发布；相册图片、视频及封面上传。列表、评论、点赞、删除保留原始 cells，视频用真实 cover.lloc/batch 定位；分页预算后可带绑定游标继续。 |
| 合并转发 | 200节点、8层嵌套；文本、常规媒体和文件，群/私聊发送、读取与单条转发。上传资源与消息发送分别确认；部分旧资源缺来源上下文时显式失败。 |
| 历史与远端 get_msg | 群尾部可从服务查询；群窗口、私聊NT窗口/漫游有分页游标。远端 get_msg 使用群号+QQ sequence 或私聊对象+NT sequence，成功落当前 owner 索引，不广播为新消息。 |
| 资料与名册 | 230静默群合成回归、好友/分组/群成员分页与原子缓存。好友资料并发4，240秒预算；单群详情保留实际简介。UID/UIN校验、企点企业资料、成员QQ等级/UTC Q龄；参考中的固定占位权限字段没有伪造。 |
| 申请与管理 | 双收件箱、过滤箱分页、当前 owner 收到的群邀请卡片与审批，业务成功后标记。群管理掩码、逐目标确认、失败后连接可用继续保留；破坏性写操作只合成验证。 |
| 表情与交互 | 自定义表情增删改查/排序/发送，系统表情目录；待办读取与操作、拍一拍/撤回、表情反应、AI语音获取/发送。反应汇总只含已观测或显式提供的代码；语音转文字同步/回调合成通过，真实测试被业务拒绝。 |
| 收藏与卡片 | 账号域票据下的收藏列表和绑定游标、链接/位置创建；常规联系人/群/ark/图文卡片、头像/群头像。有效创建合同为链接/位置，不声明富媒体/音视频/文件收藏。 |
| 闪传 | 创建、分片、封面、合并、列表、分享、主文件定位/下载；不会把缩略图当主文件。分享服务未返回可用普通消息ID，仍明确 message_id_available=false。 |
| 当前账号 Web/空间 | 同 owner/generation 的SSO派生凭据，cookie按名称+域管理。传统CGI、现代RPC、动态HTML结构化读取、图文发布/删除、评论/权限。用户已接受其他富媒体权限更新写前拒绝；未知动态结构按有效合同保留HTML和未知字段，分页可续取。 |
| 旧服务/进程 | URL检查、中文分词、VIP型号列表已真实验证；匿名服务与型号设置仅合成。Rust自身重启/退出、当前目录解密请求、真实流量计数已实现；最近联系人默认来自54395 InfoSync首屏并合并较新本地消息；local_only仅读索引，未知服务端会话类型单列计数。 |

## 分页扩展

`get_group_msg_history` / `get_friend_msg_history` 返回 `next_cursor`，下一次在相同账号和会话传 `cursor`。`get_collection_list` 的续取位于 `collectionSearchList.next_cursor`，同时保留 category；同时间戳项不会因一次count截断而丢弃。

`get_essence_msg_list`、`get_group_album_list` 传 `paged=true` 返回一页对象，分别含 `messages` / `albums`、`has_more`、`next_cursor`。不传时保留原数组合同；20页预算耗尽返回明确错误，error data保留已读项及游标。`do_group_album_comment` / `del_group_album_media` 解析目标超过20页返回 `ALBUM_RESOLUTION_CONTINUE`、`delivery=not-sent` 和 `data.next_cursor`；调用方显式传回cursor后继续，之前没有写入。

历史/相册游标校验当前账号与目标。群申请新游标通过 scope 绑定账号和过滤条件，并含 cards 位置；旧双收件箱游标继续兼容，但没有 scope 保护；缺失或 0 为起点、null 为终点，不再重启已结束收件箱。REQUEST_PAGE_LIMIT 的 data.items 与 data.next_cursor 保留已读项和续取位置。它不是授权凭证，实际操作仍在当前owner通道查询/校验。读取预算和资源上限不会被当作完整结果悄悄截断。

## 成功、失败和证据

SSO/HTTP成功与业务正文成功分别判断。写操作保留 `not-sent`、`unknown`、`server-rejected`、`server-accepted`；服务器接受不代表对方UI展示。混合消息部分成功含 `completed_message_ids`，取消、断线、超时不重放。群文件回执以真实QQ序号/random/文件身份匹配，禁止合成消息ID。

收藏响应明确核对owner、sequence、type、operation和业务ACK。真实空收藏、表情、申请、待办等只说明服务确认空结果，不能冒充非空分页或写权限验收。原始正文、票据、cookies、签名、媒体URL只给主动调用方；活动广播保持脱敏。

真实QQ活动与授权边界见本文“当前验收结果”；旧接口的合成成功不等于远端服务当前必然可用，失败与未知结果保持明确。

## 当前 Tong.Bot 入口与复现

管理台位于 `/admin`，接口为 Tong.Bot 自有 `/admin/api`。接口文档读取 `GET /admin/api/catalog`；调试调用为 `POST /admin/api/debug/call`，参数 `{instanceId,action,params,echo?}`，需管理登录会话和 CSRF 校验。签名协议保持 `/v1`，外部 OneBot HTTP/WS 由管理台配置。旧 `/api` 管理路由已移除，不使用旧发布目录、旧 WebUI 或旧管理 API。

无需账号即可从当前 Rust 注册表导出同源 catalog：

```powershell
cargo run --locked --quiet -p tong-server --example onebot_catalog
cargo test --locked -p tong-server
```

HTTP 集成测试另在临时目录创建无 QQ 票据的模拟账号，以回环端口验证实际 `/admin/api/catalog`、OneBot 参数错误、别名一致性和鉴权。不会启动生产账号或发送真实 QQ 请求。运行和部署说明以 Tong.Bot 根目录 README 及 `docs/deployment.md` 为准。

## 调用结果与重试约定

调用方重复发送相同请求会产生独立调用；`echo` 只用于关联响应，不是幂等键。运行时每个 SSO 请求写入至多一次，发送后超时、取消、断线为 `unknown`，不得根据失败信封盲目重试写操作。取消后不重放，迟到回包不满足新的请求。业务拒绝是 `server-rejected`，明确发送前失败是 `not-sent`。

嵌套转发中途失败时，已上传子资源保存在 `uploaded_resources`，并标记 `upload_delivery=partially-accepted`。转发主资源上传成功但聊天发送失败时，错误保留 `res_id`、`forward_id`、`upload_delivery=server-accepted`，`delivery` 仍描述聊天发送阶段。收藏创建开始 HTTP 写入后超时为 `unknown`；匿名开关缺 ACK 和空间评论缺 ID 也明确为结果未知。文件消息已接受但本地索引失败保留 `server-accepted`。快速操作部分成功保留 `completed_operations`、`batch_delivery=partially-accepted`；混合消息保留 `completed_message_ids`。全动作外层超时保留已登记的消息/上传/快捷操作回执；当前进行中阶段仍为 unknown，不能推断其未执行。

合并转发读取节点不属于本地聊天索引，不虚构 `message_id`、`real_id` 或权限字段。纯上传与闪传分享的 `message_id=0` 均为不可用于撤回/查询的哨兵，并带 `message_id_available=false`。


<details>
<summary>历史阶段记录（非当前状态，旧计数和实测范围仅适用于原阶段）</summary>

## 2026-12-05 追加：有序发送、会话元数据与签名服务

混合文件消息按输入顺序执行：连续普通段合成一批，每个文件各自发送；不会再把所有文字合并到文件之前。仅省略严格空文本，保留空格。`message_ids` 按执行顺序返回，中途失败保留已完成回执；临时会话文件仍缺协议；本轮已解除独立发布后失效的bus104组合限制。

`get_recent_contact(with_metadata=true)` 返回 `{contacts,scope,snapshot_available,sync_unsupported_entries}`，默认仍为数组。`count=0` 不访问数据库或网络，scope 为 `not_queried`；`local_only` 不查询同步快照。null 表示无快照/未查询，不是零；服务端真实空快照可返回零。快照行及元数据原子替换、读取，失败回滚。跳过数包括不支持类型及缺少身份/时间的消息占位条目，不是会话数。InfoSync通知集合也会用数字peerUid标识群；同一群的节点和通知字段按新鲜度合并。不会给消息占位伪造发送者、时间或本地消息ID。

仅使用 Tong.sign：在管理网页填写服务地址与密钥，调用 `/api/tong/v1/contexts` 与 `/api/sign/request`。旧 `/v1` 签名适配与本地签名接口已删除。凭据保存在私有 `sign.json`，管理 API 不回显。适配覆盖 QR/A1、EasyLogin 恢复及同一 owner 的账号 SDK、安全回调和 O3。EasyLogin 需要有效的保存 A1；远端拒绝时明确报错，管理员可主动重新扫码。能力测试与合成生命周期通过不代表真实 QQ 登录或业务成功。

客户端绑定实际连接代次、序号、账号、命令和正文摘要；每项HTTP变更使用独立幂等键，不自动重试。HTTP取消/响应丢失后上下文停止继续签名；业务包不会因签名HTTP幂等回执而重发。签名回包必须具备48字节sign及合法hex；安全回调核对完整绑定。二维码重新认证使用运行时显式 `Account::renew_qr`，旧票据保留到新A1成功；当前管理台没有新增该运行时方法的按钮。

`crates/runtime/examples/readonly_account.rs` 是显式运行的只读探针，不启动管理服务或OneBot适配器。它从进程环境读取端点、凭据和账号目录，要求单一既有owner；`TONG_READONLY_RENEW_QR=1` 选择Tong.sign新扫码，普通恢复也固定使用 Tong.sign。可用 `TONG_READONLY_RECENT_ONLY=1` 限定最近会话查询。输出只含固定错误码、字段名、数量和协议结构；正文、身份、签名、Cookie与令牌不输出，用户数据只进入账号原有私有运行存储。不要把真实凭据写到脚本或测试产物中。

本轮真实只读证据：新扫码登录、D2认证心跳；本人资料字段解析成功；群列表9条；修复后的首屏会话11条、跳过222个条目。后两者是当时账号的数据，不代表所有账号及全类型覆盖。最初旧票据恢复失败 `SSO_AUTHENTICATION_MISMATCH`，随后新扫码成功；InfoSync实机发现的两种结构差异已由纯合成测试覆盖。所有业务写操作、长期安全token刷新、断线后新的签名生命周期、全部历史/媒体/空间边界仍未实机验收。


## 2026-12-05 再次续作：分页、字段与结果保存

本轮只运行隔离合成测试和回环 HTTP 服务；没有连接真实 QQ、恢复会话、扫码或业务写操作。进程未提供账号目录/签名 token 临时环境变量，未从文件读取真实凭据。前文实机数字属于上一轮。

- 群申请增加 `with_metadata`，返回 `{requests,next_cursor,has_more}`，空页不丢游标；`scope` 绑定账号、群过滤及 only_pending，`cards` 对本地收到的邀请卡片续取，卡片被处理删除后仍能前进。旧游标兼容。审批与戳一戳撤回保存一次性引用状态，未知/取消/崩溃后禁止自动重发；再次调用失败保留 `previous_delivery`。不是普通消息幂等键。
- `fetch_emoji_like` 使用绑定当前账号、群、消息序号、表情的服务端游标，每次≤1000人/20页，跨调用可继续；旧数字偏移0–1000仍接受。`get_emoji_likes` 达预算返回已读用户及 next_cursor，不静默截断。`get_msg_emoji_likes(emoji_ids=[...])` 可显式查询1–32个唯一代码，完整代码枚举仍未知，`summary_complete=false`。
- `get_profile_like` 返回各分组 `available/start/requested_count/has_more/next_start`；满页和未查询为 has_more=null，短页才确定 false。总点赞次数不冒充人数。唯一 UID 并发4补全，15秒预算后保留可用页和逐用户错误，不让补全拖垮整个动作。缺失远端统计/可选字段省略。
- 群详情不再把未返回值解码成0/空串；详情实际值覆盖列表，列表补齐缺失基础字段。非成员缺群名/人数/上限返回 `GROUP_DETAIL_FIELDS_UNAVAILABLE`。
- bus102/104 文件均独立发布，按输入顺序与普通消息组合；上传完成/聊天投递分别保留结果。全动作外层超时保存此前确认的 `completed_message_ids/uploaded_resources/completed_results`；中间回执不因future取消丢失。
- 原始包参数及生命周期命令在连接前校验；转发资源id与message_id冲突拒绝；转发节点保留可核实群号；读取消息的媒体刷新失败显式 `refresh_error`，移除失效URL。历史count=0返回not_queried且保留输入cursor。
- 匿名对象支持OneBot数字事件id，但CGI身份必须由flag提供，不将数字冒充CGI身份。匿名快捷回复不@匿名数字ID，禁言先验证索引flag再调用匿名服务；匿名踢人显式unsupported。VIP写入缺回执保持unknown。

最终注册和逐项证据见 [本轮实现记录](tong-api-support.md#2026-12-05-再次续作实现与验证)；实际HTTP导出见 [运行时catalog](onebot-runtime-catalog.json)。原参考 `onebot-actions.json` 保留来源，所有本地合同在 `onebot-local-extensions.json` 合并后发布。React动态读取同一catalog，并展示 previous_delivery/upload_batch_delivery；没有自动重试。

本轮最终验证：server 68项、runtime 35项、core 81项、React 52项测试通过；前端typecheck/build与Rust release构建通过。cargo fmt全仓仍仅3个开工已有文件失败，本轮22个Rust文件rustfmt检查通过。详见支持矩阵的本轮验证表。


## 2026-12-05 继续完善读取失败边界

回应查询、群申请及群/私聊历史现在保留后续页失败或全动作超时时的已校验数据及首个未完成页游标；调用结果仍为failed，调用者显式续取，没有自动重试。回应错误包含当前emoji_id，汇总超时包含completed_reactions；申请错误含data.items和scope/cards，身份补全限时15秒/并发4。整页身份/页大小/结束位/游标校验通过后才推进，畸形页不混入前面的有效结果。历史错误数据含messages/source=qq/partial=true/next_cursor。

get_msg的本地message_id查询校验可选group_id/user_id，包括自己发送的私聊消息；错会话返回1400/MESSAGE_TARGET_MISMATCH，双目标或无效ID返回INVALID_PARAMS。三个群详情入口独立读取详情和补充群列表，列表10秒超时或拒绝时可返回字段完整的详情，并用group_list_available/group_list_error说明；详情自身失败或缺标准字段继续明确失败。

当前catalog仍为223规范动作、8别名、231名称；181完整、42部分、47个部分支持名称、29个部分支持限制码。没有整体升级动作；新增本地实现不替代远端证据。[本次实现及验证](tong-api-support.md#2026-12-05-继续完善读取失败续取与会话校验) · [实际HTTP导出](onebot-runtime-catalog.json)。

本次最终release构建通过（114.4秒），仅构建未运行；master/HEAD不变、暂存区空、原worktree唯一，完整验证表见本次支持记录。

管理台同时展示返回文字合同与结构schema；完整支持动作的reason和别名仍显示。53项React测试包括状态、运行条件、别名及文字合同可见性；失败JSON保留数据和回执，不自动重试。

</details>

当前安全/O3 通过 `next` 在同一 owner 串行拉取，包含登录前冷连接转发、节流退避、实际写出通知及失败/unknown 回执；详见 [协议说明](protocol.md#o3-生成与转发边界)。本地合成测试与历史 O3 回环记录都不等于真实 QQ 验收。
