# Linux / Mac QQ 协议支持

## 2026-12-08 PM2 消息与 OneBot 排查

读取运行中的 Linux 服务日志和账号 SQLite 消息索引（只读）。两个在线实例均为 `macos-x64-7.0.3-54395`，当前进程的注册、D2 心跳和普通消息收发均成功。已保存的近期消息中，字段 `9` 是 `[未解析消息]` 的主要原因；启动的 `UNKNOWN_ACTION` 至少有一次来自机器人框架调用 `get_guild_service_profile`，该频道接口未实现。未知接口继续返回失败，但日志现在显示实际合法 action 名并使用 WARN，普通执行失败仍为 ERROR。

IDA 对象为 MacQQ 7.0.3 构建 54395 的 `wrapper.node`，SHA-256：`0e4394e79de45ae6a9fef3c1c5cf99a22d91b1ae4c95e435f2f2f118b1c47738`。

- `MsgSyncWorker::OnMSFPush`（`0xe3da5e`）把 `trpc.msg.register_proxy.RegisterProxy.PushParams` 分派到 `HandlePushParamInfo`（`0xe3dbda`）。后者读取字段 3 的序号和字段 4 的设备行；行字段 1 为实例 ID，2 为客户端类型，3 为状态，11 为设备名，原生列表包括状态 1/2。12 月 8 日 18:42 线上二次排查纠正了首版的限制：PushParams 序号可缺省/为零，原生客户端仅记录它；不能当作必填请求 nonce。初始广播可直接填充缓存；强刷订阅当前连接的新快照，有非零序号时才匹配请求，直接 SsoInfoSync ACK 仍严格匹配。缺失推送不能伪装为空列表。
- `MsgSyncMgr::OnRecvSysMsg`（`0xe348f2`）读取 0x210/349 设备变化消息：字段 2 的实例 ID 写入内部属性 41495；原实现误取字段 1 的应用 ID。`DecodeOnLineDev`（`0x423913`）确认公共设备 ID 使用属性 41495。
- `0xf70026 → 0xf74912` 构造并发送 SsoPushAck，正文字段 1 为推送 cookie，携带原推送上下文。ICQQ 兼容实现 `onlinepush.js::NTMsgListener` 同样使用 `writeUni` 并回传 reserve tag23 的 trans_info。现改用有界单向写入，保留部分写入失败时关闭连接的规则，不再等 15 秒后误报 `REQUEST_TIMEOUT`。写出成功不生成服务端接受回执。
- `ElemFlags2` 的字段 9 定义由本机 NapCat `packet/transformer/proto/message/element.ts` 与 `QQ-Network-Protocol/protocol/tencent_p2156im.proto` 交叉确认。只将合法 protobuf 元数据排除在正文外；畸形字段、未知字段和未展开长消息仍保留不完整标记。
- 群撤回 0x2dc/17 和私聊撤回 0x210/138、139 依据本机 Mac 参考客户端的 `GroupRecallMessageProcessor`、`FriendRecallMessageProcessor` 及对应 DTO 接入。消息 ID 仅从当前账号、会话、作者及实际 QQ 序号匹配；群撤回进一步匹配提供的时间和 random。未命中索引的通知明确携带 `message_id_available=false`，重复推送不重复上报。

回归覆盖客户端元数据、未知内容保留、ACK 无回复及迟到回复、PushParams 传输分派、真实 Account Mac 回环中推送先于注册回复、空快照缓存和重连隔离、撤回索引隔离。测试消息和对端均为合成数据。此排查没有发送真实群聊/私聊测试消息；修复版的真实 QQ 行为须在替换线上程序后验收，不能把回环测试写成线上验收。

