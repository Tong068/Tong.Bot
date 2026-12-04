# Tong.Bot 协议运行时

`RuntimeManager(IInstanceStore, IEventSink, ClientSettings)` 实现 `IRuntimeManager`。只支持 LinuxQQ `linux-x64-3.2.35-54395` 与 MacQQ `macos-x64-7.0.3-54395`，通过独立 Tong.sign 服务取得签名；不启动 QQ、不注入、不导入 Milky 应用。四个 vendored 项目及工作树来源见 [lagrange-provenance.md](lagrange-provenance.md)。

## 生命周期及可观测状态

启动先验证 `/api/tong/v1/capabilities` 的精确 profile 与 `full_lifecycle`，以及 `/healthz` 的 `security_sources_available`。Mac 另校验 `macos-fixed-no-hit-v1`、revision 1；SDK create 回执再次校验 profile、QUA、policy、GUID。未配置 sign、缺少 token 或宿主能力不足均明确失败，不产生模拟在线状态。

每次启动/恢复建立新 BotContext 与 sign context。Linux 使用显式登录操作及原始正文绑定，Mac 使用独立 SDK API；已有 A1 走真实 EasyLogin，无票据走二维码获取与轮询，拒绝的恢复不偷偷回退为新扫码。二维码只由 `GetQrAsync` 返回，不进日志。登录最长三分钟，停止会取消并等待登录任务，不留后台登录写票据。

在 context 创建回调中 `POST /api/tong/v1/instances`，只发送名称、profile、context_id，使用**服务返回的 instance_id**。心跳读取当前 context generation/connection_generation，递增 event_seq；登录阶段 `connected`，真实 QQ 登录及 InfoSync 成功后才 `online` 并携带十进制 account；停止 `disconnected`，注销 `logged_out`。服务给出的 heartbeat_seconds 经合法性验证后原值使用。HTTP 重试保留相同正文、event_seq 和幂等键。服务重启/租约错误明确失败，后续显式启动创建新上下文和登记。

`Connected` 来源真实 socket；`Online` 来源 QQ 登录、注册及连接状态；`TokenReady` 来源当前身份的认证 token（Linux Rust `Valid { ... }`，Mac `token_ready`）；`SignHealthy` 来源当前上下文读取和 Unknown 状态，不能代替 QQ 在线。登录期间也刷新签名状态。

每实例的旧 SDK 自动重连关闭，由 runtime 限制最多三次断线恢复（2/4/8 秒退避），每次先关闭旧 context，再用保存的 A1 新建和认证。被踢、登录拒绝、签名错误终止并给出固定错误码；不会无限重登、重放未知业务消息。

重连诊断补丁：三次预算也覆盖恢复登录阶段的临时 QQ 传输失败；HTTP sign Unknown、身份不匹配、登录拒绝仍不自动重试，业务 Invoke 永不自动重放。每类 QQ 心跳仅允许一个在途请求，失败只能关闭该请求起始连接代次，避免迟到失败关闭替换 socket。`protocol.transport` 只输出固定 code/phase、attempt、expected_connection/actual_connection 和 connected/identity_matches/account_matches/cancelled，不记录账号、命令、地址、正文或凭据；`runtime.reconnect` 输出恢复重试原因。已用回环测试重现“旧心跳等待发送锁→断开→新 socket→旧回调失败”，确认新 socket 保持连接且旧字节未发送；本轮实机已验证首次恢复遇到临时传输失败后仍能在预算内免扫码恢复，详见验证记录。

`StopAsync(logout:false)` 断开并保存票据，`logout:true` 先报告 logged_out、尝试 QQ unregister，再关闭 owner 并清空本地票据；远端注销失败保留 `qq_logout_unconfirmed`，不声称已撤销所有远端会话。新建 Mac GUID 与 device label 绑定在首个 QQ 包前持久保存，即使 QR 后续失败也保留绑定。

