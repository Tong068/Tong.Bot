> 2026-12-05 更新：当前已删除内置 sign 与本地 `/v1/contexts*`，默认外部 `tong-v1`。下文实机/历史记录描述对应验证时点；现行配置及安全/O3 契约见 [协议说明](protocol.md)。

> **Mac QQ 范围（2026-12-06）：**下方 223 项是既有 OneBot 动作目录及以 Linux 为主的既有验收，不能作为 Mac QQ 全动作已支持的证据。Mac 已接通的 QR/A1、缓存恢复、SDK 安全/O3、注册/心跳和普通签名业务均仅有严格本地合成测试；收藏表情及旧群语音下载在 Mac 明确拒绝，其余 OneBot 动作尚未逐项核实 Mac 正文/回包。见 [Mac 支持矩阵](mac-protocol.md#支持范围) 与 [本轮验证](validation.md)。

# Tong OneBot API 接入矩阵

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

当前隔离探针保持同一代次登录，最终状态 `D2_AUTHENTICATED / online=true`；它早于最新代码，不能作为新补丁的实测证明。EasyLogin密钥交换与签名已实际走通，但QQ拒绝保存A1，之后在用户授权下同进程扫码成功；不能据此宣称免扫码恢复已在QQ成功。Tong.sign 源码未修改。后续按用户要求已删除客户端的旧 `/v1` 签名适配，当前仅使用 Tong.sign。工作区继续使用原master/HEAD；不暂存、提交、新建分支/worktree、部署或启动生产Bot。所有此前无关改动保留。

参考 SnowLuma `@snowluma/onebot` v2.5.0，源码提交 `9d95a1dd5134b3b450ef61edcde47c3042c43ef2`。来源：`F:\备份\SnowLuma-dev\packages\onebot\src\actions`。该目录注册 223 个公开动作（231 个可执行名称，含别名）；另有 2 个条件启用的内部红包动作和 2 个快速操作名称。

生产后端由根 Cargo workspace 的 Rust `tong-server` 承载；Tong.Bot React 控制台继续使用自身的 `/admin/api`，不依赖 SnowLuma 旧管理网页或其浏览器 API。旧 `/api` 管理地址已移除并统一返回 `ROUTE_NOT_FOUND`（HTTP 404）；本地签名协议接口已移除，仅保留外部 API 适配，OneBot API 通过管理页配置的 HTTP/WS 连接提供。管理接口及字段见[管理 API](admin-api.md)，Rust 账号迁移流程见[迁移说明](migration.md)。

“已支持”表示有效合同内支持路径与失败路径已有实现和验收证据；`reason`仍可记录运行条件及用户接受的范围。状态描述实现范围，不保证 QQ 远端服务在任意账号和时间都接受请求。

此表对应当前 Rust 服务实际编译的动作目录。管理网页和管理 API 使用 Tong.Bot 自身实现；OneBot 动作层及协议运行时及外部签名适配复用并适配用户维护的 SnowLuma.sign Rust 代码。参考用的 SnowLuma `@snowluma/onebot` 源码采用非商业源码可见许可，公开分发前仍需核对该项目的许可边界。

## 参考实现与批量移植

本表的动作基准仍是上面的 SnowLuma `@snowluma/onebot` v2.5.0；其他参考项目用于批量复用合同、校验规则和分组实现，避免逐项从零编写。

| 来源 | 可复用内容 | 移植边界 |
| --- | --- | --- |
| SnowLuma.sign（用户维护；本次检查提交 `12aec8b40d5b14852e0dd1f75c5ec807386b4e1f`） | `docs/onebot-actions.json` 是参数/返回合同，`docs/ONEBOT11_MATRIX.md` 是动作状态矩阵；Rust 实现已迁入 `crates/server/src/onebot/`，账号、外部签名连接与持久化运行时位于 `crates/runtime/`。Tong.Bot API 与 React 管理台使用现有 `/admin/api`。 | 没有移植 SnowLuma 管理网页；旧浏览器管理 API 已移除，前端仍为 Tong.Bot React。旧 `/api` 返回 404。运行时实际注册数见下方 catalog 盘点。 |
| LuckyLilliaBot 8.0.0（检查提交 `6ea6b016deb8d3d0856bfffcc02b58e666641b53`）及其 NTQQ 协议插件 | `src/ntqq/onebot-actions.json` 与 `onebot-internal.json` 可批量核对动作名、别名和内部映射；插件 `GetStrangerInfo.ts`、`ntqqapi/api/user.ts`、`ntqqapi/proto/misc.ts`、`qqProtocol/mixins/user.ts` 验证资料标签属性 104（重复字段 1 / 内容字段 4）和 `MQUpdateSvc_com_qq_ti.web.OidbSvc.0xdef_1` 登录天数请求/按 UIN 匹配。 | 实现绑定 NTQQ 插件；包声明 GPL-2.0。这里只引用协议行为和字段事实，不复制其实现；匿名管理、最近联系人和机型展示在该插件中没有对应动作。 |
| Lagrange.Core（此前协议核对参考：[上游项目](https://github.com/LagrangeDev/Lagrange.Core)，当前仓库已移除该依赖） | `FetchStrangerService` 交叉确认 `0xfe1_2` 的 UIN-form/Reserved=1 请求以及资料 key 104（Tag object）；该 handler 会请求 key 104，但没有解码标签列表，标签内容解析采用 Lucky 插件中可核实的重复 protobuf 字段定义。 | 当前 Rust 生产后端不依赖 Lagrange.Core；参考 handler 未暴露的字段不能据此宣称已支持。 |

公开动作表由 Rust 服务实际编译的动作合同和运行时覆盖状态生成；控制台的“接口文档”读取同一份 `/admin/api/catalog`。运行条件及用户接受的范围使用 `reason` 代码标出，QQ 服务端策略、登录状态和网络可用性仍会影响实机调用结果。

## 公开动作

下表直接对应 Rust 服务的动作合同与运行时覆盖状态，也与 `/admin/api/catalog` 一致。`已支持`按有效合同及验收证据判断；运行条件与用户接受的范围仍由限制码和动作说明标注。它不代表 QQ 当前在线或远端服务保证接受请求。

| API | 来源分组 | 类型 | Tong.Bot 状态 | 说明 |
| --- | --- | --- | --- | --- |
| `get_login_info` | 信息 | 普通 | 已支持 | 当前登录账号的 QQ 号与昵称；票据无昵称时强制刷新本人资料，资料仍未提供昵称则明确失败。 运行条件：`NICKNAME_REQUIRES_LOGIN_PROFILE`。 |
| `get_status` | 信息 | 普通 | 已支持 | 运行状态。`online` 表示账号在线；`good` 表示已确认的收发链路健康状态；`time` 为当前账号服务实例运行秒数，与 #sl 同源。 运行条件：`CURRENT_GENERATION_TCP_HEARTBEAT_RECEIVE_HEALTH`。 |
| `get_version_info` | 信息 | 普通 | 已支持 | 实现与协议版本信息。 |
| `can_send_image` | 信息 | 普通 | 已支持 | 能力查询结果。 |
| `can_send_record` | 信息 | 普通 | 已支持 | 能力查询结果。 |
| `send_custom_face` | 消息 | 普通 | 已支持 | 发送账号收藏表情（emoji_id 或 MD5），保留表情显示样式 |
| `send_msg` | 消息 | 普通 | 已支持 | 发送消息（按 message_type/群号 自动路由群聊或私聊） 运行条件：`MULTI_BATCH_RECEIPTS_TEMP_SESSION_FILE_RESTRICTED`。 |
| `send_private_msg` | 消息 | 普通 | 已支持 | 发送私聊消息 运行条件：`TEMP_SESSION_FILES_REQUIRE_FRIEND_ROUTE`。 |
| `send_group_msg` | 消息 | 普通 | 已支持 | 发送群消息 运行条件：`MULTI_BATCH_RECEIPTS_LEGACY_MEDIA_CONTEXT_REQUIRED`。 |
| `get_msg` | 消息 | 普通 | 已支持 | 获取消息 运行条件：`REMOTE_LOOKUP_REQUIRES_PEER_AND_QQ_SEQUENCE`。 |
| `delete_msg` | 消息 | 普通 | 已支持 | 撤回消息 |
| `get_friend_list` | 好友 | 普通 | 已支持 | 获取好友列表 |
| `get_stranger_info` | 好友 | 普通 | 已支持 | 获取陌生人信息 运行条件：`PROFILE_OPTIONAL_FIELDS_SERVER_DEPENDENT`。 |
| `delete_friend` | 好友 | 普通 | 已支持 | 删除好友 |
| `get_group_share_link` | 群信息 | 普通 | 已支持 | 获取群分享链接 |
| `get_group_list` | 群信息 | 普通 | 已支持 | 获取群列表 |
| `get_group_info` | 群信息 | 普通 | 已支持 | 获取群信息 运行条件：`GROUP_DETAIL_VISIBILITY_AND_LIST_ENRICHMENT`。 |
| `get_group_member_list` | 群信息 | 普通 | 已支持 | 获取群成员列表 |
| `get_group_member_info` | 群信息 | 普通 | 已支持 | 获取群成员信息 运行条件：`MEMBER_OPTIONAL_EXTENSIONS_FROM_REMOTE`。 |
| `get_group_honor_info` | 群信息 | 普通 | 已支持 | 获取群荣誉信息 |
| `get_group_system_msg` | 群信息 | 普通 | 已支持 | 读取普通/过滤群请求及当前账号收到的邀请卡片；支持绑定查询条件的续取游标和可选元数据。 运行条件：`PAGED_REQUESTS_WITH_RECEIVED_OWNER_INVITATION_CARDS`。 |
| `set_group_kick` | 群管理 | 普通 | 已支持 | 踢出群成员 |
| `set_group_kick_members` | 群管理 | 普通 | 已支持 | 批量踢出群成员 |
| `set_group_ban` | 群管理 | 普通 | 已支持 | 禁言群成员（duration=0 解除） |
| `set_group_whole_ban` | 群管理 | 普通 | 已支持 | 全员禁言开关 |
| `set_group_add_option` | 群管理 | 普通 | 已支持 | 设置加群选项 |
| `set_group_search` | 群管理 | 普通 | 已支持 | 设置群被搜索方式（群指纹 / 群号搜索开关） |
| `set_group_member_invite_policy` | 群管理 | 普通 | 已支持 | 设置群成员邀请策略 |
| `set_group_new_member_history_visibility` | 群管理 | 普通 | 已支持 | 设置新成员是否可查看历史消息 |
| `set_group_member_permissions` | 群管理 | 普通 | 已支持 | 设置群成员权限（仅群主可改） |
| `get_group_admin_settings` | 群管理 | 普通 | 已支持 | 获取群管理设置的当前值 |
| `get_group_tags` | 群管理 | 普通 | 已支持 | 读取某个群分类下的资料标签 |
| `add_group_tag` | 群管理 | 普通 | 已支持 | 向某个群分类添加资料标签 |
| `delete_group_tag` | 群管理 | 普通 | 已支持 | 从某个群分类移除资料标签 |
| `set_group_admin` | 群管理 | 普通 | 已支持 | 设置/取消管理员 |
| `get_group_admin_permissions` | 群管理 | 普通 | 已支持 | 读取指定管理员的撤回、移除成员、每日移除上限及接收验证消息状态 |
| `set_group_admin_permissions` | 群管理 | 普通 | 已支持 | 设置指定管理员的撤回和移除成员权限 |
| `set_group_admin_receive_verify` | 群管理 | 普通 | 已支持 | 设置指定管理员是否接收加群验证消息 |
| `set_group_card` | 群管理 | 普通 | 已支持 | 设置群名片（空字符串清除） |
| `set_group_name` | 群管理 | 普通 | 已支持 | 设置群名 |
| `set_group_leave` | 群管理 | 普通 | 已支持 | 退群 |
| `set_group_special_title` | 群管理 | 普通 | 已支持 | 设置群头衔 |
| `set_group_anonymous` | 群管理 | 普通 | 已支持 | 通过旧OIDB服务设置群匿名开关，明确校验业务回执；需要账号权限和远端仍提供该服务。 运行条件：`LEGACY_ANONYMOUS_SERVICE_ACCOUNT_PERMISSION_REQUIRED`。 |
| `set_group_anonymous_ban` | 群管理 | 普通 | 已支持 | 使用群号、真实匿名flag和当前账号qqweb会话禁言或解除；需要管理权限和远端服务可用。 运行条件：`LEGACY_ANONYMOUS_SERVICE_ACCOUNT_PERMISSION_REQUIRED`。 |
| `set_group_portrait` | 群管理 | 普通 | 已支持 | 设置群头像 |
| `upload_group_file` | 群文件 | 普通 | 已支持 | 上传群文件 |
| `upload_private_file` | 群文件 | 普通 | 已支持 | 上传私聊文件 |
| `get_group_file_url` | 群文件 | 普通 | 已支持 | 获取群文件下载链接 |
| `get_group_root_files` | 群文件 | 普通 | 已支持 | 获取群根目录文件列表 |
| `get_group_files_by_folder` | 群文件 | 普通 | 已支持 | 获取群子目录文件列表 |
| `delete_group_file` | 群文件 | 普通 | 已支持 | 删除群文件 |
| `move_group_file` | 群文件 | 普通 | 已支持 | 移动群文件 |
| `rename_group_file` | 群文件 | 普通 | 已支持 | 重命名群文件 |
| `create_group_file_folder` | 群文件 | 普通 | 已支持 | 创建群文件夹 |
| `delete_group_file_folder` | 群文件 | 普通 | 已支持 | 删除群文件夹 |
| `rename_group_file_folder` | 群文件 | 普通 | 已支持 | 重命名群文件夹 |
| `get_private_file_url` | 群文件 | 普通 | 已支持 | 获取私聊文件下载链接 |
| `set_friend_add_request` | 请求 | 普通 | 已支持 | 处理好友添加请求 |
| `set_group_add_request` | 请求 | 普通 | 已支持 | 处理加群请求 运行条件：`PAGED_REQUESTS_WITH_RECEIVED_OWNER_INVITATION_CARDS`。 |
| `send_like` | 扩展 | 普通 | 已支持 | 点赞 |
| `friend_poke` | 扩展 | 普通 | 已支持 | 好友拍一拍 |
| `group_poke` | 扩展 | 普通 | 已支持 | 群拍一拍 |
| `send_poke` | 扩展 | 普通 | 已支持 | 拍一拍（群聊/私聊自动路由） |
| `recall_poke` | 扩展 | 普通 | 已支持 | 撤回当前账号发出的戳一戳；群聊缺少本地记录 ID 时默认不发送 运行条件：`OBSERVED_OWNER_POKE_GROUP_UID_FALLBACK_OPT_IN`。 |
| `set_essence_msg` | 扩展 | 普通 | 已支持 | 设置精华消息 |
| `delete_essence_msg` | 扩展 | 普通 | 已支持 | 移除精华消息 |
| `get_essence_msg_list` | 扩展 | 普通 | 已支持 | 获取精华消息列表 |
| `set_group_reaction` | 扩展 | 普通 | 已支持 | 群聊表情回应 |
| `delete_custom_face` | 扩展 | 普通 | 已支持 | 删除收藏表情 |
| `add_custom_face` | 扩展 | 普通 | 已支持 | 添加收藏表情 |
| `modify_custom_face` | 扩展 | 普通 | 已支持 | 修改收藏表情备注 |
| `move_custom_face_to_front` | 扩展 | 普通 | 已支持 | 收藏表情移到最前 |
| `get_group_msg_history` | 扩展 | 普通 | 已支持 | 获取群消息历史 运行条件：`REMOTE_GROUP_HISTORY_CURSOR_12_WINDOWS_PER_CALL`。 |
| `get_friend_msg_history` | 扩展 | 普通 | 已支持 | 获取好友消息历史（无锚点时从服务器获取最新双向记录） 运行条件：`REMOTE_PRIVATE_HISTORY_CURSOR_12_PAGES_PER_CALL`。 |
| `mark_group_msg_as_read` | 扩展 | 普通 | 已支持 | 标记群消息已读 |
| `mark_private_msg_as_read` | 扩展 | 普通 | 已支持 | 标记私聊消息已读 |
| `mark_msg_as_read` | 扩展 | 普通 | 已支持 | 标记消息已读（群聊/私聊自动路由） |
| `_send_group_notice` | 扩展 | 普通 | 已支持 | 发送群公告（支持置顶、弹窗、新成员、群昵称引导与确认） 运行条件：`NOTICE_NORMALIZED_IMAGE_8MIB`。 |
| `_get_group_notice` | 扩展 | 普通 | 已支持 | 读取群公告和入群须知；默认收集最多20页，预算耗尽返回NOTICE_LIST_CONTINUE与续取游标。 运行条件：`NOTICE_SERVER_CURSOR_WITH_SCOPED_CONTINUATION`。 |
| `upload_forward_msg`<br>别名：`upload_foward_msg` | 扩展 | 普通 | 已支持 | 仅上传合并转发资源，不发送聊天消息；message_id=0 为不可用于撤回的哨兵。最多 200 节点、8 层嵌套，message/messages 同时提供时必须一致。临时会话普通合并转发保留来源群路由；含文件的临时转发明确拒绝。 运行条件：`FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS`。 |
| `get_image` | 扩展 | 普通 | 已支持 | 获取图片信息 |
| `get_record` | 扩展 | 普通 | 已支持 | 获取语音信息；传 out_format 则服务端转码并附带 base64 |
| `fetch_ptt_text`<br>别名：`get_ptt_text`、`get_record_text` | 扩展 | 普通 | 已支持 | 获取语音转文字结果 运行条件：`PTT_INDEXED_SOURCE_SCOPED_CALLBACK_20_SECONDS`。 |
| `get_cookies` | 扩展 | 普通 | 已支持 | 获取 Cookies |
| `get_csrf_token` | 扩展 | 普通 | 已支持 | 获取 CSRF 令牌 |
| `get_credentials` | 扩展 | 普通 | 已支持 | 获取凭证 |
| `set_restart` | 扩展 | 普通 | 已支持 | 重启（不支持） |
| `clean_cache` | 扩展 | 普通 | 已支持 | 清理缓存 |
| `set_friend_remark` | 扩展 | 普通 | 已支持 | 设置好友备注 |
| `set_group_remark` | 扩展 | 普通 | 已支持 | 设置群备注 |
| `set_msg_emoji_like` | 扩展 | 普通 | 已支持 | 设置消息表情回应 |
| `_mark_all_as_read` | 扩展 | 普通 | 已支持 | 标记全部已读 |
| `get_group_file_system_info` | 扩展 | 普通 | 已支持 | 获取群文件系统信息 |
| `check_url_safely` | 扩展 | 普通 | 已支持 | 向 URL 检查服务请求真实判定；固定版本服务可用性单独验证。 |
| `set_qq_profile` | 扩展 | 普通 | 已支持 | 设置 QQ 资料 |
| `set_online_status` | 扩展 | 普通 | 已支持 | 设置在线状态 |
| `set_diy_online_status` | 扩展 | 普通 | 已支持 | 设置自定义在线状态 |
| `get_group_ignored_notifies` | 扩展 | 普通 | 已支持 | 读取过滤群请求；支持续取游标与 with_metadata 空页元数据。 运行条件：`FILTERED_REQUEST_PAGE_100_WITH_CURSOR`。 |
| `get_group_ignore_add_request` | 扩展 | 普通 | 已支持 | 读取过滤群请求；支持续取游标与 with_metadata 空页元数据。 运行条件：`FILTERED_REQUEST_PAGE_100_WITH_CURSOR`。 |
| `get_group_shut_list` | 扩展 | 普通 | 已支持 | 获取群禁言列表 |
| `get_group_signed_list` | 扩展 | 普通 | 已支持 | 获取群今日打卡列表 |
| `forward_friend_single_msg` | 扩展 | 普通 | 已支持 | 转发单条消息给好友 运行条件：`SOURCE_INDEX_AND_MEDIA_CONTEXT_REQUIRED`。 |
| `forward_group_single_msg` | 扩展 | 普通 | 已支持 | 转发单条消息到群 运行条件：`SOURCE_INDEX_AND_MEDIA_CONTEXT_REQUIRED`。 |
| `get_profile_like` | 扩展 | 普通 | 已支持 | 获取资料点赞 运行条件：`LIKE_UID_PROFILE_LOOKUP_PAGED_MAX_100`。 |
| `fetch_custom_face` | 扩展 | 普通 | 已支持 | 获取自定义表情 |
| `fetch_custom_face_detail` | 扩展 | 普通 | 已支持 | 获取自定义表情详情 |
| `get_emoji_likes` | 扩展 | 普通 | 已支持 | 获取表情回应用户 运行条件：`REACTION_1000_USERS_20_PAGES_PER_CALL_WITH_CURSOR`。 |
| `fetch_emoji_like` | 扩展 | 普通 | 已支持 | 获取表情回应用户（NapCat 分页） 运行条件：`REACTION_1000_USERS_20_PAGES_PER_CALL_WITH_CURSOR`。 |
| `get_msg_emoji_likes` | 扩展 | 普通 | 已支持 | 获取一条消息的全部表情回应 运行条件：`OBSERVED_OR_EXPLICIT_REACTION_CODES_ONLY`。 |
| `get_friends_with_category` | 扩展 | 普通 | 已支持 | 获取分组好友列表 |
| `set_friends_category` | 扩展 | 普通 | 已支持 | 移动好友到指定分组 |
| `get_recent_contact` | 扩展 | 普通 | 已支持 | 同步当前账号服务端首屏会话并与本地较新消息合并；可用 with_metadata 读取快照信息，local_only 仅读本地索引。 运行条件：`INFO_SYNC_UNSUPPORTED_SESSION_TYPES`。 |
| `get_online_clients` | 扩展 | 普通 | 已支持 | 获取在线客户端 |
| `_get_model_show` | 扩展 | 普通 | 已支持 | 获取机型展示（兼容 mock） |
| `_set_model_show` | 扩展 | 普通 | 已支持 | 设置当前账号的桌面机型展示；model_show 为空时请求恢复默认值，桌面请求使用空 IMEI。 运行条件：`LEGACY_VIP_MODEL_DESKTOP_EMPTY_IMEI`。 |
| `get_group_at_all_remain` | 扩展 | 普通 | 已支持 | 获取群 @全体成员 剩余次数 |
| `get_unidirectional_friend_list` | 扩展 | 普通 | 已支持 | 获取单向好友列表 运行条件：`REFERENCE_FIRST_99_RAW_ROWS`。 |
| `get_clientkey` | 扩展 | 普通 | 已支持 | 获取 clientkey |
| `share_peer` | 扩展 | 普通 | 已支持 | 分享用户/群 Ark 卡片 |
| `send_ark_share` | 扩展 | 普通 | 已支持 | 分享用户/群 Ark 卡片（NapCat 标准名） |
| `send_tuwen_ark` | 扩展 | 普通 | 已支持 | 发送图文 Ark 卡片（私聊/群聊） |
| `share_group_ex` | 扩展 | 普通 | 已支持 | 分享群 Ark 卡片 |
| `send_group_ark_share` | 扩展 | 普通 | 已支持 | 分享群 Ark 卡片（NapCat 标准名） |
| `get_doubt_friends_add_request` | 扩展 | 普通 | 已支持 | 获取可疑好友申请 运行条件：`REQUEST_COUNT_MAX_100_UID_OR_UIN`。 |
| `set_doubt_friends_add_request` | 扩展 | 普通 | 已支持 | 处理可疑好友申请 |
| `set_group_robot_add_option` | 扩展 | 普通 | 已支持 | 设置群机器人加群选项 |
| `get_collection_list` | 扩展 | 普通 | 已支持 | 获取收藏列表 |
| `create_collection` | 扩展 | 普通 | 已支持 | 为当前账号创建链接或位置收藏；返回服务端 cid 和 uint64 sequence。 运行条件：`COLLECTION_LINK_LOCATION_OWNER_ONLY`。 |
| `.get_word_slices` | 扩展 | 普通 | 已支持 | 调用旧版分词服务并校验业务结果与账号/请求标识。 |
| `set_qq_avatar` | 扩展 | 普通 | 已支持 | 设置 QQ 头像 |
| `set_input_status` | 扩展 | 普通 | 已支持 | 设置输入状态 |
| `get_group_info_ex` | 扩展 | 普通 | 已支持 | 获取群信息（扩展） 运行条件：`GROUP_DETAIL_VISIBILITY_AND_LIST_ENRICHMENT`。 |
| `get_group_detail_info` | 扩展 | 普通 | 已支持 | 获取群详细信息 运行条件：`GROUP_DETAIL_VISIBILITY_AND_LIST_ENRICHMENT`。 |
| `trans_group_file` | 扩展 | 普通 | 已支持 | 转存群文件 |
| `get_file` | 扩展 | 普通 | 已支持 | 获取文件信息（仅图片/语音缓存；群文件请用 get_group_file_url） |
| `bot_exit` | 扩展 | 普通 | 已支持 | 退出机器人 |
| `nc_get_packet_status` | 扩展 | 普通 | 已支持 | 获取 packet 状态（占位） |
| `delete_group_folder` | 扩展 | 普通 | 已支持 | 删除群文件夹 |
| `nc_get_user_status` | 扩展 | 普通 | 已支持 | 获取用户在线/扩展状态 |
| `get_ai_characters` | 扩展 | 普通 | 已支持 | 获取 AI 语音角色 |
| `get_ai_record` | 扩展 | 普通 | 已支持 | 生成 AI 语音 |
| `send_group_ai_record` | 扩展 | 普通 | 已支持 | 发送 AI 语音到群 |
| `request_decrypt_key` | 扩展 | 普通 | 已支持 | 请求数据库解密密钥 运行条件：`OWNER_DATABASE_PATH_ONLY`。 |
| `get_rkey`<br>别名：`nc_get_rkey` | 扩展 | 普通 | 已支持 | 获取下载 rkey |
| `get_rkey_server` | 扩展 | 普通 | 已支持 | 获取 rkey 服务器信息 |
| `ocr_image`<br>别名：`.ocr_image` | 扩展 | 普通 | 已支持 | OCR 图片（服务端，需图片 URL 或已缓存的图片 file_id） |
| `_del_group_notice` | 扩展 | 普通 | 已支持 | 删除群公告（fid 或 notice_id 二选一） |
| `send_forward_msg` | 扩展 | 普通 | 已支持 | 上传合并转发后发送到指定会话；仅返回真实发送回执。最多 200 节点、8 层嵌套，message/messages 同时提供时必须一致。临时会话普通合并转发保留来源群路由；含文件的临时转发明确拒绝。 运行条件：`FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS`。 |
| `send_group_forward_msg` | 扩展 | 普通 | 已支持 | 上传合并转发后发送到指定会话；仅返回真实发送回执。最多 200 节点、8 层嵌套，message/messages 同时提供时必须一致。临时会话普通合并转发保留来源群路由；含文件的临时转发明确拒绝。 运行条件：`FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS`。 |
| `send_private_forward_msg` | 扩展 | 普通 | 已支持 | 上传合并转发后发送到指定会话；仅返回真实发送回执。最多 200 节点、8 层嵌套，message/messages 同时提供时必须一致。临时会话普通合并转发保留来源群路由；含文件的临时转发明确拒绝。 运行条件：`FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS`。 |
| `get_forward_msg` | 扩展 | 普通 | 已支持 | 获取合并转发消息（id 或 message_id） 运行条件：`FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS`。 |
| `download_file` | 扩展 | 普通 | 已支持 | 下载文件（url 或 base64）到 data/downloads |
| `translate_en2zh` | 扩展 | 普通 | 已支持 | 英译中 |
| `set_self_longnick` | 扩展 | 普通 | 已支持 | 设置个性签名（longNick/long_nick，严格 string） |
| `get_mini_app_ark` | 扩展 | 普通 | 已支持 | 获取小程序卡片 ark |
| `click_inline_keyboard_button` | 扩展 | 普通 | 已支持 | 点击内联键盘按钮 |
| `set_group_sign`<br>别名：`send_group_sign` | 扩展 | 普通 | 已支持 | 群签到 |
| `send_packet`<br>别名：`.send_packet` | 扩展 | 普通 | 已支持 | 发送原始 SSO 包（cmd + hex data） 运行条件：`LIFECYCLE_COMMANDS_REQUIRE_OWNER`。 |
| `get_group_todo_list` | 扩展 | 普通 | 已支持 | 获取群待办列表 |
| `set_group_todo` | 扩展 | 普通 | 已支持 | 设置群待办 |
| `complete_group_todo` | 扩展 | 普通 | 已支持 | 完成群待办 |
| `cancel_group_todo` | 扩展 | 普通 | 已支持 | 取消群待办 |
| `create_flash_task` | 扩展 | 普通 | 已支持 | 创建闪传任务 |
| `get_fileset_info` | 扩展 | 普通 | 已支持 | 获取文件集信息 |
| `get_flash_file_list` | 扩展 | 普通 | 已支持 | 获取闪传文件列表 |
| `list_filesets` | 扩展 | 普通 | 已支持 | 列出当前账号的所有闪传文件集 |
| `get_flash_file_url` | 扩展 | 普通 | 已支持 | 获取闪传文件链接 |
| `get_share_link` | 扩展 | 普通 | 已支持 | 获取文件分享链接 |
| `delete_flash_file` | 扩展 | 普通 | 已支持 | 删除闪传文件 |
| `rename_flash_file` | 扩展 | 普通 | 已支持 | 重命名闪传文件 |
| `download_fileset` | 扩展 | 普通 | 已支持 | 解析闪传文件下载直链（不下载，由调用方实现下载） |
| `send_flash_msg` | 扩展 | 普通 | 已支持 | 发送闪传消息（私聊或群聊，引用 fileset_id 让对端下载） 运行条件：`FILESET_SHARE_NO_MESSAGE_ID`。 |
| `get_fileset_id` | 扩展 | 普通 | 已支持 | 从 QQ 闪传分享码或官方分享链接获取 fileset_id |
| `_get_friend_dress` | 扩展 | 普通 | 已支持 | 获取指定 QQ 号正在使用的个性装扮（挂件/名片/来电/输入状态等） |
| `get_group_album_list` | 群相册 | 普通 | 已支持 | 群相册列表数组，每项为一个相册的基本信息。 |
| `get_qun_album_list` | 群相册 | 普通 | 已支持 | NapCat 风格的相册列表封套：{album_list, attach_info, has_more}。 |
| `upload_image_to_qun_album` | 群相册 | 普通 | 已支持 |  |
| `upload_video_to_qun_album` | 群相册 | 普通 | 已支持 | 上传视频到群相册 |
| `get_group_album_media_list` | 群相册 | 普通 | 已支持 | 相册图片/视频列表及下一页分页游标；视频项包含 id、url、cover、尺寸、时长和多规格地址。 |
| `do_group_album_comment` | 群相册 | 普通 | 已支持 | 按服务端媒体身份执行操作；解析达到 20 页时返回 ALBUM_RESOLUTION_CONTINUE、not-sent 和 next_cursor，调用方显式继续。 |
| `set_group_album_media_like` | 群相册 | 普通 | 已支持 |  |
| `cancel_group_album_media_like` | 群相册 | 普通 | 已支持 |  |
| `del_group_album_media` | 群相册 | 普通 | 已支持 | 按服务端媒体身份执行操作；解析达到 20 页时返回 ALBUM_RESOLUTION_CONTINUE、not-sent 和 next_cursor，调用方显式继续。 |
| `get_qzone_profile` | 空间 | 普通 | 已支持 | 获取 QQ 空间名称和说明（默认当前账号） |
| `set_qzone_profile` | 空间 | 普通 | 已支持 | 修改当前账号的 QQ 空间名称或说明 |
| `get_qzone_msg_list` | 空间 | 普通 | 已支持 | 获取 QQ 空间说说列表（默认机器人自己的空间） |
| `get_qzone_msg_detail` | 空间 | 普通 | 已支持 | 获取 QQ 空间说说详情与一页评论（含服务端内联回复，需有访问权限） |
| `get_qzone_feeds` | 空间 | 普通 | 已支持 | 获取 QQ 空间好友动态，支持结构化正文与游标分页 运行条件：`SCOPED_HTML_UNKNOWN_VARIANTS_WITH_CONTINUATION`。 |
| `send_qzone_msg` | 空间 | 普通 | 已支持 | 发表说说（QQ 空间，支持纯文字或带图；传 images 自动上传；可设置查看权限） 运行条件：`QZONE_NORMALIZED_IMAGES_OTHER_MEDIA_UNRESTORED`。 |
| `delete_qzone_msg` | 空间 | 普通 | 已支持 | 删除一条说说（QQ 空间，按 tid） |
| `set_qzone_msg_right` | 空间 | 普通 | 已支持 | 修改本人图文说说的查看权限，完整保留原文和图片；其他富媒体明确拒绝。 运行条件：`QZONE_UPDATE_TEXT_IMAGES_ONLY`。 |
| `like_qzone` | 空间 | 普通 | 已支持 | 给一条说说点赞（QQ 空间） |
| `unlike_qzone` | 空间 | 普通 | 已支持 | 取消对一条说说的点赞（QQ 空间；取消赞端点待真机核实） |
| `comment_qzone` | 空间 | 普通 | 已支持 | 评论说说或回复指定评论（普通评论支持带图，楼中楼仅支持文字） 运行条件：`QZONE_NORMALIZED_IMAGES_OTHER_MEDIA_UNRESTORED`。 |
| `set_qzone_ban` | 空间 | 普通 | 已支持 | 拉黑或解除拉黑某人（修改机器人自身 QQ 空间黑名单；enable=true 拉黑，false 解除） |
| `get_qzone_home_feeds` | 空间 | 普通 | 已支持 | 读取自己或有权访问的空间主页动态，保留完整分享信息 |
| `get_qzone_feed_detail` | 空间 | 普通 | 已支持 | 按说说 tid 读取完整空间动态，可用于生成分享卡片 |
| `get_qzone_share_ark` | 空间 | 普通 | 已支持 | 生成空间动态分享卡片，返回原文及分享提示 |
| `get_qzone_public_capabilities` | 空间 | 普通 | 已支持 | 读取当前账号的空友爱看入口与推权限 |
| `get_qzone_public_feeds` | 空间 | 普通 | 已支持 | 读取空友爱看推荐动态，支持独立游标分页 |
| `get_qzone_public_feed_detail` | 空间 | 普通 | 已支持 | 读取推荐动态详情及初始评论 |
| `get_qzone_public_comments` | 空间 | 普通 | 已支持 | 继续读取推荐动态评论 |
| `get_qzone_public_replies` | 空间 | 普通 | 已支持 | 继续读取指定评论的回复 |
| `set_qzone_public_upvote` | 空间 | 普通 | 已支持 | 推或取消推空友爱看动态（独立于普通赞） |
| `set_qzone_public_like` | 空间 | 普通 | 已支持 | 点赞或取消赞推荐动态 |
| `set_qzone_public_comment_like` | 空间 | 普通 | 已支持 | 点赞或取消赞推荐动态中的评论或回复 |
| `comment_qzone_public_feed` | 空间 | 普通 | 已支持 | 评论推荐动态，支持文本或上游富文本条目 |
| `reply_qzone_public_feed` | 空间 | 普通 | 已支持 | 回复推荐动态的评论或其中某条回复 |
| `delete_qzone_public_comment` | 空间 | 普通 | 已支持 | 删除推荐动态的一条评论（需有权限） |
| `delete_qzone_public_reply` | 空间 | 普通 | 已支持 | 删除推荐动态评论下的一条回复（需有权限） |
| `set_qzone_public_follow` | 空间 | 普通 | 已支持 | 蹲或取消蹲推荐动态作者 |
| `forward_qzone_public_feed` | 空间 | 普通 | 已支持 | 将推荐动态转发到当前账号空间 |
| `fetch_sys_faces` | 系统表情 | 普通 | 已支持 | 获取 QQ 系统表情目录 |
| `fetch_face_entity` | 系统表情 | 普通 | 已支持 | 按编号查询 QQ 系统表情 |
| `search_sys_faces` | 系统表情 | 普通 | 已支持 | 搜索 QQ 系统表情 |
| `fetch_super_face_id` | 系统表情 | 普通 | 已支持 | 判断 QQ 系统表情是否使用超级表情格式 |
| `upload_file_stream` | 流式接口 | 流式 | 已支持 | 以流式分块方式上传文件到机器人本地(返回可用于发送的本地路径) 运行条件：`DISK_BACKED_1536_MIB_1_MIB_CHUNKS`。 |
| `clean_stream_temp_file` | 流式接口 | 普通 | 已支持 | 清理流式传输临时文件(仅清理 stream 上传/下载目录) |
| `download_file_stream` | 流式接口 | 流式 | 已支持 | 按当前账号媒体上下文或显式 HTTP(S) URL 下载，支持 upload: 句柄；有背压、取消和最终长度/摘要校验。 运行条件：`REMOTE_MEDIA_REFRESH_AND_BOUNDED_STREAM`。 |
| `download_file_image_stream` | 流式接口 | 流式 | 已支持 | 按当前账号媒体上下文或显式 HTTP(S) URL 下载，支持 upload: 句柄；有背压、取消和最终长度/摘要校验。 运行条件：`REMOTE_MEDIA_REFRESH_AND_BOUNDED_STREAM`。 |
| `download_file_record_stream` | 流式接口 | 流式 | 已支持 | 按当前账号媒体上下文或显式 HTTP(S) URL 下载，支持 upload: 句柄；有背压、取消和最终长度/摘要校验。 运行条件：`REMOTE_MEDIA_REFRESH_AND_BOUNDED_STREAM`。 |
| `test_download_stream` | 流式接口 | 流式 | 已支持 | 测试下载流(推送 10 个数据帧,验证流式传输,不触达 QQ) |
| `.handle_quick_operation`<br>别名：`.handle_quick_operation_async` | raw | 快速操作 | 已支持 |  运行条件：`INDEXED_MESSAGE_AND_TEMP_FILE_REPLY_LIMITATIONS`。 |

## 参考实现中的条件动作

SnowLuma 参考材料还列有条件启用的红包动作 `get_pending_red_packets` 和 `claim_red_packet`。它们不在当前 Rust 服务的公开动作目录中，因此 Tong.Bot 管理台不会列出或分发这两个动作。


<details>
<summary>历史阶段记录（非当前状态，旧计数和实测范围仅适用于原阶段）</summary>

## 当前覆盖与后续核对

Rust `/admin/api/catalog` 实际返回 223 个规范动作、8 个别名：181 个已支持、42 个部分支持；42 个规范动作展开别名后有 47 个可执行名称。用户提供的初步清单列了 40 个名称，其中 39 个规范动作和 `upload_foward_msg` 这 1 个别名；清单漏了 `fetch_ptt_text`、`send_packet`、`.handle_quick_operation` 这 3 个规范动作及 4 个别名：`get_ptt_text`、`get_record_text`、`.send_packet`、`.handle_quick_operation_async`。折叠拼写别名后，初步清单的 39 个规范名加上漏列的 3 个规范名，正好对应实际 42 个部分支持规范动作。动作参数和返回合同来自 `docs/onebot-actions.json`，实现映射由 `crates/server/src/onebot.rs` 维护，业务模块位于 `crates/server/src/onebot/`。后续如实现边界变化，先更新运行时 catalog 的 `coverage` 和 `reason`，再同步本表。


## 2026-12-05 部分支持动作审计

范围来自 `cargo run --locked --quiet -p tong-server --example onebot_catalog` 的实际 Rust 注册表，并由临时服务的 `GET /admin/api/catalog` 集成测试核对：**223 个规范动作 + 8 个别名 = 231 个可执行名称；181 已实现、42 部分支持、0 未支持；部分支持展开别名为 47 个名称**。本轮没有把仍存在边界的动作改成已实现，也没有为让状态变绿而删除有效限制码。

本轮整体提升为「已实现」的动作：**无**。下面的本地缺陷已经补齐；表中保留原因是剩余实现范围和所需外部条件，并非这些修复未完成。

### 已补齐的本地行为

- catalog 在合并实现参数后重新生成 `inputSchema`，参数别名、必填项、默认值和上限不再与实际 `params` 分叉；本地扩展可覆盖返回说明和示例。React 按 Rust 的 `name/summary/params/examples/returnsSchema` 读取，显示并支持搜索 `coverage/reason/aliases`；按 `delivery/upload_delivery/batch_delivery` 明确提示未知结果和已接受阶段，不自动重试。
- 群申请双收件箱用 `null` 表示终点，避免另一收件箱续取时重读已结束收件箱。检测重复位置；预算耗尽保留 `data.items` 和续取位置。审批 `type/sub_type` 冲突明确拒绝，服务端已接受后本地标记失败不再声称未发送。
- 群/好友历史拒绝非法方向、超量响应、没有 QQ 序号的指定锚点；不会把缺少序号的锚点替换为群最新消息。游标核对账号、会话、方向及范围，合同暴露 `source/partial/next_cursor`。
- `send_msg/send_private_msg/send_group_msg` 拒绝非法或与指定接口冲突的显式路由。快捷回复保留临时会话来源群，处理自己发出的私聊事件时使用真实对端。转发验证路由、节点时间/昵称/身份别名，`message/messages` 冲突拒绝；私聊转发无临时会话协议时返回 `FORWARD_TEMP_SESSION_UNSUPPORTED`，不丢弃来源群后改走好友路由。
- `get_forward_msg` 接受数字及数字字符串的本地消息 ID，暴露可核实的事件字段和 QQ 序号，合同不再要求未生成的本地消息 ID。转发主资源已上传而后续发送失败保留 `res_id/forward_id/upload_delivery`；嵌套上传中途失败保留 `uploaded_resources` 与 `upload_delivery=partially-accepted`。
- 收藏创建开始写入后超时、匿名写入缺 ACK、空间评论缺评论 ID 均为结果未知；文件消息已获确认后索引失败保留 `server-accepted`。权限更新保留原文首尾空白，拒绝未支持媒体类型和非法可见用户 ID。
- 修正 `send_packet(rsp=false)` 的说明：仍等待同一次响应，仅丢弃成功正文。流式合同补齐块上限、`expected_sha256`、`file_size_known` 和账号上传句柄说明；不宣称支持任意本地路径。成员权限未知字段明确省略，反应汇总明确不完整。最近联系人说明改为真实 InfoSync 与本地合并行为。

### 每个限制码的实现路径、证据及保留原因

下表路径相对仓库根目录。协议证据优先采用已迁入的 `core/runtime` 解析与请求编码；`SnowLuma.sign/research/all_actions_protocol_notes.md` 和 `protocol_reference_sources.json` 是参考证据，不能代替本轮实机确认。Lagrange 与 Lucky 的资料字段交叉证据见前文来源表。

| 规范动作（别名见下段） | 运行时限制码 | 实现路径与可验证证据 | 保留原因及所需条件 |
| --- | --- | --- | --- |
| `get_login_info` | `NICKNAME_REQUIRES_LOGIN_PROFILE` | `crates/server/src/onebot.rs` Login；登录票据/本人 Profile 刷新 | 需要在线账号及远端可用昵称；缺失明确失败，不伪造昵称。 |
| `send_msg` | `MULTI_BATCH_RECEIPTS_TEMP_SESSION_FILE_RESTRICTED` | `onebot.rs` Send、`onebot/file_upload.rs`；core 私聊/群消息构造、runtime send 回执 | 混合文件可产生多回执；临时会话文件缺可验证发布协议。需真实群/好友权限和媒体上下文。 |
| `send_private_msg` | `TEMP_SESSION_FILES_REQUIRE_FRIEND_ROUTE` | 同上，Temporary 路由显式保留来源群 | 普通好友文件可用；临时会话文件不能冒充好友文件。 |
| `send_group_msg` | `MULTI_BATCH_RECEIPTS_LEGACY_MEDIA_CONTEXT_REQUIRED` | 同上；独立文件发布与真实 push 关联 | 本轮已解除独立发布的bus104组合限制；旧媒体上下文仍有边界，多个实际发送不合成一个假ID。 |
| `get_msg` | `REMOTE_LOOKUP_REQUIRES_PEER_AND_QQ_SEQUENCE` | `onebot/history.rs::single`、`crates/core/src/history.rs`；身份/区间/重复消息模拟解析 本次继续：可选群/私聊目标在本地索引查询同样校验；HTTP验证相同目标成功、错目标/错类型明确失败。 | 本地 ID 仅在当前账号索引有效；远端需要群 QQ sequence 或好友 NT sequence 与会话标识。 |
| `get_stranger_info` | `PROFILE_OPTIONAL_FIELDS_SERVER_DEPENDENT` | `onebot/profile.rs`、core contacts/details；标签104、登录天数按UIN绑定的合成测试 | 隐私、资料可见性和在线登录天数服务决定可选字段。保留此前 no_cache、标签和兼容字段修复。 |
| `get_group_info`、`get_group_info_ex`、`get_group_detail_info` | `GROUP_DETAIL_EXTENSIONS_PARTIAL` | `onebot.rs` Groups、`crates/core/src/contacts/details.rs`；双群标识和业务拒绝测试 本次继续：group_info独立详情/补充列表并发查询；列表拒绝/超时不挡住完整详情，字段缺失仍明确失败。 | 群列表与详情合并可核实字段；扩展资料及非成员可见性由远端决定，不从空字段推测权限。 |
| `get_group_member_info` | `MEMBER_EXTENSIONS_PARTIAL` | `onebot.rs` MemberInfo/member_row、core contacts、Profile/Q龄测试 | `unfriendly/title_expire_time/card_changeable` 无可靠协议值时省略；成员资料受远端隐私影响。 |
| `get_group_system_msg`、`set_group_add_request` | `PAGED_REQUESTS_WITH_RECEIVED_OWNER_INVITATION_CARDS` | `onebot/requests.rs`、OIDB 0x10c0/0x10c8、runtime group_invites；游标/过滤/审批ACK测试 本次继续：双箱跨页失败保留已读数据/作用域游标，整页原子校验，UID补全15秒/并发4。 | 每收件箱100条，扫描100页/60秒；当前账号收到的邀请卡片依赖本地观测。审批须匹配唯一待处理请求和权限，不保证跨独立调用幂等。 |
| `set_group_anonymous`、`set_group_anonymous_ban` | `LEGACY_ANONYMOUS_SERVICE_FIXED_VERSION_AVAILABILITY_UNVERIFIED` | `onebot/legacy.rs`；旧OIDB二进制开关、qqweb匿名黑名单及 retcode/cgicode 合成测试；参考研究来源记录 | 已有实际请求编码，未使用占位成功；当前固定版本远端服务、匿名身份、管理员权限及Cookie可用性未实机确认。 |
| `recall_poke` | `OBSERVED_OWNER_POKE_GROUP_UID_FALLBACK_OPT_IN` | `onebot/interactions.rs`、core interactions、runtime 持久化戳一戳引用 | 必须是当前账号已观测到的可匹配戳一戳；群UID回退需调用方显式选择，不能凭对端号假造撤回标识。 |
| `get_group_msg_history` | `REMOTE_GROUP_HISTORY_CURSOR_12_WINDOWS_PER_CALL` | `onebot/history.rs`、core history；游标身份/边界与消息结构测试 本次继续：后续页失败/全动作超时保留排序后的消息和首个未完成窗口游标。 | 每次12窗口、最多200条；空洞和远端保留策略可使本页不足，提供续取位置。离线仅本地索引。 |
| `get_friend_msg_history` | `REMOTE_PRIVATE_HISTORY_CURSOR_12_PAGES_PER_CALL` | 同上；NT窗口/漫游时间-random游标 本次继续：游标停滞在入索引前拒绝，失败检查点保留已校验页；游标绑定测试。 | 每次12页、最多200条；会话、漫游权限和保留范围由服务端决定。 |
| `upload_forward_msg`、`send_forward_msg`、`send_group_forward_msg`、`send_private_forward_msg`、`get_forward_msg` | `FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS` | `onebot/forward.rs`、core forward/media_forward 测试、runtime media_context 测试 | 200节点/8层嵌套预算；旧媒体缺来源上下文无法安全刷新。临时会话转发没有已验证协议；上传与发送分阶段，纯上传没有聊天消息ID。 |
| `fetch_ptt_text` | `PTT_INLINE_OR_SCOPED_CALLBACK_LIVE_UNVERIFIED` | `onebot/interactions.rs`、core interactions；nonce/UUID/owner/generation绑定 | 内联或回调解析已实现；服务端转写能力和媒体可用性未由本轮实机确认，历史业务拒绝不算成功证据。 |
| `get_group_ignored_notifies`、`get_group_ignore_add_request` | `FILTERED_REQUEST_PAGE_100_WITH_CURSOR` | `onebot/requests.rs`；双收件箱终点和uint64游标测试 本次继续：重复/畸形/停滞页不消耗位置；取消补全保留未知身份和已校验页。 | 每次100条，调用方原样回传游标，保持账号和过滤条件；无权读取不能返回空成功。 |
| `forward_friend_single_msg`、`forward_group_single_msg` | `SOURCE_INDEX_AND_MEDIA_CONTEXT_REQUIRED` | `onebot/forward.rs` → 现有发送处理器；owner索引和媒体上下文测试 | 原消息必须在当前账号索引，媒体仍须有效上下文；不是服务端任意跨账号消息拷贝。 |
| `get_profile_like` | `LIKE_UID_PROFILE_LOOKUP_PAGED_MAX_100` | `onebot/profile_like.rs`、OIDB 0x7ed/12或13，UID绑定、按页UIN补查 | 每次最多100条；UID无法解析时保留明确 resolution_error，不伪造身份。 |
| `get_msg_emoji_likes` | `OBSERVED_OR_EXPLICIT_REACTION_CODES_ONLY` | `onebot/interactions.rs` → `queries::reactions`、runtime reaction_summary 本次继续：回应页原子校验，失败与超时保留用户、当前emoji_id/next_cursor和已完成代码。 | 本轮已补显式emoji_ids，仍无全量代码枚举；参考wrapper 0x7d31580属于频道用户列表，不能证明群消息代码全量枚举。空数组不证明从未回应。 |
| `get_recent_contact` | `INFO_SYNC_UNSUPPORTED_SESSION_TYPES` | `onebot/owner_actions.rs`、`crates/core/src/sso/sync.rs`、runtime account/recent与recent_contacts测试 | 54395首屏支持QQ好友/群，未知类型及缺身份/时间的消息占位计数跳过；不是全量聊天列表或全部类型。追加实机11会话/222跳过条目，证明本次首屏读取成功，不证明全类型。with_metadata保留空快照计数。 |
| `_set_model_show` | `LEGACY_VIP_MODEL_DESKTOP_EMPTY_IMEI_UNVERIFIED` | `onebot/legacy.rs` VIP13031；owner/model编码、恢复默认与远端拒绝合成测试 | 桌面空IMEI、VIP服务策略及当前版本可用性未实机验证，不返回固定成功。 |
| `create_collection` | `COLLECTION_LINK_LOCATION_OTHER_CONTENT_UNRESTORED` | `onebot/collection.rs`；collector20004/20008的owner/operation/ACK与uint64回执测试 | 链接/位置已有编码；富媒体20009及文件/音视频上传链证据不足，稳定拒绝未支持类型。 |
| `send_packet` | `LIFECYCLE_COMMANDS_REQUIRE_OWNER` | `onebot.rs` Packet → runtime/business::dispatch → transport；core sso及取消/迟到回包测试 | 认证、心跳、安全回调由运行时独占，raw调用不能越过该边界；任意业务命令不保证远端接受。 |
| `send_flash_msg` | `FILESET_SHARE_NO_MESSAGE_ID` | `onebot/flash.rs`、fileset分享回执；合同哨兵测试 | 分享服务不返回可核实普通消息ID；保持0与message_id_available=false，不支持据此撤回。 |
| `get_qzone_feeds` | `SCOPED_HTML_UNKNOWN_VARIANTS_WITH_CONTINUATION` | `onebot/qzone_feeds.rs`、feed_content.rs；作用域HTML排除评论/脚本/视频封面测试 | 未知HTML变体保留原文及未知字段；12页预算后显式继续，空间权限和服务数据决定可见性。 |
| `send_qzone_msg`、`comment_qzone` | `QZONE_NORMALIZED_IMAGES_OTHER_MEDIA_UNRESTORED` | `onebot/qzone.rs`；图片规范化/CGI ACK、评论回执缺失测试 | 支持文本和规范化图片；其他富媒体上传/发布协议未还原，受Cookie及空间策略限制。 |
| `set_qzone_msg_right` | `QZONE_UPDATE_TEXT_IMAGES_ONLY` | `onebot/qzone.rs::update_payload`；保留图片/空白、拒绝未知richtype测试 | CGI要携带正文重写；仅文字/图片已能保留，其他类型明确unsupported以避免内容损坏。 |
| `download_file_stream`、`download_file_image_stream`、`download_file_record_stream` | `REMOTE_MEDIA_REFRESH_AND_BOUNDED_STREAM` | `onebot/resources.rs`及resources/http.rs；owner媒体测试、流帧参数与块边界测试 | 需要可刷新的媒体上下文或有效URL；上限1.5GiB，块1–262144；只有同强ETag允许有限续读。上传句柄按账号隔离。 |
| `.handle_quick_operation` | `INDEXED_MESSAGE_AND_TEMP_FILE_REPLY_LIMITATIONS` | `onebot/quick.rs`、现有发送/审批/群管理处理器；临时路由、对端与HTTP别名测试 | 必须匹配当前账号原消息索引或请求；组合操作不是事务，失败保留已完成阶段，不能自动回滚真实写入。 |

本节中 `onebot/…` 均指 `crates/server/src/onebot/…`。所有42项都保留上述限制码。相关5个别名为 `upload_foward_msg`、`get_ptt_text`、`get_record_text`、`.send_packet`、`.handle_quick_operation_async`；和规范名共享注册表条目及处理器。隔离HTTP测试逐一验证缺参/非法输入时响应与echo一致；没有把命名中的 `_async` 误解为另起一个不受取消控制的后台写任务。

### 场景核对与证据边界

| 场景 | 本轮证据与约定 |
| --- | --- |
| 正常输入 | 协议构造/合成ACK、资料/历史/转发解码、recent合并、空间原文保留测试。不能以模拟成功替代真实账号的权限与服务可用性。 |
| 边界输入 | 游标uint64最大值与终点、历史uint32/200条、转发200节点/8层/昵称/时间、流块1–262144、空count及近期会话上限。 |
| 缺参/非法输入 | 真实回环OneBot adapter遍历42项，验证非对象params和缺参不会成功；流式失败独立检查error帧。副作用路由/参数冲突在写入前拒绝。 |
| 未登录 | 无QQ票据的隔离账号验证失败路径；明确支持的本地读取/零条查询不必假装远端在线。 |
| 远端拒绝 | 合成OIDB、collector、VIP、qqweb回执验证；保留server-rejected，缺ACK/缺ID不等同接受。 |
| 超时/取消 | runtime loopback验证写前not-sent、写后unknown、释放等待槽、迟到响应不重放；收藏按写入阶段区分，组合操作保留已完成阶段。全动作超时的中间回执可能不完整。 |
| 重复调用 | 同一传输请求不重放；独立API调用不承诺恰好一次。echo不是幂等键。未知结果必须先只读核对，不能盲目重试写入。 |

上述隔离阶段 **QQ只读取证0次，真实QQ写操作0次，部署0次，提交0次**；追加的授权登录与只读证据见下节。未读取真实账号Cookie、令牌或私有抓包；测试账号、正文和回执均为本地合成数据。未实机验证的边界包括全部写操作的远端接受/拒绝、匿名/VIP旧服务可用性、InfoSync完整性、实际媒体刷新/转写、空间HTML变体与权限、好友/群历史保留范围。若后续需要真实写验证，仍须逐项明确动作、目标、参数、影响和清理办法并取得授权。


### 本轮修改文件

以下为本轮直接编辑的21个文件；工作区原先已有的其他迁入、.NET、部署与管理台改动保持原状。整个 Rust 目录在任务开始时已是未跟踪状态，Git diff 本身不能提供这些文件的任务起点差分；文件范围按本轮编辑记录核对。

| 范围 | 文件 |
| --- | --- |
| Rust注册表/路由 | `crates/server/src/onebot.rs` |
| Rust动作处理器 | `crates/server/src/onebot/requests.rs`、`quick.rs`、`forward.rs`、`collection.rs`、`history.rs`、`legacy.rs`、`qzone.rs`、`file_upload.rs` |
| Rust隔离测试 | `crates/server/tests/onebot.rs`、`crates/runtime/src/transport.rs`（新增取消测试及超时断言，生产传输逻辑未改变） |
| 合同与说明 | `docs/onebot-local-extensions.json`、`docs/ONEBOT11.md`、`docs/ONEBOT11_MATRIX.md`、`docs/tong-api-support.md` |
| React | `web/src/api.ts`、`web/src/types.ts`、`web/src/Debug.tsx`、`web/src/styles.css` |
| 前端测试 | `web/tests/api.test.ts`、`web/tests/interaction.test.tsx` |

### 最终验证结果

| 检查 | 2026-12-05 结果 |
| --- | --- |
| `cargo fmt --check` | 仍仅报告任务开始前已知4文件：`crates/core/src/sso.rs`、`crates/runtime/src/messages.rs`、`crates/server/src/lib.rs`、`crates/server/tests/http.rs`；未格式化这些无关文件。 |
| 本轮11个Rust文件的 `rustfmt --check --edition 2024 --config skip_children=true` | 全部通过。 |
| `cargo test --locked -p tong-server` | 47通过（39库测试、8集成测试），0失败。包含实际 `/admin/api/catalog`、OneBot鉴权/别名、`/v1`与旧 `/api` 已移除的回归。 |
| 相关 runtime/core 回归 | 25通过：transport 7、recent_contacts 2、media_context 1、media_forward 3、sso_channel 8、InfoSync 4。全部为合成/回环测试。 |
| `npm run typecheck --prefix web` | 通过。 |
| `npm test --prefix web` | 6测试文件、49测试通过。 |
| `npm run build --prefix web` | 通过，含TypeScript检查和Vite生产构建。 |
| `cargo build --locked --release -p tong-server` | 通过；只构建，未运行或部署产物。 |
| 最终catalog逐项比对 | 223规范动作、8别名、231名称；42部分支持、47相关名称、29限制码全部出现在本节审计；所有动作的inputSchema与有效params一致。 |
| 合同JSON/工作区 | 两份合同无重复JSON键；`git diff --check`通过（仅换行转换提示）；分支master，未暂存或提交。 |

前端按 modern-web-guidance 的可访问性规则处理重要状态：“If content is important, it should be visible for everyone.” 状态、限制和未知结果均为可见文本，不只依赖颜色或隐藏提示。


## 2026-12-05 追加完成记录：顺序、快照和授权只读验证

仍以实际Rust注册表和隔离 `/admin/api/catalog` 为准：223规范动作、8别名、231名称；181已实现、42部分支持、47相关名称、29限制码。本次未把仍有有效限制的动作提升为已实现，完整保留动作列表及证据见上表；整体完整补齐并移除全部限制的动作数为0。

### 本次追加修复

| 动作族 | 已补齐行为 | 保留原因 |
| --- | --- | --- |
| send_msg/send_private_msg/send_group_msg，及调用它们的快捷回复/单条转发 | 混合文件和普通段保持输入顺序；连续普通段成批，文件各自执行；预检与32文件上限保留；严格空文本不生成空批；message_ids及部分成功回执跟随执行顺序 | 前轮此时仍有这些限制；本轮已解除bus104组合并保存超时中间回执，仍保留临时会话文件与多批非事务边界 |
| get_recent_contact | 可选with_metadata对象，默认数组兼容；count=0不读存储/网络；快照元数据与行原子替换、同事务读取；仅不支持条目的空快照仍可查计数；本地条目有lastMsgTime | InfoSync仅首屏，未覆盖所有类型/全量历史 |
| get_recent_contact（实机问题） | 识别通知集合里数字peerUid的群会话；同群多来源字段按时间合并；精确识别有序号及提示文本但无身份/时间的群消息占位并计入跳过数，不生成聊天ID | 跳过数包含不支持类型和占位消息条目，不是会话数；其他不明格式仍明确失败 |
| get_profile_like | 在线/UID查询前验证分页；响应绑定目标UID、各列表不能超过请求count；保留无法解析UIN的明确状态 | 100条上限及服务端UID/权限边界 |
| get_msg_emoji_likes（共用fetch_emoji_like解析） | 单远端页不超过100；游标长度4096；非末页无游标明确拒绝，原有重复用户/停滞/总量检查保留 | 本轮已支持显式emoji_ids查询，仍不能枚举所有未知代码 |
| get_group_info/get_group_info_ex/get_group_detail_info | 合同补齐已实现的owner_uid、question、answer及可用数值扩展字段；无值不虚构 | 可见性及未还原扩展字段 |

### QQ只读验证及签名适配

用户提供Tong.sign文档后，核对到协议为 `/api/tong/v1/contexts` 与 `/api/sign/sec-sign`，与原 `/v1` 不同。健康和鉴权能力查询成功；凭据仅在进程内使用。早期旧端点探测及SSH只读进程/端口检查没有启动或部署服务。添加显式tong-v1客户端适配后，完成QR取码/轮询/A1结果回交，保留同一owner用于账号SDK；原native `/v1` 不变。请求绑定与HTTP取消不重试、签名格式、安全回调/代次由隔离模拟测试覆盖。QR扫码是用户在手机完成的登录步骤。

实机先用旧票据恢复，失败 `SSO_AUTHENTICATION_MISMATCH`；用户授权重新扫码并确认后，取得 `D2_AUTHENTICATED`。本人资料读取成功（仅输出字段名），群列表9条（仅输出数量）。InfoSync先后暴露缺身份/时间的消息占位、数字peerUid群会话，修复后首屏读取成功：11会话、222跳过条目。排查只在内存查看协议tag/wire类型和固定类型码，不保存原始包、真实正文或身份到源码、测试或日志。完成后探针已停止并释放账号连接。

本次已完成一次新扫码登录；新扫码后共6次认证会话（首次及5次恢复），本人资料/群列表各成功3次，InfoSync只读尝试6次，其中最终1次成功。所有重复均为只读查询，无写请求重放。账号的私有票据/索引由既有Rust运行时保存，未复制到源码或测试产物。

Tong.sign当前覆盖QR/A1及同一owner的账号签名生命周期，未实现EasyLogin/密码/挑战续接；重启后若恢复票据的业务需要新签名上下文，明确 `TONG_SIGN_FRESH_QR_REQUIRED`。服务安全token的真实长期刷新、不同远端策略下的签名请求、断线重建尚未实机完整验证。真实业务写操作、撤回/审批、匿名/VIP旧接口、媒体/转写、历史保留范围、空间权限和全类型数据边界仍未实机验收。没有因登录授权执行任何业务写操作。

### 本次追加修改文件

路径相对Tong.Bot根目录（保留先前所有用户改动；整个Rust目录起点即未跟踪）：

- `crates/server/src/onebot.rs`；`onebot/file_upload.rs`、`owner_actions.rs`、`profile_like.rs`、`queries.rs`。
- `crates/runtime/src/messages.rs`；新模块 `messages/recent.rs`；`crates/runtime/tests/recent_contacts.rs`。
- `crates/core/src/sso/sync.rs`。
- `crates/runtime/src/remote.rs`；新模块 `remote/tong.rs`；`account.rs`、`login.rs`、`business.rs`。
- `crates/server/src/main.rs`；`crates/server/tests/onebot.rs`；新测试 `crates/server/tests/tong_sign.rs`。
- 新只读探针 `crates/runtime/examples/readonly_account.rs`。
- `docs/onebot-local-extensions.json`、`ONEBOT11.md`、`ONEBOT11_MATRIX.md`；本支持矩阵。

本次未追加React源码改动；管理台已按catalog动态展示参数、schema和部分支持原因，其现有测试重新通过。messages.rs因本次抽离/修改最近会话逻辑成为任务文件并已格式化；其余既有格式差异文件保持原状。

### 追加验证结果

上一轮此处未补录验证结果；本次重新执行的最终结果见下方再次续作记录。未暂存、未提交、未创建分支/worktree、未部署；生产后端仍为Rust。

## 2026-12-05 再次续作实现与验证

本节是本轮最终实现记录，前文同日审计与扫码记录属于此前阶段。本轮直接在现有 master 修改，保留原有未提交改动；没有提交、建立分支/worktree、部署、连接真实QQ或执行真实QQ写操作。

实际隔离 HTTP `/admin/api/catalog` 导出：**223规范动作、8别名、231可执行名称；181完整实现、42部分支持；部分支持展开47个名称、29个不同限制码；全目录37个非空reason**。完整实现项也可有资源预算说明，因此后两个数不相同。导出与Rust编译注册表逐项相等。

[完整运行时catalog](onebot-runtime-catalog.json) · [有效本地合同](onebot-local-extensions.json) · [Rust说明](ONEBOT11.md)

### 本轮完整补齐的本地行为

- 群/私聊/自动路由发送：解除独立发布后失效的bus104组合限制；保留输入顺序、上传与聊天发送分阶段回执。全动作超时保留已完成消息、资源、快捷操作结果；未知阶段不重放。
- 群申请三个读取动作：scope绑定查询、邀请卡片分页、删除后续取、with_metadata空页游标；审批和recall_poke保存一次性引用结果，取消/未知/重启后不重发。
- 表情回应：服务端游标跨调用续取，兼容旧数字偏移，不再每次重扫整个列表；get_msg_emoji_likes可指定emoji_ids，汇总失败保留已完成代码与续游标。
- 资料点赞：分页元数据、缺失字段标志、UID合法性/重复验证、并发4和15秒补全预算；不把点赞次数当人数，不把缺失分组当真实空分组。
- 三个群详情：缺失字段不填假值，详情优先、列表补齐；标准字段不可得明确失败。历史零条查询有not_queried和游标；消息媒体刷新失败明确refresh_error；转发保留群身份并拒绝冲突资源ID。
- 匿名接口、原始包、快捷操作：数字匿名事件ID不冒充CGI身份；匿名快捷回复/禁言按已知身份路由；raw生命周期命令连接前拒绝；快捷无效选项不空成功、部分成功保存真实回执。
- React延续动态catalog展示，新增previous_delivery/upload_batch_delivery提示；失败调用不自动重试。

**整体由“部分支持”升级为“完整支持”的规范动作：无。** 以上是已完成的本地实现与缺陷修复；42项仍有下表可验证的远端/协议/输入上下文边界，未为改变颜色而删除真实限制。

### 42项逐项核对

除表中专门测试外，每项均经隔离HTTP参数/离线边界验证；8个别名使用同一注册文档并比较真实响应。代码路径在 `crates/` 下；表中旧远端证据不被计为本轮实机验收。

| 规范动作（别名） | 限制码 | 本地实现/合成证据 | 保留原因 |
|---|---|---|---|
| `get_login_info` | `NICKNAME_REQUIRES_LOGIN_PROFILE` | onebot.rs Login；HTTP离线失败、不伪造昵称 | 空票据昵称回退本人资料；远端仍缺昵称时LOGIN_NICKNAME_UNAVAILABLE；需在线本人资料 |
| `send_msg` | `MULTI_BATCH_RECEIPTS_TEMP_SESSION_FILE_RESTRICTED` | file_upload::mixed_batches / preparation_failure；progress超时；HTTP路由拒绝 | 文件逐个发布，bus104组合旧限制已移除；临时会话文件没有可验证发布协议，多批返回真实多ID |
| `send_private_msg` | `TEMP_SESSION_FILES_REQUIRE_FRIEND_ROUTE` | file_upload分批/发布编码；core message/file_upload；HTTP显式路由拒绝 | 好友文件可用；临时会话文件未有协议，不能改走好友路由 |
| `send_group_msg` | `MULTI_BATCH_RECEIPTS_LEGACY_MEDIA_CONTEXT_REQUIRED` | file_upload::preparation_failure_distinguishes_chat_and_upload_delivery；有序分批；progress | bus102/104独立发布已补齐；多批非事务，旧媒体仍需匹配上下文和远端上传权限 |
| `get_msg` | `REMOTE_LOOKUP_REQUIRES_PEER_AND_QQ_SEQUENCE` | history::single；HTTP冲突参数；core history；resources::refresh_message 本次继续：可选群/私聊目标在本地索引查询同样校验；HTTP验证相同目标成功、错目标/错类型明确失败。 | 远端不能从任意本地ID反推QQ消息，需群/好友与QQ/NT序号；刷新失败显式refresh_error |
| `get_stranger_info` | `PROFILE_OPTIONAL_FIELDS_SERVER_DEPENDENT` | profile::stranger_defaults；core contacts/login_days；HTTP非法UIN | 隐私/资料服务决定可选字段；已实现标签、生日、等级、登录天数等可证字段，不造可见性 |
| `get_group_info` | `GROUP_DETAIL_EXTENSIONS_PARTIAL` | merge_group_detail合成；core/tests/partial_api_boundaries.rs；HTTP三个规范名 本次继续：group_info独立详情/补充列表并发查询；列表拒绝/超时不挡住完整详情，字段缺失仍明确失败。 | 缺失字段保留未知，详情覆盖列表；非成员缺标准字段明确失败，额外资料由远端可见性/协议决定 |
| `get_group_member_info` | `MEMBER_EXTENSIONS_PARTIAL` | onebot.rs member_row；profile UTC Q龄测试；HTTP群/成员ID边界 | 无法核实card_changeable/title_expire_time/unfriendly，省略而非伪造；成员资料有隐私边界 |
| `get_group_system_msg` | `PAGED_REQUESTS_WITH_RECEIVED_OWNER_INVITATION_CARDS` | requests游标/邀请删除续取测试；single_use取消；runtime durable claims；HTTP空终点 本次继续：双箱跨页失败保留已读数据/作用域游标，整页原子校验，UID补全15秒/并发4。 | 双箱及卡片可完整续取；收到的邀请仍依赖本地观测，审批需当前有效请求/远端权限 |
| `set_group_anonymous` | `LEGACY_ANONYMOUS_SERVICE_FIXED_VERSION_AVAILABILITY_UNVERIFIED` | legacy匿名开关编码、数字事件ID与flag区分、ACK缺失/拒绝；HTTP冲突flag | 本地编码/合同/错误语义可控部分已补齐；旧服务固定版本可用性、匿名身份、管理员权限需远端证据 |
| `set_group_anonymous_ban` | `LEGACY_ANONYMOUS_SERVICE_FIXED_VERSION_AVAILABILITY_UNVERIFIED` | legacy匿名开关编码、数字事件ID与flag区分、ACK缺失/拒绝；HTTP冲突flag | 本地编码/合同/错误语义可控部分已补齐；旧服务固定版本可用性、匿名身份、管理员权限需远端证据 |
| `set_group_add_request` | `PAGED_REQUESTS_WITH_RECEIVED_OWNER_INVITATION_CARDS` | requests游标/邀请删除续取测试；single_use取消；runtime durable claims；HTTP空终点 本次继续：共用scan整页校验和限时UID补全；没有调用任何真实审批。 | 双箱及卡片可完整续取；收到的邀请仍依赖本地观测，审批需当前有效请求/远端权限 |
| `recall_poke` | `OBSERVED_OWNER_POKE_GROUP_UID_FALLBACK_OPT_IN` | interactions召回身份；single_use取消后不重发；runtime claims跨owner；HTTP非法poke_id | 必须是当前owner已观测的自己戳一戳；群UID回退需显式选择，不合成撤回身份 |
| `get_group_msg_history` | `REMOTE_GROUP_HISTORY_CURSOR_12_WINDOWS_PER_CALL` | history游标/锚点/页大小；HTTP count=0元数据；core history 本次继续：后续页失败/全动作超时保留排序后的消息和首个未完成窗口游标。 | 每调用12窗口/200条，带续游标；保留范围、空洞和消息权限由远端决定 |
| `get_friend_msg_history` | `REMOTE_PRIVATE_HISTORY_CURSOR_12_PAGES_PER_CALL` | history游标/NT序号；HTTP count=0元数据；core history 本次继续：游标停滞在入索引前拒绝，失败检查点保留已校验页；游标绑定测试。 | 每调用12页/200条，漫游/NT窗口可续取；远端历史保留/账号权限不可本地保证 |
| `upload_forward_msg`（`upload_foward_msg`） | `FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS` | forward路由/节点/资源ID冲突；progress上传回执；HTTP5种上传发送名；core media_forward | 200节点/8层资源预算；旧媒体缺来源上下文明确失败，临时会话转发未有可靠协议 |
| `fetch_ptt_text`（`get_ptt_text`、`get_record_text`） | `PTT_INLINE_OR_SCOPED_CALLBACK_LIVE_UNVERIFIED` | core/tests/partial_api_boundaries.rs场景/nonce/ACK范围；HTTP三个名称同拒绝；interactions回调匹配 | 同步/回调已实现且绑定请求/媒体/连接；真实服务曾业务拒绝，本轮无实机可用性证据 |
| `get_group_ignored_notifies` | `FILTERED_REQUEST_PAGE_100_WITH_CURSOR` | requests绑定scope/双终点；HTTP两个名称空页metadata 本次继续：重复/畸形/停滞页不消耗位置；取消补全保留未知身份和已校验页。 | 每调用100条，可续取不截断；过滤请求可见性由远端/账号角色决定 |
| `get_group_ignore_add_request` | `FILTERED_REQUEST_PAGE_100_WITH_CURSOR` | requests绑定scope/双终点；HTTP两个名称空页metadata 本次继续：共用scan失败续取及取消测试；保持规范名对应返回投影。 | 每调用100条，可续取不截断；过滤请求可见性由远端/账号角色决定 |
| `forward_friend_single_msg` | `SOURCE_INDEX_AND_MEDIA_CONTEXT_REQUIRED` | forward::target_group/资源解析；HTTP两个名称显式路由冲突；共用有序发送 | 仍需当前owner原消息索引和可用媒体来源，不能伪造源消息或跨owner借资源 |
| `forward_group_single_msg` | `SOURCE_INDEX_AND_MEDIA_CONTEXT_REQUIRED` | forward::target_group/资源解析；HTTP两个名称显式路由冲突；共用有序发送 | 仍需当前owner原消息索引和可用媒体来源，不能伪造源消息或跨owner借资源 |
| `get_profile_like` | `LIKE_UID_PROFILE_LOOKUP_PAGED_MAX_100` | profile_like页大小/UID重复/identity；并发补全15秒预算；HTTP start+count边界 | 每组100人一页可继续；UID解析受远端隐私和资料服务影响，显式保留未解析状态 |
| `get_msg_emoji_likes` | `OBSERVED_OR_EXPLICIT_REACTION_CODES_ONLY` | interactions::reaction_summary_can_query_explicit_codes_without_inventing_discovery；reactions游标分页 本次继续：回应页原子校验，失败与超时保留用户、当前emoji_id/next_cursor和已完成代码。 | 显式emoji_ids补齐未观测代码查询，但没有可靠全量代码枚举，summary_complete=false |
| `get_recent_contact` | `INFO_SYNC_UNSUPPORTED_SESSION_TYPES` | owner_actions参数测试；runtime recent_contacts快照/原子性；HTTP零条及local_only | 当前仅InfoSync首屏与本地索引；未知会话类型/缺身份占位计跳过数，不声明全量联系人 |
| `_set_model_show` | `LEGACY_VIP_MODEL_DESKTOP_EMPTY_IMEI_UNVERIFIED` | legacy::model_write_uses_owner_desktop_identity_and_checks_remote_result；HTTP空model | 桌面空IMEI编码与缺失/拒绝回执明确；旧VIP服务固定版本可用性未实机验证 |
| `create_collection` | `COLLECTION_LINK_LOCATION_OTHER_CONTENT_UNRESTORED` | collection owner/操作/ACK/uint64回执合成；写入超时unknown；HTTP未知type | 仅链接和位置有可核实编码；其他富媒体收藏协议未还原，不能假成功 |
| `get_group_info_ex` | `GROUP_DETAIL_EXTENSIONS_PARTIAL` | merge_group_detail合成；core/tests/partial_api_boundaries.rs；HTTP三个规范名 本次继续：与get_group_info同handler，列表拒绝/超时及缺字段合成测试。 | 缺失字段保留未知，详情覆盖列表；非成员缺标准字段明确失败，额外资料由远端可见性/协议决定 |
| `get_group_detail_info` | `GROUP_DETAIL_EXTENSIONS_PARTIAL` | merge_group_detail合成；core/tests/partial_api_boundaries.rs；HTTP三个规范名 本次继续：与get_group_info同handler，列表拒绝/超时及缺字段合成测试。 | 缺失字段保留未知，详情覆盖列表；非成员缺标准字段明确失败，额外资料由远端可见性/协议决定 |
| `send_forward_msg` | `FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS` | forward路由/节点/资源ID冲突；progress上传回执；HTTP5种上传发送名；core media_forward | 200节点/8层资源预算；旧媒体缺来源上下文明确失败，临时会话转发未有可靠协议 |
| `send_group_forward_msg` | `FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS` | forward路由/节点/资源ID冲突；progress上传回执；HTTP5种上传发送名；core media_forward | 200节点/8层资源预算；旧媒体缺来源上下文明确失败，临时会话转发未有可靠协议 |
| `send_private_forward_msg` | `FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS` | forward路由/节点/资源ID冲突；progress上传回执；HTTP5种上传发送名；core media_forward | 200节点/8层资源预算；旧媒体缺来源上下文明确失败，临时会话转发未有可靠协议 |
| `get_forward_msg` | `FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS` | forward路由/节点/资源ID冲突；progress上传回执；HTTP5种上传发送名；core media_forward | 200节点/8层资源预算；旧媒体缺来源上下文明确失败，临时会话转发未有可靠协议 |
| `send_packet`（`.send_packet`） | `LIFECYCLE_COMMANDS_REQUIRE_OWNER` | packet_parameters；HTTP send_packet/.send_packet；core sso_channel取消/身份/seq | 登录/维护/O3/InfoSync归专门生命周期；raw拒绝SSO_LIFECYCLE_COMMAND，两种rsp都等待同次回包 |
| `send_flash_msg` | `FILESET_SHARE_NO_MESSAGE_ID` | flash::accepted_flash_share_requires_the_exact_destination_and_never_invents_id；HTTP双目标拒绝 | 远端分享回执没有普通消息ID；0仅哨兵且message_id_available=false，不能伪造 |
| `get_qzone_feeds` | `SCOPED_HTML_UNKNOWN_VARIANTS_WITH_CONTINUATION` | feed_content结构化作用域；qzone_feeds时钟不算游标推进；HTTP count边界 | 未知动态HTML变体/正文完整性不可推断；保留原始html与null、继续游标 |
| `send_qzone_msg` | `QZONE_NORMALIZED_IMAGES_OTHER_MEDIA_UNRESTORED` | qzone图片/权限与评论缺回执测试；HTTP非法图片和回复配对 | 图文路径已有编码；其他媒体/楼中楼图片仍缺协议，远端空间权限不可保证 |
| `set_qzone_msg_right` | `QZONE_UPDATE_TEXT_IMAGES_ONLY` | qzone::permission_update_preserves_whitespace_and_rejects_unsupported_media；HTTP目标UIN | 仅可无损重建文字和图片；其他richtype返回QZONE_UPDATE_RICHTYPE_UNSUPPORTED |
| `comment_qzone` | `QZONE_NORMALIZED_IMAGES_OTHER_MEDIA_UNRESTORED` | qzone图片/权限与评论缺回执测试；HTTP非法图片和回复配对 | 图文路径已有编码；其他媒体/楼中楼图片仍缺协议，远端空间权限不可保证 |
| `download_file_stream` | `REMOTE_MEDIA_REFRESH_AND_BOUNDED_STREAM` | HTTP三个流各成功分块与SHA失败；resources前置校验；HTTP强ETag续传 | 当前owner句柄/URL/缓存媒体、1.5GiB预算；旧媒体上下文/远端资源可用性仍受限，不开放任意本地路径 |
| `download_file_image_stream` | `REMOTE_MEDIA_REFRESH_AND_BOUNDED_STREAM` | HTTP三个流各成功分块与SHA失败；resources前置校验；HTTP强ETag续传 | 当前owner句柄/URL/缓存媒体、1.5GiB预算；旧媒体上下文/远端资源可用性仍受限，不开放任意本地路径 |
| `download_file_record_stream` | `REMOTE_MEDIA_REFRESH_AND_BOUNDED_STREAM` | HTTP三个流各成功分块与SHA失败；resources前置校验；HTTP强ETag续传 | 当前owner句柄/URL/缓存媒体、1.5GiB预算；旧媒体上下文/远端资源可用性仍受限，不开放任意本地路径 |
| `.handle_quick_operation`（`.handle_quick_operation_async`） | `INDEXED_MESSAGE_AND_TEMP_FILE_REPLY_LIMITATIONS` | quick路由/request预检/结果保存；HTTP两个名称；single_use审批；progress超时 | 必须匹配owner索引；匿名踢人unsupported、临时会话文件无协议；各操作不是事务 |

### 实际别名

- `upload_forward_msg`：`upload_foward_msg`。
- `fetch_ptt_text`：`get_ptt_text`、`get_record_text`。
- `get_rkey`：`nc_get_rkey`。
- `ocr_image`：`.ocr_image`。
- `set_group_sign`：`send_group_sign`。
- `send_packet`：`.send_packet`。
- `.handle_quick_operation`：`.handle_quick_operation_async`。

### 验证结果

| 检查命令 | 本轮最终结果 |
|---|---|
| `cargo fmt --check` | 失败；仅3个既有文件，内容哈希与开始时完全相同：`crates/core/src/sso.rs`、`crates/server/src/lib.rs`、`crates/server/tests/http.rs`。没有本轮新增格式失败。 |
| 本轮Rust文件 `rustfmt --check --edition 2024 --config skip_children=true` | 22个文件全部通过；不递归格式化无关模块。 |
| `cargo test --locked -p tong-server` | 最终合同重新编译后68项通过（58个单元测试、10个集成测试）；包含实际HTTP catalog与编译注册表逐项相等、全别名响应和三种流式SHA校验。 |
| `cargo test --locked -p tong-runtime` | 35项通过，包含一次性引用持久化、跨owner及既有签名/会话回归。 |
| `cargo test --locked -p tong-core` | 81项通过，包含群详情缺失/零值、转写场景/nonce/ACK范围和已有消息/媒体/历史边界。 |
| `npm run typecheck --prefix web` | 通过。 |
| `npm test --prefix web` | 6个测试文件，52项通过。 |
| `npm run build --prefix web` | 通过，含typecheck与Vite构建。 |
| `cargo build --locked --release -p tong-server` | 通过；最终合同重编译成功，release产物仅构建，未启动或部署。 |
| HTTP / 编译注册表 / 导出文件一致性 | 最终逐项一致；223规范动作、8别名、42部分支持动作和29个对应限制码均已重新核对。 |

测试中新增用例暴露过临时目录不符合.private约束、流式空分隔行解析、旧资源ID优先级断言，以及转发预检顺序；均已修正。运行的仅是临时隔离账号和回环服务，没有真实QQ写入。没有利用删除测试或放松失败断言取得通过。

格式基线在开始修改前已记录：cargo fmt --check原有失败仅core/src/sso.rs、server/src/lib.rs、server/tests/http.rs，未为消除这些既有差异而覆盖文件。只对本轮Rust文件执行rustfmt --check --config skip_children=true。

真实QQ探针本轮未执行：临时环境未提供账号目录与Tong.sign token。没有读写真实凭据文件；没有改动Tong.sign适配或恢复旧.NET/旧管理API。

### 本轮改动范围与复查

以开工文件哈希为基线，本轮修改17个已有Rust文件、新增5个Rust模块/测试：`onebot/reactions.rs`、`onebot/progress.rs`、`onebot/single_use.rs`、`runtime/src/messages/operations.rs`、`core/tests/partial_api_boundaries.rs`。更新3份说明及本地合同，新增实际catalog导出；React仅扩展Debug结果判断、响应类型及对应测试。Rust目录开工时即整体未跟踪，未暂存或提交。

Git最终仍为master，仅原项目一个worktree，暂存区为空。未修改.NET、部署脚本或Tong.sign生命周期代码；未启动生产Bot、未部署、未发送/撤回真实消息、未审批真实申请或修改QQ/群/空间设置。既有其他未提交改动保留。

## 2026-12-05 继续完善：读取失败续取与会话校验

此节记录用户再次要求继续后的独立增量，开工基线包含上节全部实现。本次修改8个已有Rust文件并新增 `crates/server/src/onebot/group_info.rs`；不重写上一轮的发送、审批、Tong.sign、React改动。当前仍为master；没有提交、分支/worktree、生产服务或QQ业务写入。

### 新增实现

- 回应查询（`fetch_emoji_like`、`get_emoji_likes`，及部分支持的 `get_msg_emoji_likes`）：整页解析、唯一身份和游标检查通过后才加入结果；第二页网络失败、超量页、重复或循环游标不会丢失第一页，也不返回失败页的一部分。失败信封保留 `data`、`next_cursor`、`emoji_id`；首请求失败保留合法起点/旧数字偏移。汇总全动作超时保留 `completed_reactions`。
- 群申请三个读取入口：提取可注入合成对端的扫描器，普通箱完成后过滤箱失败仍保留普通箱终点和过滤箱起点。整页验证后才推进；显式 `end=0` 却没有下一位置返回 `REQUEST_CURSOR_STALLED`。UID补全并发4、每页15秒预算，取消/超时仍返回有效页及unknown身份。错误游标继续绑定scope/cards，数据位于 `data.items`。
- 群/私聊历史：后续页失败或外层超时保留已完成页，顶层及 `data.next_cursor` 指向首个未完成窗口；返回 `source=qq`、`partial=true`。私聊漫游停滞游标在写入本地索引前拒绝。恢复需调用者显式发起下一次读取。
- `get_msg`：本地索引查询也校验可选 `group_id`/`user_id`，包含自己发送的私聊消息。错目标或错会话类型返回 `1400/MESSAGE_TARGET_MISMATCH`；双目标、零值、非法类型返回 `INVALID_PARAMS`。校验先于媒体刷新。
- 三个群详情入口：详情与群列表独立并发读取；补充列表最多等待10秒。列表业务拒绝或超时不阻断字段完整的详情，返回 `group_list_available=false` 和 `group_list_error`；未取得的扩展字段省略。详情自身被拒绝或标准字段不足仍失败，后者 `data.detail` 保留实际字段。
- 通用读取检查点：普通错误和300秒外层超时均保存最近一次完整页；每个调用独立隔离。原有写操作回执、unknown语义和一次性引用规则保留。

### 仍然部分支持

**没有将任何规范动作整体升级为完整支持。** 上方42项表已补充本次证据；其限制码仍逐项对应真实协议/权限/上下文边界。回应代码全量发现、InfoSync非首屏会话、旧匿名/VIP服务可用性、语音转写实机证据、临时会话文件、缺来源上下文媒体等限制均未删除。8个别名继续共用规范名handler与合同。

本次没有真实QQ只读探针：当前临时环境没有已有账号目录和Tong.sign token。未读取真实凭据文件或选择其他账号；历史扫码结果不作为本次验收。

### 合同与管理台

更新12项有效本地合同，保留参考合同来源。React管理台已动态读取catalog的coverage/reason/aliases、参数和返回schema，并完整展示失败信封JSON；本次新增字段无需新增页面状态或重试逻辑。前端源码未改动，既有52项测试重新验证。最终HTTP catalog及检查结果见本节后续验证记录。

### 本次最终验证

实际隔离HTTP `/admin/api/catalog` 与编译注册表逐项相等，已覆盖更新的 [完整导出](onebot-runtime-catalog.json)。**223规范动作、8别名、231名称，181完整、42部分；部分支持展开47名称、29种限制码，全目录37种非空reason。** 对比开工重新导出的catalog，仅12项有效合同变化，规范名、别名、handler分类、coverage和reason均逐项不变。上方42项表的动作与限制码已用实际导出逐行校验。

| 检查 | 本次结果 |
|---|---|
| `cargo fmt --check` | 失败，仅既有 `crates/core/src/sso.rs`、`crates/server/src/lib.rs`、`crates/server/tests/http.rs`；三文件与本次开工哈希一致。 |
| 仅本次修改Rust文件的 `rustfmt --check --edition 2024 --config skip_children=true` | 9文件全部通过（8个已有文件与1个新模块）；没有新增格式失败。 |
| `cargo test --locked -p tong-server` | 78项通过：68单元+10集成；较开工新增10个单元测试，已有HTTP测试追加6种本地get_msg目标验证；所有部分支持动作/别名边界及实际catalog一致性重新通过。 |
| `cargo test --locked -p tong-runtime` | 35项通过。 |
| `cargo test --locked -p tong-core` | 81项通过。 |
| `npm run typecheck --prefix web` | 通过。 |
| `npm test --prefix web` | 52项通过，6测试文件。 |
| `npm run build --prefix web` | 通过。 |
| `cargo build --locked --release -p tong-server` | 通过，114.4秒；仅生成release产物，未启动或部署。 |
| 最终差异检查 | `git diff --check`通过；本次9个Rust文件及合同/文档无行尾空白；HEAD保持开工值，master、暂存区空、仅原项目1个worktree。 |

本次变更共14个文件：8个已有Rust文件、1个新Rust模块、3份说明、1份本地合同和1份实际catalog导出。基线中其余文件内容哈希未变，包括React源码/测试及3个既有格式失败文件。未执行commit、stage、branch/worktree创建、部署、生产服务启动或真实QQ写请求。

管理台同时展示返回文字合同与结构schema；完整支持动作的reason和别名仍显示。53项React测试包括状态、运行条件、别名及文字合同可见性；失败JSON保留数据和回执，不自动重试。

</details>