二次排查还发现 0x210/39 是资料/联系人同步：按 ICQQ 验证的操作码使账号缓存失效，其他操作保留数字诊断；0x210/38 是群应用未读数/应用列表状态同步，无 OneBot v11 对应事件。ConfigPushSvc 原来不区分类型一律报“服务器列表未支持”；现按有界 TARS/JCE 解码并发送单向 PushResp，保留当前固定域名接入及按需上传配置，不声称应用了动态配置。回执由独立 ICQQ 编码器生成合成样本比对；Mac 原生参考入口为 `0x2b34a00`，回执结构为 `0x2b36440`。群撤回允许控制推送省略聊天路由、时间和操作人；缺省时间采用接收时间。剩余字段 37 图片记录只保存了解码后的消息，不能反推原始标志，增加仅含字段编号、wire、长度及 longTextFlag/residLength 的诊断，不输出资源 ID 或原文。

19:01 第二轮程序上线后，两个 Mac 账号均完成注册及 D2 心跳，未再出现 SYNC_NONCE_INVALID、ONLINE_CLIENT_REFRESH_TIMEOUT、CONFIG_PUSH_SERVER_LIST_UNSUPPORTED。0x210/39 剩余推送为操作码 214，紧随框架 `_set_model_show`；IDA `0x162ab48` 证实原生 Mac 也将此码记为未实现，不生成消息事件。兼容处理为资料缓存失效并记 DEBUG，不假造设备信息或 OneBot 通知。

19:06 自然收到的图片诊断为 GeneralFlags 字段 37、longTextFlag=2、residLength=64。IDA `multi_msg_codec::DecodeSvrMsg`（`0xee974c`）明确仅在字段 6 等于 1 时进入长消息分支，本机 ICQQ parser 同样仅展开 flag=1。第三轮据此将合法 flag=2 视为附随元数据；flag=1、未知标志和畸形字段继续显示未解析。19:04 用户手动群撤回已收到完整正文；第三轮兼容空 Group 路由结构，同时保留正文群号双重匹配和存在的路由群号校验，作者/操作人错误另给独立错误码。部署后的撤回仍需实收验证。

19:19 第三轮部署后两个账号完成注册/D2，19:19:56 新图片完整解析。用户再次手动撤回后，当前账号 SQLite 新增一条具有撤回专属标识格式的去重记录，未再出现 MESSAGE_FORMAT；记录写入位于作者解析和事件构造之后，未直接观察下游框架的接收回执。字段 53 的未知扩展与字段 45 引用预览已增加有界的纯数字子类型/错误码诊断，未知正文继续保留不完整标记。

19:22 又收到 type=33 的 PROTO_WIRE_UNSUPPORTED。对照 Lagrange `GroupMemberIncreaseProcessor` / `GroupMemberDecreaseProcessor` 与 `GroupChange`，发现当前入群/退群共用的代码把入群通知字段 5 的直接 UID 错当成踢人通知的两层 protobuf。第四轮按通知类型分别解析，缺省/空操作人允许为空，主动离群采用成员本人；不会猜测未知 UID 的 QQ 号。新增回归覆盖批准/邀请入群、踢人/被踢、离群及混用格式拒绝。

2026-12-06。本页的“已接线”表示 Tong.Bot 对应客户端路径已实现且有本地合成测试；不表示真实 QQ 登录、消息送达或所有 OneBot API 的 Mac 实机验收。本轮已获授权在本地使用现有 Mac 实例执行真实验收，各阶段的实际结果见 [验证记录](validation.md)，不将历史合成测试作为真实成功证据。未进行生产部署。

## 固定身份与宿主

| 项目 | Linux QQ | Mac QQ |
| --- | --- | --- |
| profile | linux-x64-3.2.35-54395 | macos-x64-7.0.3-54395 |
| 客户端版本 / QUA | 3.2.35-54395 / V1_LNX_NQ_3.2.35_54395_GW_B | 7.0.3-54395 / V1_MAC_NQ_7.0.3_54395_GW_B |
| AppId / SubAppId | 1600001615 / 537403759 | 1600001602 / 537403747 |
| QR SSO version / WtLogin app-client version | 19 / 13172，保持既有编码 | 5 / 13172；54395 是构建号 |
| NT 平台 / OS / kernel | 7 / Linux / Linux，保持既有请求 | 5 / Mac / 22.6.0（模拟设备 Darwin） |
| 签名 | 48 字节 | 按 Mac 短表与 short_mode 验证 28 / 96 字节结构；SDK feature2 关闭时透传空 sign |
| Tong.sign 生命周期 | /api/tong/v1/contexts，generation/action envelope | /api/tong/macos/v1/contexts，flat action、opaque handle |
| Tong.sign 宿主 | 完整安全/O3 要求 Linux x64 | Linux x64；其他宿主明确拒绝 |