停止先使当前 run 失效，旧事件闭包不能再发业务事件或保存状态；整个关闭等待正在执行的 Invoke、登录、协议请求、服务端包处理和 Linux 迟到回调。工作任务在取消时不会等待 Stop 持有的生命周期锁。存储写入合并最新 DisplayName；变更设备/导入必须通过管理层的停止流程。直接并发修改存储票据不属于 runtime 支持的调用约定。

`SnapshotAsync` 对活动实例必须显式 `stopSource=true`；否则 `snapshot_requires_stop`。先完成停止排空，再读取存储，不序列化活动对象；清理未确认时拒绝快照 `snapshot_cleanup_unconfirmed`。票据为 17 个显式 WLoginSigs byte 字段、UIN/UID/nickname，数组逐一复制；不含 `State`、ECDH/session、PsKey、sign token、句柄、pump 或网络对象。进程崩溃只能恢复上一次已持久化票据。

## 安全与 O3

Linux 每个 provider 唯一一秒只读状态 pump，安全获取由 semaphore 串行，O3 只在 queued/due 提示后 `prepare_report`。report command/body/signature 按服务原值发送，绑定 connection/sequence/uin；保留非零 SSO retcode 的实际正文长度。超时和不确定发送按 `unknown` 完成，迟到/重复响应隔离，不重放。报告发送与 connect/cancel/SDK 初始化/close 等生命周期动作串行。

Mac 保留唯一 provider refresh loop，按 `security_ready`/`report_ready` 拉取 SDK 请求；身份变更及连接 reset 隔离旧 handle，GUID 不由客户端替换。SDK 的报告周期与租约心跳无关。两套实现的 HTTP 504 和丢响应均使用原幂等键对账；恢复到的签名或 prepare 响应不授权再次发送 QQ 包。通用 sign 禁止伪造 `trpc.o3.*` 请求。

## 设备字段

名称和型号来自存储，runtime 不重新随机生成；均限制为最多 64 UTF-8 字节。Linux 默认由 DeviceFactory 生成相同的 `Tong-xxxx` Name/Model。实际映射：

| 本地字段 | 实际 QQ 字段 |
| --- | --- |
| Device.Name | BotKeystore.DeviceName → NTLoginClientInfo.DeviceName、二维码 DevName、登录 TLV 设备名、InfoSync DeviceInfo.DevName |
| Device.Model | 新增 BotKeystore.DeviceModel → PC InfoSync DeviceInfo.DevType |
| profile 平台 | NTLoginClientInfo.DeviceType 仍为 Linux/Mac；不能把平台字段改成型号 |
| Mac Model | 固定 `Macmini8,1`，匹配 sign SDK 的固定设备模型 |

参考 adapter 曾在 Mac 初始化硬写 `DeviceName = "Macmini8,1"`，本地补丁改写独立 `DeviceModel`，保留存储名称；Mac 固定型号不冒称可自定义。QQ 客户端 UI 如何显示这些真实字段由 QQ 决定，不保证其设备列表一定展示全部名称/型号。

## OneBot 与日志

运行时可调用：get_login_info、get_status、get_version_info、get_friend_list、get_group_list、get_group_info、get_group_member_list、get_group_member_info、get_stranger_info、send_private_msg、send_group_msg、send_msg、get_msg、delete_msg。外层 transport/参数校验的实际开放清单见 [onebot-v11.md](onebot-v11.md)；不存在的 action 返回明确 unsupported。

发送支持 text、at（含 all）、face（普通表情）、reply、image。image 只允许 `base64://` 且解码后 ≤512 KiB 的 PNG/JPEG/GIF/WebP，拒绝 URL、本机路径和未知格式，不引入任意文件读取或 SSRF。reply 必须命中本次运行、同会话消息索引。字符串作为纯文本；未转为数组的 CQ 字符串在 auto_escape=false 时明确拒绝。大表情、转发、文件、语音、视频发送及未实现的请求批准动作明确失败。