Bot 是 TCP/HTTP 客户端，不加载 Mac 原生组件。其宿主与 QQ profile、Tong.sign 宿主独立：Linux 容器仍是项目部署基线，本次客户端在 Windows x64 本地构建及回环验证；本次未另行验证 Linux 容器运行。创建页显示 QQ 协议版本，能力页分别标注两个宿主。能力是远端声明，不是远程证明，也不是 QQ 在线状态。

参考来源为 Tong.sign 六份指定文档及当前 DTO/routes/owner，补充本机 Lagrange.Core 的固定 Mac profile、WtLogin、NTLogin、SSO 和 InfoSync 编码。读取时的文件 SHA-256 与仓库 HEAD 在 [来源清单](mac-profile-sources.json)。没有修改 Tong.sign，未引入旧 SnowLuma HTTP 协议或自动降级。

Mac OICQ 外层头通过实际运行参考 `WtLogin.BuildPacket` 核对：内部 sequence 为 0，方法 0x87，保留 dword 0、type 2/short 0、**ushort app-client version 13172**、dword retry 0；app-client version 位于偏移 22–23，ECDH 头位于 28，密文从偏移 **75** 开始。QR TLV 0x1D 的 version 为 **byte**，完整 TLV 值 10 字节。QR TLV 中的 SSO version 5 不写入外层头。此前把泛型 Write 的参数误判为 int，造成两字节错位，已纠正。参考集成检查从偏移 20 读取 int32，实际读到 short 0 + ushort 13172，与构造器并不矛盾。

跨语言基准由参考客户端真实构造器生成，位于 `crates/core/tests/fixtures/mac-lagrange-wire.json`；复现方式见 [参考构造器测试](../scripts/mac-reference/README.md)。ECDH 公钥/共享密钥、完整 QR/轮询正文、A1 全部 TLV 及解密后的设备字段、SSO 安全/报告/登录/Alive 均与 Rust 实现交叉比较。Mac 冷 SSO 显式写入空 UID；A1 外层账号与扫码确认后的 OICQ 账号一致，不再固定为 0。LuckyLilliaBot 的本机插件 profile 为 7.0.0-52194，与当前固定版本不同，未混入其 SSO 常量。

Mac OICQ 回包独立解释偏移 13–15 的 flag、encryptType、state，不要求三个字节全零。encryptType=0 使用原共享密钥，state=180 时使用本次登录请求携带的随机密钥；encryptType=4 先用共享密钥解外层，再验证其中 SEC1 公钥并用本次私钥派生内层密钥。压缩与非压缩公钥均验证坐标范围、曲线方程和非无穷远点。请求头与响应头不能混用；长度、版本、command、seq、uin 和尾标记仍严格检查。Linux 保持原响应条件。

Mac QR 解析 D1 的 DevInfo/URL/QrSig/GenInfo，按长度读取扩展 TLV，并拒绝重复、越界或尾随数据。响应中的保留区、flag/retry/version/seq/uin 是元数据，不强制回显请求常量。Mac 不依赖 Linux 时间 TLV 0x1C；轮询间隔 2 秒来自参考客户端，本地扫码等待上限为 120 秒，后者不是服务端 TTL。确认必须带 0x1E 密钥、0x19 noPic、0x18 A1。合成回包由实际参考解析器交叉检查，基准为 `mac-lagrange-responses.json`；实际 Rust 回环 QR/A1 驱动也消费该基准。

## 支持范围

| 路径 | Linux | Mac | 验证与限制 |
| --- | --- | --- | --- |
| 实例创建、保存、重启展示 | 保留 | 已接线 | 固定 profile；远端能力不足拒绝创建 |
| QR 获取/轮询/确认、A1 | 保留 | 已接线 | 实际 Rust 驱动，回环 peer 检查 SSO/TEA/OICQ、设备字段，返回合成 QR/票据；未知挑战明确失败 |
| OICQ 回包解密 | 原条件保留 | 共享密钥、随机密钥、嵌套 ECDH | 实际参考解析器交叉验证；缺少 WtSessionTicketKey 的 type=3、ST 加密 QR 及未知类型明确拒绝 |
| 缓存 KeyExchange/EasyLogin | 保留 | 已接线 | 新 owner、当前账号 identity、安全准备、P256/AES-GCM、A1 请求与新票据保存；不复用 Linux 票据 |
| 旧 D2 票据直接上线 | 签名 account 阶段要求 EasyLogin | 默认启用 | 绑定原账号 owner，安全 token 准备后直接注册并验证首个 D2 心跳；明确拒绝只回退一次真实 EasyLogin，失败保留票据。已通过合成回环测试，尚无真实 QQ 快路径计时 |
| 密码、人机验证 | 已接入 | 已接入 | 不支持的密码验证挑战停止登录。使用已有票据的显式 EasyLogin 设备确认是独立流程 |
| 密码登录后的验证 | 54395 配合新版 Tong.sign；支持新设备确认二维码及可用短信 | 54395 配合新版 Tong.sign；支持新设备确认二维码及可用短信 | QQ 同时提供扫码与短信时由用户选择。仅新设备确认挑战支持扫码；手机安全验证页二维码不作为回退。Linux 新设备接收短信已验收；Mac 流程通过合成回环，真实 QQ 验收待完成 |
| SDK 身份/安全/刷新 | Linux account SDK 初始化及原认证 | 独立 identity、next/complete/security_failed | 客户端按原正文转发，认证由远端验证；合成 HTTP 响应只验证客户端状态，不证明真实 token |
| O3、安全/报告任务 | 保留 | 已接线 | 扫码等待及在线任务循环均推进 Mac next/report_next、report_complete；严格 handle、socket/seq/command/identity/代次/期限 |
| 注册与心跳 | 原 Register + D2 心跳 | SsoInfoSync 注册 + Mac D2 心跳 | 注册必须返回 register success；在线只由当前连接 D2 响应确认 |
| 普通签名业务、群文本消息 | 保留 | 已接线 | Mac 原生必签表与配置追加表；账号回环测试实际调用 `Account::send`，检查 96 字节签名、D2 封包和合成业务回执 |
| 收藏表情 / 旧群语音下载 | 原实现保留 | 明确拒绝 | MAC_CUSTOM_FACE_UNVERIFIED / MAC_LEGACY_PTT_UNVERIFIED；当前仅有 Linux 平台字段证据 |
| 其他 OneBot 媒体/名册/历史/管理业务 | 原测试保留 | 共用已实现 Rust 结构和传输 | 未逐项进行 Mac 业务验收，原支持矩阵不是 Mac 实机保证 |

Mac 签名响应允许 SDK feature2 关闭时的空 sign，仍严格保留 token/extra 及其身份归属；空 sign 不表示 token 或 QQ 会话认证成功。非空签名按短表及 short_mode 验证 28/96 字节结构，`short_mode=0` 的非空短表响应仍拒绝。Mac 必签命令集合独立，不使用 Linux reserve tag25 禁用其必签表。配置动态追加命令通过 Mac progress 更新；通用 sign 禁止所有 trpc.o3.*。密码登录短信请求按[短信流程](protocol.md)独立校验，不复用 SDK 安全任务或报告的句柄。

2026-12-07 对齐 Tong.sign 提交 `361d261` 的登录/O3 契约：安全和报告任务均可使用 `SsoEstablishShareKey`、`SsoSecureAccess`、`SsoSecureA2Establish`、`SsoSecureA2Access`，报告另可使用 `SsoReport`。命令、正文、签名及句柄均采用服务端原始回执，不按回调时的登录状态改写。`170b994` 的 AES 替换及 `00ce2dd` 的 96 字节 token/熵源修正在服务内部完成，客户端不复刻算法。