本次运行的消息索引最多 2048 条，OneBot message_id 是有界本地整数，映射真实 QQ sender/peer/sequence；重启后旧 ID 无效。get_msg/delete_msg/reply 只能使用仍在缓存中的消息，不伪造远程查询。发送返回真实 QQ SendMessage 响应后分配 ID；超时不重发。收包回显和发送结果复用 ID，并去重 QQ 日志；自己发送的回显标记 out / message_sent。

接收转换 text/at/face/reply/image/record/video/json；未知实体保留可读 `[未支持消息段:类型]` 并带 `unsupported_segments`。未缓存 reply 明确标记。通知涵盖群增减、群/好友撤回、戳一戳；请求涵盖好友申请、待处理的入群/邀请，保留真实账号、群、sequence/flag、comment/filter。当前请求批准不实现，带 `approval_supported=false`；未缓存撤回 message_id 为 null 并保留 qq_sequence，不编造关联 ID。

全部事件交给 IEventSink。QQ 日志包括真实消息和固定生命周期信息；优先群名片/好友备注，名称过滤控制字符，缺失回退数字 ID，媒体使用可读摘要。原始 BotLogEvent 正文、异常全文、QR URL、登录票据、签名和协议包不进入事件日志，只允许固定类别/受限错误码。通知和请求内容属于 QQ 业务数据，按 EventHub 的内存保留策略处理。

## 验证边界

2026-12-04：完整项目曾编译通过；重连诊断版本的独立适配器验证 58 项加 8/8 新签名契约通过，含真实回环 HTTP/SSO、Linux O3(-7) 保留两字节 body、HTTP 504 Unknown；详细记录见 [sign-validation.md](sign-validation.md)。`third_party/Lagrange/runtime-selfcheck` 独立编译 runtime，17 项通过，涵盖票据深拷贝、设备分离、无 sign 拒绝、停止/注销、Stop 等待 worker 的死锁回归、重试分类及旧心跳不能关闭替换连接。上述独立构建均为 0 warning / 0 error；本次仅更新文档和哈希记录，沿用已完成结果，未重跑测试或构建。

主代理本轮实机报告（本 runtime 代理未访问真实服务/扫码/发消息）：Mac 扫码、QQ online、tokenReady、指定测试群文本/face 发送、另一人入站及 QQ push 回显通过；同一 sign 服务下导出停止源 → 新独立发布/数据目录导入 → 无需扫码恢复 online/tokenReady/signHealthy 通过；迁移账号 image+reply 发送返回真实 ok/message_id。Linux 冷启动连接与取 QR 后主动停止通过，未扫码，不能写成 Linux 在线验收。

Mac 受控断线复测通过（主代理执行并报告，2026-12-04 UTC）：12:14:11 仅强制断开该进程的 QQ TCP；attempt 1 进入 restoring 后出现 `QQ_SOCKET_RECEIVE_FAILED`，诊断为 expected_connection=actual_connection=1、identity_matches/account_matches=true；随后 `runtime.reconnect` 原因为 `TONG_MAC_CONNECTION_REQUIRED`。第二次退避后于 12:14:27 恢复 online，全程无需扫码；最终 connected、online、tokenReady、signHealthy 均为 true。首次恢复尝试属于可恢复的 transport transient，并非身份或账号不匹配，不能依据泛化的 connection/identity 错误码判为身份错误。此前同版本初次恢复失败、约两分钟后手动 Start 恢复成功，也未显示票据永久失效。底层 socket 接收失败的具体诱因尚未定位；本次验证的是有界自动恢复能力，不声称已查明接收失败根因。

实机证据对应主代理当时的独立发布版本；不扩展为跨 sign 服务迁移、Linux 在线、长期反复重连或所有消息段验收。代码保持冻结，本次仅补记文档与源码哈希。