O3 的检测来源遵循 Tong.sign `macos-fixed-no-hit-v1`：Bot 仅发送 SDK 实际交付的报告。服务不执行原生 abort/image/sysctl 扫描，不生成 debug_detect/env_detect，不采集宿主进程清单；不能将该固定策略描述为“实际检测后未命中”。报告的本地回执、认证结果与 QQ 业务接受保持分开。

## Mac 顺序

1. 创建本地独立实例，保存 v3 设备模板及稳定 SDK 标签。QQ 连接和签名上下文此时均未创建。
2. 登录时 POST Mac contexts，仅提交 device_id 标签。验证 context/boot/profile/QUA、connection_generation=1、macos-fixed-no-hit-v1/revision=1 及有效 GUID；首次绑定 GUID 原子落盘，已有 GUID 必须完全相同。
3. 显式 identity：首次冷 QR 为 uin:""，EasyLogin 和保留有效旧票据的显式 Mac QR 更新为已有账号十进制字符串。已绑定 QR 的 UIN 必须来自同 profile/GUID/设备名的有效票据；code2d 外层 dummy UIN、OICQ 和 SSO 保持同一身份，内部 QR 请求正文的零字段保持参考定义。参考 WtLogin 构造器的非零账号 QR/轮询/SSO 已实际执行并加入交叉语言 fixture。创建回执不含 Linux SDK 代次，客户端不伪造 sdk_generation。
4. 绑定真实 QQ TCP 对象；首连接使用服务端 1，随后 connection_reset 取新连接代次。安全准备通过 next 领取；GetSecConf/获取 token 等均由 SDK 构造，Bot 不生成 token 或安全正文。冷连接上用 Mac app ID、SSO 版本字符串和原 sign/token/extra 封包。
5. 需要签名时 POST /api/sign/request，提交 profile/context_id/generation/connection_generation/command/seq/body，Bearer、JSON 和固定 Idempotency-Key。仅在密码登录的新设备或账号保护挑战中，按创建回执的 `login_sms_nt`、`login_sms` 能力为短信请求附加 `operation`。Mac 不发送 bind、dispatched、complete_login 或 initialize_account HTTP 动作。
6. 展示 QR 后，扫码等待循环通过 owner 的到期/退避规则拉取安全和匿名报告，不能因 token_ready 而跳过报告。QR 的真实确认结果驱动 identity 更新；A1 前的新连接和新身份重做必要安全准备。EasyLogin 的 KeyExchange、请求加密和票据解析在 Bot 内完成。HTTP 成功/票据保存/安全 token 就绪都不等于 QQ 在线。
7. A1、EasyLogin、密码登录或设备确认续接成功后显式发送 `login_state(logged_in=true, uin)`，由服务切换 A2 并排队强制设备 token 刷新。同账号已有 token 保留到新响应认证成功。只确认 QR、设置 identity、读取缓存 token 或提交验证码均不发送成功登录观察。保存票据直接恢复时，完成注册及首个匹配 D2 心跳后才通知。仅有效 D2 回包可标记 online。普通业务通过同一实例和 QQ 连接，签名失败即停止该发送。
8. 在线串行安全/报告 pump 负责刷新及 O3。同账号登录观察不丢弃尚未完成的安全/报告句柄；HTTP 重试复用原键及正文。重连保留 SDK owner 和登录观察，显式 connection_reset，不重复触发登录刷新。身份切换清除旧登录观察；停止/注销先有限对账和 unknown 收尾，再用 close 丢弃服务端登录状态及通道，保留上下文的显式登出可使用 `login_state(logged_in=false, uin)`。

## 派发、结果未知与节流

Mac 服务端 next 在 HTTP 回执前已标记 SDK submitted，这是 SDK 本地状态，不是 QQ 已写出的证明。Bot 保存独立 WriteState，只在实际 TCP write 后标记本地 dispatched；Mac 没有 Linux dispatched 动作。HTTP 缓存回执不授权重复 QQ 发送，已启动的 WriteState 不可重用。

完成前检查同一 socket、handle、任务种类、lifecycle generation、connection_generation、seq、command、uin、SSO 版本、加密类型以及 60 秒本地期限。成功安全正文仅用 complete；已知 SSO/reserve 错误用 security_failed、空 response。收到 TCP 响应时 host_status/host_reason 为 0，sso_ret_code 保留原值，reserve tag22 的有符号 field1/field2 原样放入 sso_reserve_status：子消息缺失为 null，子消息存在但缺整数时补 0。报告保留原解包正文及上述全部状态。回执的 host_success/receive_success/callback_success/authenticated/business_accepted 分别校验；状态全零的 `1000` 等无密文报告响应可完成回调，不能安装 token 或证明业务接受。

超时、取消、未发送任务收尾、断线采用各自任务类型的 unknown 动作，旧/重复/过期 handle 不完成新任务。服务端安全密码学拒绝导致当前发送明确失败，不安装本地认证状态。普通业务由现有 delivery 状态表达写出未知，不自动重发。

每个逻辑 HTTP 变更保存不可变路径、协商头、编码后的 JSON 字节和幂等键。单轮最多三次传输，总期限 45 秒，两次重试分别等待 0.5 秒和 1 秒，另加最多 250 毫秒随机抖动及端点共享退避。取消等待不取消已启动的有限 HTTP 工作。恢复回执仅用于收尾。HTTP 结果仍未知时停止 owner，不新建键重签，保留内存中原请求并阻止同 endpoint/设备重建。该台账不跨 Bot 进程恢复。需运维恢复明确的服务状态，不能通过换 profile、GUID 或清空票据绕过。

每次逻辑领取使用唯一新键。绑定 [v2 控制通道](protocol.md#tongsign-控制通道与在线状态) 后按提示调用 `next` 或 `report_next`。兼容模式下空闲轮询从 5 秒起，第一次空闲后为 10 秒，指数退避至 60 秒。安全完成回执如果声明另一步就绪，可在有界初始化循环内继续。`progress` 是当时的快照，最终由服务端判断任务是否可领。安全任务优先，报告独立拉取，两者共享一个 owner 锁。闲置拉取仍消耗台账，close 使用服务端保留通道。

## 数据与管理边界

旧注册表缺 profile 只兼容 Linux，使用前要求已有 device v2/Linux 与 session v1/Linux 字段一致；不接受未知缺省设备格式。新 Mac device v3 保存标签/GUID，session v1 要求显式 Mac profile 和 537403747；账号 profile、设备、票据跨用拒绝，原文件不自动删除或改名。profile 在实例创建后固定，管理更新拒绝该字段。同一 QQ 可保留多个历史实例，新登录使用指定实例自己的设备和协议，不复用其他实例的票据。已在线的 QQ 不会被替换；尚未上线时，最新手动登录会结束该 QQ 的旧任务，详见[管理 API](admin-api.md)。迁移导入仍按 profile + UIN 防重复。实例目录、业务入口、OneBot 事件及活动流以 UUID 隔离；对外 self_id 保留真实 QQ 号。仅凭 UIN 查找且有多个候选时，优先选择唯一在线实例，否则返回 ACCOUNT_SELECTION_REQUIRED。

导入导出保留原加密文件和内部设备/票据。Mac 迁移需要配对 Tong.sign 持久 SDK 缓存，服务不接受 GUID/token/session 导入；缓存不匹配明确失败。备份与迁移详见 [迁移说明](migration.md)。

网页首次管理员和签名地址/密钥流程保留。测试签名配置只 GET capabilities，既不创建登录态也不发 QQ 包；仅健康不能使 Mac 可选。保存票据的 hasTickets 与实时 tokenReady 分开，停止/重启不会因有票据而显示已认证或在线；签名服务请求活跃账号统计不被读取为 QQ 在线。

完整本地和真实流程验证记录见 [validation.md](validation.md)。长期刷新、全部 OneBot 业务和 Linux/Docker 运行仍需分别验收。

## SECURITY_PROTO_FIELDS 的真实来源与 D1 扩展

2026-12-06 03:34:31（Asia/Shanghai）在现有 Mac 实例重现：profile=`macos-x64-7.0.3-54395`、phase=`qr_fetch`、command=`wtlogin.trans_emp`、connection_generation=1，OICQ 解密成功后的 QR TLV 0xD1 拒绝字段 8/wire 0。脱敏结构为字段 2/wire 2/68 字节、字段 3/wire 2/32 字节、字段 8/wire 0/1 字节，无 DevInfo 或 GenInfo。失败来自客户端 Mac D1 白名单，不是 HTTP DTO、SSO reserve 或 Tong.sign 安全认证。

参考 QrExtInfo 的生成解析器按 protobuf 扩展规则跳过未建模字段；在私有副本实际运行 TransEmpService.Parse，验证上述结构的合成重建样本被接受。Mac 明确允许 D1 字段 8 的规范 varint 编码，按不透明元数据处理，不猜测其业务值含义，也不移植 Linux 时间字段。原有 64 KiB/64 字段上限、TLV 边界、单字段唯一性、wire type、规范 varint、关键 URL 非空和 GenInfo 的 u32 检查保留；其他未验证字段继续拒绝。

失败诊断仅记录 phase/profile/command/连接代次、解码层和字段编号/wire type/长度。结构检查不会向日志返回 URL、二维码签名、账号、GUID 或密钥。参考 fixture 的所有值均为合成值，只保留本次故障的结构特征。

## 二维码前超时与响应解析诊断

Mac 登录日志只记录 phase、command、sequence、connection_generation、code 和 delivery；不输出账号、GUID、签名、请求正文或票据。`QQ_EXCHANGE_STARTED` 仅表示开始一次传输尝试，不是写出或认证成功。超时状态区分 `MAC_ALIVE_TIMEOUT`、`MAC_SECURITY_TIMEOUT`、`MAC_QR_FETCH_TIMEOUT`、`MAC_QR_POLL_TIMEOUT`、`MAC_A1_TIMEOUT`、`MAC_KEY_EXCHANGE_TIMEOUT`、`MAC_EASY_LOGIN_TIMEOUT` 和冷报告的 `MAC_REPORT_TIMEOUT`。HTTP 结果未知仍为 `SIGNING_HTTP_OUTCOME_UNKNOWN`。

OICQ 解码失败另记 `decode_layer=oicq` 及三个公开的分支字节 `response_flag/response_encryption/response_state`，不记录密文或明文。此前 `OICQ_RESPONSE_BRANCH` 来自把 Mac flag/encryptType/state 套进 Linux 全零断言；现已分离。用户仅提供该错误码，不能据此断定当次采用哪一种加密分支。type=3 返回 `MAC_OICQ_SESSION_KEY_UNAVAILABLE`，ST QR 返回 `MAC_QR_ST_KEY_UNAVAILABLE`，其他未知类型返回 `MAC_OICQ_ENCRYPTION_UNSUPPORTED`；只有特殊 proof 而无 A1 的流程返回 `MAC_QR_SPECIAL_LOGIN_UNSUPPORTED`。这些路径尚未实现，不能换密钥试解、静默回退 Linux 或标记成功。

用户提供的旧日志只有 QR_FETCH_STARTED → REQUEST_TIMEOUT，无法确定具体阶段，也不能据耗时证明是 O3 或二维码正文。此次修正封包并补充阶段日志；真实 QQ 二维码恢复仍需后续明确验证。初始 Alive、安全、二维码三种静默回环测试验证 unknown 收尾、不重发、close、无二维码/会话文件及敏感日志检查。启动日志的 `default_qq_profile` 仅表示旧数据默认值，`qq_profiles` 为客户端实现列表，远端实际可用能力另查；`host_os/host_arch` 表示 Bot 宿主。

## 真实登录后的事件循环与恢复

2026-12-06 实际 QR/A1 已完成注册和当前连接 D2 心跳。首次群消息尝试发现账号事件循环自等待：签名 HTTP future 持有 signer 锁，推送分支先完成后，循环顶部又等待同一锁，使签名 future 无法再次被 poll。状态展示读取改为 try_lock；锁不可用时保留上一份展示快照，实际业务仍独立验证签名及认证条件。延迟签名并注入 InfoSync 推送的回归在修复前超时、修复后完成。

传输层在 SEND 完整写出后仅记录命令、sequence、连接代次和长度，用于区分入队与 TCP 派发，不记录目标或正文。写出未知保持 Unknown，不自动重发。实际 EasyLogin 拒绝诊断仅在 AES-GCM 验证和身份绑定通过后提取 NTLogin Head.ErrorInfo 的数字码；不输出错误正文、挑战、票据或账号。显式 renew_qr 保留原票据直至新 A1 成功，不把 EasyLogin 拒绝自动降级为二维码。

已绑定实例的 QR 更新曾无条件重置为匿名 SDK 身份，导致原账号缓存 token 不可用于匿名签名。实际回执显示 GetSecConf 完成后 token_ready=false、security_ready=false，next 返回 null；尚未请求 QR。修复仅让显式 Mac 更新沿经验证的原账号身份构造普通 ECDH QR，未改 Tong.sign 的身份匹配或认证策略，首次冷 QR 仍匿名。ST 和 WtSessionTicketKey 分支继续拒绝。

## 显式异常设备确认

08:32:19 真实普通 QR 轮询返回非空 TLV 0x3f、缺少 0x18，触发原有 `MAC_QR_SPECIAL_LOGIN_UNSUPPORTED`。该尝试已经结束，proof 不落盘、不用于后来的连接。依据同版本参考 `WtExchangeLogic`、`UnusualEasyLoginService` 和 `NTLoginCommon`，另增加显式 `Account::confirm_device()`，验收工具通过 `TONG_MAC_ACCEPTANCE_LOGIN=device-confirm` 调用；普通 start/renew_qr 不自动切换协议入口。

此入口先按原账号、原 A1 做 KeyExchange/EasyLogin，仅当 AES-GCM 认证、SSO 身份检查通过且 Head.ErrorInfo=140022011 时读取 body.SecProtect.UnusualDeviceCheckSig。挑战只能进入同次 QR 的 TLV 0x11；获取 QR 后继续推进安全/O3，按原账号核对确认结果中的非空 0x3f proof。reference 的特殊确认分支允许额外普通 QR 票据；客户端不安装、不使用这些票据，也不改走普通 A1 登录。proof 连同原 A1、同次 NT 会话密钥提交 `SsoNTLoginEasyLoginUnusualDevice`，只有认证成功的新票据才原子保存，之后仍需实际注册和 D2 心跳才能在线。

二维码有界等待、取消、过期、账号不匹配、重复/越界 TLV、缺失或超长 proof、缺少挑战及服务端拒绝均停止且保留旧票据。挑战/proof/密钥只在本次内存流程中使用，不记录正文。冷连接在 EasyLogin 匹配回包后暂停读取；认证结果要求设备确认时显式恢复，失败时关闭。2026-12-06 恢复登录优化后，普通 EasyLogin 或显式设备确认成功时，在认证及票据校验后安装新 D2 密钥，将同一连接交给账号注册/心跳，避免重复 TCP、Alive 和 connection_reset。读取保持暂停直到账号观察器与队列就绪，确保紧随登录回包的 D2 推送按新密钥解码。Linux EasyLogin 同样复用，普通 QR/A1 仍保持原终包策略。

参考工具实际执行含挑战的 WtLogin 构造器、UnusualEasyLoginService 构造器及 TransEmpService proof 解析器。合成跨语言基准和回环测试验证同一连接/会话中的续接以及失败不覆盖票据；它们本身不证明真实特殊验证成功。当前真实结果见 validation.md。

最终实际验收在 08:44:53 由原账号普通 EasyLogin 成功，完成注册及 D2 心跳；无需再次触发特殊续接。指定群的单条验收文本取得 QQ 业务成功回执及相同序号的远端群历史。特殊续接实现仍仅有参考/合成证据；群历史解码器的 completeText=false（字段 9/37/16 未完整建模）也原样保留，未用忽略未知字段使验收结果变绿。详细时间、回执与限制见 validation.md 顶部。
