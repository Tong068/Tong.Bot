# Tong.Bot 协议运行时

Tong.Bot 的后端是根 Cargo workspace 下的 Rust 实现。当前 QQ profile 为 `linux-x64-3.2.35-54395` 与 `macos-x64-7.0.3-54395`。`core::profile::Profile` 定义固定身份，每个账号记录及运行实例持有自己的 profile；宿主系统是独立维度。Mac 的完整调用顺序、验证范围和明确限制见 [Mac 协议支持](mac-protocol.md)。

## 模块职责

| 模块 | 职责 |
| --- | --- |
| `crates/core` | QQ 协议编码/解码、登录/传输密码学、外部签名响应、SSO、媒体及业务请求结构 |
| `crates/runtime` | 独立账号和设备、登录票据、QQ TCP/SSO 连接、消息和名册、存储、迁移、签名服务适配 |
| `crates/server` | Axum 服务、Tong.Bot 管理认证与 API、OneBot HTTP/WS、事件流和 React 静态资源 |
| `crates/client` | 复用 runtime/server 的辅助 Rust 客户端，不属于默认部署入口 |
| `crates/media-tool` | SILK 音频转换辅助命令，不参与默认服务构建 |

生产入口为 `crates/server/src/main.rs`。它建立账号管理器，恢复网页配置的 OneBot 连接，并在 `TONG_BOT_HOST:TONG_BOT_PORT` 提供管理服务。协议客户端直接持有 QQ 连接、设备和会话，不依赖官方 QQ 进程。

## 签名服务

内置签名服务、签名算法、签名状态机、平台采集器及本地 O3 正文生成器已经删除。`core/signing.rs` 仅保留外部响应 DTO 和设备格式校验；TEA、AES-GCM、ECDH 用于 QQ 登录/封包，仍由客户端持有。

启动不需要签名环境变量。通过网页配置 Tong.sign 地址和密钥，并持久化到私有目录。Linux 和 Mac 的生命周期接口分别位于 `/api/tong/v1` 和 `/api/tong/macos/v1`，两个平台共用 HTTP 签名接口 `/api/sign/request` 和 WebSocket 状态上报接口 `/api/tong/v1/presence`。旧 `/v1` 签名适配已删除，不再提供协议选择。本地不生成 token 或监听签名端口，外部 API 错误不会触发本地回退。主服务 `/v1/contexts*` 及 `/api/sign/*` 返回 404。

登录由 Bot 构造 QQ 请求、绑定实际连接和 sequence、调用外部 API 取得签名，然后发送 QQ 请求，再回交真实登录结果。实际生命周期见 `crates/runtime/src/remote.rs`、`remote/tong.rs`、`login.rs` 和 `account.rs`；回环契约测试位于 `crates/server/tests/tong_sign.rs`。

密码登录使用所选桌面协议的 KeyExchange 和 NT 密码登录。客户端按账号和设备生成本次 Client A1。人机验证沿用原始登录请求、同次密钥及 QQ 返回的 cookie。管理台在隔离的 iframe 内加载腾讯组件，用户手动完成后将 `ticket`、`randstr` 交给当前实例，客户端补上原始 `sid` 并加密提交。组件加载错误或取消不会自动通过验证。签名服务仅收到加密包体及流程事件。

验证码外层使用固定的 `data:` 文档，来源为不透明来源，无法读取管理页。沙箱允许 `allow-scripts allow-same-origin`，以便腾讯内层页面保留自己的来源。此配置不能与 `srcDoc` 或管理台同源页面搭配使用。登录参数只在首次加载后发给当前窗口，管理台只接受该窗口发来且来源为 `null` 的结果。刷新会替换窗口。组件发出 `ready` 后才隐藏加载提示，加载超时或取消后忽略迟到的回调。

密码登录中的新设备确认、账号保护和独立手机号登录分属不同流程。新设备挑战可以在 QQ 返回完整可信参数时生成手机 QQ 确认二维码，服务器轮询 QQ 的确认结果；如短信也可用，用户可明确选择短信。手机安全验证页面不生成二维码，不接受手动声明通过，也不会因短信失败而切换到该页面。账号保护继续使用其返回的短信方式。仅提供异常设备扫码的 `140022011` 会停止密码登录。独立手机号登录的短信接口不参与密码登录。

Linux 和 Mac 的 54395 密码登录使用本次挑战的临时加密通道。先升级 Tong.sign，再升级 Bot。新设备登录优先使用签名上下文创建回执中的 `login_sms_nt: 1`。账号保护或仅声明 `login_sms: 1` 的旧签名服务使用手机安全页的短信流程。若缺少对应签名能力则返回 `LOGIN_SMS_SIGNER_UNAVAILABLE`。管理台不访问第三方验证站。

1. 桌面新设备流程使用 `QueryVerifyMethod` 查询方式，手机安全页流程使用 `QueryVerifyList`。方式 3 为主动发送短信，4 为接收验证码。手机安全页的方式 15 需要先手动输入当前 QQ 号并通过 `SubmitVerifyUin` 核对。没有可用方式时以 `LOGIN_SMS_UNAVAILABLE` 结束。
2. 上行短信从 `GetSMS` 回包读取脱敏手机提示、目标号码和原始正文。用户手动发送并确认后才请求 `CheckSMS`，未确认时至少等 5 秒再检查。下行短信只在用户请求时发送，验证码以六位字符串提交。
3. `verification_progress` 仅完成签名请求。两种桌面短信方式都要求 `CheckSMS` 返回成功状态及有效凭据。新设备挑战通过后，Bot 在同一连接和密钥会话内直接发送 `SsoNTLoginPasswordLoginNewDevice`。账号保护验证通过后重新发起密码认证。收到票据后仍需核对账号和 UID，完成注册和 D2 心跳后才标为在线。

`GetSaltList` 和 `AuthNewDevice` 也出现在同版客户端中。静态分析可见 `passwordLoginWithAccount` 在特定条件下转入取盐流程。Bot 仅在旧版手机安全页的新设备短信分支保留该流程。桌面续登被拒后不会改走这个分支。`140022002` 在新设备阶段对应 `LOGIN_NEW_DEVICE_SYSTEM_FAILED`，在普通密码登录阶段对应 `LOGIN_SYSTEM_FAILED`。单凭错误码无法确定失败字段。

安全验证页的 `result.code` 和 `verify_type` 分别表示处理结果和验证方式。`GetSMS` 失败时，结果码 `4` 表示本次验证中断，单凭该值无法区分中断原因。管理台展示脱敏提示，用户可点“返回密码登录”结束尝试。结果码 `3` 允许在有效期内按冷却时间手动重试。`CheckSMS` 返回 `2` 时仍需进一步验证，即使回包携带凭据也不会直接登录。

手机 QQ 安全页流程查询方式时保留链接中的字面加号并解码参数。接收验证码的 `GetSMS` 和 `CheckSMS` 保留链接中 `sig`、`uin-token` 的原始编码，短信接口在响应中单独下发的 `sign` 原样使用。主动发送短信仍按上行页面的格式解析参数。

短信请求被拒时，终端显示 `sms_flow`（`nt` 或 `mobile`）、`stage`、已选择的 `sms_method`、`remote_state` 和 `remote_code`。仅手机安全页接收验证码时，`sms_url_escaped` 表示原始参数是否含 `%` 或 `+`。值为 `true` 本身无法证明编码是失败原因。

页面优先读取 `result.prompt`，其次取 `result.title`，仅展示通过长度和字符检查且已隐藏数字的内容。提示文本不进入状态、事件和日志。`sms_prompt` 只记录固定类别，`request_failed` 表示提示为请求失败、稍后重试或选择其他方式，`available` 表示另有可显示提示，`filtered` 表示提示已过滤，`absent` 表示没有提示。

本地验证超时或提交已失效的验证 ID 时返回 `LOGIN_CHALLENGE_EXPIRED`。QQ 拒绝验证凭据时，日志会标明请求阶段与 `remote_code`。`140022012` 表示凭据无效，`150022004` 表示验证凭据过期，`150022039` 表示登录凭据过期，`150022040` 表示凭据使用次数达到上限。日志不记录凭据内容、短信验证码或验证链接。

已用 IDA 静态核对项目目标 LinuxQQ 3.2.35-54395 的密码登录、设备确认和独立短信入口，以及 MacQQ 7.0.3-54395 的新设备登录结构。合成回环覆盖两个平台的密码登录、新设备和账号保护接收短信、缺少签名能力、注册及心跳。Linux 另覆盖人机验证、上行短信、账号核对、拒绝、过期、重放和取消。

**LinuxQQ 新设备接收短信对照（2026-12-12）**

桌面 QQ 加载了 `accounts.qq.com/safe/nt/verify`。页面初始状态为 `loginType=3`、`currentVerifyType=4`，对应密码登录新设备、接收短信。按 SHA-256 核对了同版客户端的 `major.node` 与桌面程序，以及腾讯 `6305cacd` 版 `safe_verify/page/nt/verify/index.bundle.js` 与桌面缓存。以下仅适用于这次新设备场景。

| 环节 | Bot 的桌面新设备流程 | Bot 的手机安全页流程 |
| --- | --- | --- |
| 查询验证方式 | `QueryVerifyMethod` 返回 `verify_list` 和 `verify_url` | `QueryVerifyList` 返回方式列表和 `sms_phone` |
| 初始化接收短信页 | `CheckVerifyType` 成功后保存本次 `sms_phone` | 直接使用查询列表的 `sms_phone` |
| 点击获取验证码 | `GetSMS` 使用 `CheckVerifyType` 返回的 `sms_phone.sign` | `GetSMS` 使用 `QueryVerifyList` 返回的 `sms_phone.sign` |
| 短信页参数 | `busi_type=1`、`scene_type=3`、`verify_type=4`，`login_sig` 含数字 `uin` 和 `sig` | `busi_type=7`、`scene_type=9`、`verify_type=4`，`login_sig` 还含 `uin_token` |
| 提交验证码 | 用户输入后，`CheckSMS` 使用 `GetSMS` 返回的 `sign` | 同样取自 `GetSMS` |

桌面流程使用本次新设备挑战的签名查询方式。Bot 仅从 `accounts.qq.com/safe/nt/verify` 的 HTTPS 链接读取后续签名，并核对账号和链接指定的场景、方式。只支持一种短信方式时先初始化再展示操作按钮，存在多种方式时等用户选择后再初始化。初始化失败或缺少 `sms_phone.sign` 时停止，不会使用查询列表的签名发码，也不会自动切换到另一条短信流程重发。

**桌面新设备续登对照（2026-12-13）**

已核对桌面程序、本地 `wrapper.node` 和 IDA 数据库的输入文件摘要。一次接收短信成功样本中，`PasswordLogin` 返回 `140022010`，随后出现四次验证页请求结构，下一次登录编码为 `PasswordLoginNewDevice`，响应码为 `0`。这期间没有观测到 `GetSaltList` 或 `AuthNewDevice` 编码。

| 对照项 | 官方成功样本与静态分析 | Bot 的处理 |
| --- | --- | --- |
| 登录头 | 两次请求的账号、设备、应用信息相等。续登 cookie 与挑战响应相等 | 使用实例的平台版本和原挑战 cookie。QQ 号登录不附加手机号区号，桌面续登不携带额外的 QUA 或长期 cookie |
| 验证结果 | 上下行网页成功回调都传递 `verifySign`。桌面端 `onWebVerifyMessage` 在调用原生接口前对其执行 `window.atob`。原生 `newDeviceLoginSig` 可以接收字节数组 | 桌面 `CheckSMS` 成功后将 Base64 解码一次，直接使用二进制结果。格式无效时中止短信续登。日志只记录长度 |
| 请求体 | 初次密码登录携带 Client A1。新设备续登只有字段 1，该样本中为 103 字节 | 续登只提交本次验证结果，不重算或重发 Client A1，不以样本长度作为校验条件 |
| 成功响应 | `DecodeNewDeviceLoginResponse` 从响应体字段 1 读取票据，从字段 3 读取账号资料。实测账号资料中可以只有 UID 和个人资料，QQ 号位于认证响应头 | 同一回包内核对账号，校验 UID 和票据后才保存会话 |

在 Bot 的桌面短信实测中，`CheckSMS` 成功后，`PasswordLoginNewDevice` 的 SSO 账号、解密并通过认证的 `head.1.1` 都与本次 QQ 号相同。响应没有错误段，`body.1` 的票据校验通过，`body.3` 含字段 2 和 3，未重复下发数字账号字段 1。旧实现把缺少 `body.3.1` 误判为账号不一致。

普通密码登录和新设备续登的账号资料分别位于 `body.4` 和 `body.3`。仅当资料中省略数字账号字段 `1` 时，使用同一认证响应中已核对的 `head.1.1`。两处都缺失、显式为零、相互冲突、与登录账号不符或已有会话的 UID 不匹配时均停止登录。不能用实例占位值或请求中的账号填补回包。

2026-12-13 使用 LinuxQQ 3.2.35-54395 协议在管理台完成真实验收。密码登录触发新设备验证后，用户接收并提交短信验证码，Bot 完成续登、注册和首个 D2 心跳，保存会话并绑定正确的账号。此次验收仅覆盖接收短信的路径。

桌面程序的 `major.node` 与 `v8_context_snapshot.bin` 已按文件摘要配对核对。`major.node` 文件偏移 `0x4D4EE69` 处的两个只读引用在配套快照中分别指向 `window` 和 `atob`。新设备分支 `0x4D4F0C5` 附近的字节码读取 `verifySign`，调用该方法，将转换结果用于 `newDeviceLoginSig`。`wrapper.node` 的 `0x6EBE820` 还支持字符串，单看该分支会漏掉上层的 Base64 解码。失败样本的 `CheckSMS` 回传 140 字节文本，官方成功样本的续登字段为 103 字节。两次登录相互独立，未对真实凭据做逐字节比较。

管理启动接口返回 200 表示账号任务已启动，不表示 QQ 已登录。Mac 已有票据默认直接建立绑定原账号的签名 owner 和 D2 连接，完成安全 token 准备、注册和首个有效 D2 心跳，跳过 KeyExchange/EasyLogin；不要求存在 A1，也不重写旧票据。只有首次注册或首个心跳的同账号 D2 回包明确拒绝时，才关闭旧连接和 owner，用原 A1 回退一次真实 KeyExchange/EasyLogin。签名错误、身份不符、畸形响应、取消或上线后错误不触发此回退。Linux 签名服务仍要求真实登录结果及 account 初始化，因此保留 EasyLogin。显式设备确认和二维码续期仍走各自原流程。管理台仅在 `fetching-qr`、`waiting-for-scan`、`waiting-for-confirmation` 阶段请求二维码。进入认证、注册、恢复或在线阶段后取消二维码轮询，后端对这些运行阶段返回 204，不返回旧二维码。

已有票据恢复成功后保留当前 TCP、单调 sequence 和签名 owner 的实际连接绑定，不再关闭并建立第二条连接。Linux/Mac 的 EasyLogin（及显式设备确认续接）回包先暂停读取；只有登录响应认证、账号绑定和新票据格式校验成功后，才一次性安装新的 D2 解密密钥，保存票据，并移交账号任务。账号安装观察器和请求队列后恢复读取，保留紧随登录回包的加密推送。之后仍要成功注册和验证首个 D2 心跳；旧票据存在或新密钥安装不代表在线。失败保持原有关闭/取消语义，普通 QR/A1 的连接边界不变。

签名服务的 `DEVICE_SIGNING_BUSY` / `DEVICE_OWNER_BUSY` 映射为 `SIGNING_DEVICE_BUSY`，表示同一设备仍有未关闭的签名上下文；`SESSION_STORE_BUSY` 映射为 `SIGNING_DEVICE_STORE_BUSY`，与 Bot 本地账号存储锁区分。`sign-http` 日志记录接口类别、HTTP 状态和已知远端错误码，不记录凭据、正文、上下文 ID 或任意远端错误文本。正常结束、停止及登录连接建立失败会等待签名上下文关闭；强制终止后的旧上下文仍需停止旧实例或等待签名服务按其空闲回收配置释放，不通过换设备、重发登录或清除票据绕过占用。

签名请求遭拒时，在 QQ 日志中搜索 `sign-http`，或在账号页展开“签名诊断”。终端与日志详情显示固定接口类别 `route`、可用的 `platform` / `action`、`attempt`、`http_status`、数字业务码 `remote_api_code` 和白名单内的错误名 `remote_code`。例如 `LOGIN_OPERATION_OUT_OF_ORDER` 表示登录操作顺序不符，`SIGN_IDENTITY_MISMATCH` 表示签名身份不匹配。`409 / 1409` 表示请求状态或绑定冲突，`409 / 2409` 表示签名核心拒绝，不能单凭这两个数字断定具体原因。

`SIGNING_REMOTE_REJECTED` 仅作兜底。未识别的远端文本不回显；如有 `remote_request_id`，可在 Tong.sign 日志里按该编号查找对应的 `error_code`。它来自响应头 `X-Request-ID`（仅接受标准 UUID v4），不是 Bot 的 `request_id`、业务回调 ID 或幂等键。没有编号时按时间、接口和操作核对。不同操作、平台、HTTP 状态、业务码或已知错误名不会合并成同一条签名告警。

`diagnostic_code` 是可选的本地细分类，不替代 `code`。例如 Linux 创建上下文收到 `503 / 1503 / STATE_IO` 时，可根据已知存储步骤和失败原因给出权限、空间等排查建议，但这不证明请求未执行。仍使用原键、原协商头和原正文对账，不能据此重发 QQ 包或释放设备占用。已恢复的重试不写入账号终态；对账期间的限流或其他拒绝不覆盖先前未确认的结果。

Tong.sign 能力接口的 `profiles` 数组被转换为客户端内部能力结构，按所选 profile 检查 `cold_signing=true`、`full_lifecycle=true`、固定 transport；Mac 另检查固定策略，创建回执必须为 revision 1。它不提供设备模板；Mac 使用固定 Darwin `22.6.0`，GUID 来自独立 Mac SDK owner。Linux 新实例 `osVersion` 使用 `TONG_BOT_DEVICE_OS_VERSION`、本机 Linux kernel release 或非 Linux 宿主默认协议模板 `6.8.0`。该值保存在账号设备中，不声称是远端签名宿主的实际检测结果。已有设备不改写。

## Tong.sign 控制通道与在线状态

Bot 从 `GET /api/tong/v1/capabilities` 读取 `value.presence_ws`，在已配置的签名服务上建立 WebSocket 长连接。路径通常为 `/api/tong/v1/presence`。签名地址仍填 `http://` 或 `https://`，上报分别使用 `ws://` 或 `wss://`。只接受同一主机和端口下的路径。账号启动共享能力查询，成功缓存 60 秒，失败缓存 1 秒。管理端就绪检查和协议可用性检查读取本次或并发发起的实时结果。

一个 Bot 实例的全部 Linux 和 Mac 账号共用这条连接。握手复用签名服务的 `Authorization: Bearer` 凭据，`X-Tong-Client-Id` 使用随机 UUID，保存在 Bot 私有目录的 `accounts/presence-client-id`。重启或重连沿用原 ID。若文件无法读取或写入，本次使用临时 ID 并记录告警。多个同时运行的 Bot 应分别使用独立的私有目录和实例 ID，同一 ID 会替换旧连接。

服务声明 `presence_control: 2` 后，Bot 在创建上下文时附带实例 ID，在 WS 握手时增加 `X-Tong-Control: 2`。服务先发 `hello`，Bot 确认版本和 `boot_id` 后按 UUID、profile、身份和连接代次绑定。每条连接内按递增短号映射，重连时重新绑定。绑定回执和稀疏通知只唤醒对应账号的原任务执行器。实际领取、发送确认、回调和幂等恢复仍通过原 HTTP 链路完成。

连续 25 秒没有有效回执时探活，每 60 秒请求共享核对。单次等待上限 3 秒。断开后主动退避重连。已绑定的账号等待共享能力或健康请求成功，随后错开 3–8 秒恢复原轮询。期间若重连并完成绑定，则继续等待任务提示。若代理丢失握手协商头导致收不到有效 `hello`，Bot 暂用文本上报，60 秒后重新协商。旧服务继续使用文本上报、共享 `/healthz` 和原任务轮询。账号停止或更换代次后解绑。

Linux 上报 `StatusService.Register` 的结果，Linux 和 Mac 都上报首次及每次后续 `StatusService.SsoHeartBeat` 的结果。Mac 的注册走 `SsoInfoSync`，沿用 `login_state` 同步。Bot 当前没有独立的 `UnRegister` 请求，停止时关闭上下文。

Bot 在当前连接上匹配命令和包序号，核对 D2 加密、账号、返回码和业务响应后才上报 `success`。已发出的命令被拒绝或等待回包超时会报 `failed`。匿名、身份不匹配、主动取消和未发出的请求不报。账号运行期间的 `Heartbeat.Alive` 仅上报失败。成功保活、签名成功、轮询空闲都不续期。

v2 将成功 D2 心跳合并约 1 秒，注册、失败、撤权和关闭前刷新立即处理。每条二进制消息上限 4096 字节，首字节为操作码，每条上报使用 2 字节短号、8 字节序号和 1 字节命令及结果，一批最多 372 条。旧版文本消息使用 `seq`、`profile`、`context_id`、`generation`、`connection_generation`、`cmd`、`outcome`。签名服务通过上下文关联 QQ 号，也能识别同一 Bot 实例的多次连接。管理员能查看账号、协议版本、在线状态和最近确认时间。跨主机部署请使用 HTTPS 并限制管理台和日志访问。Tong.sign 可设置 `TONG_LOG_ACCOUNTS=masked` 遮罩日志中的账号，该选项不限制管理员查询。

每个上下文及两项代次内的 `seq` 从 1 递增，与签名幂等键和 QQ 包序号相互独立。v2 逐行校验短号、序号和结果，接受新受理和幂等重放，独立处理过期、撤权与明确拒绝。暂忙行保序延后重试。断线、回执超时或不匹配时，重连后按原序号补发仍有效的未确认事件。文本通道按 `context_id` 和 `seq` 匹配，重连补发每个绑定最后一条待确认事件。

上报使用有界内存队列。队列满时会丢弃新事件，切换代次或关闭前最多等待 500 毫秒，随后丢弃旧绑定尚未发送或确认的事件。上报失败不触发重新登录、重发 QQ 包或改变 Bot 本地在线判定。

**部署时请检查签名服务的反向代理和 `[management]` 配置。** 代理需要支持 WebSocket Upgrade，透传 `Authorization`、`X-Tong-Client-Id` 和 `X-Tong-Control`，建议读写空闲超时至少 600 秒。Bot 遵循 QQ 返回的账号心跳间隔，范围为 120–500 秒。新版 Tong.sign 默认 `online_window_seconds = 500`，升级前显式设置的旧值仍会生效。若实际心跳间隔接近 500 秒，可将确认窗口调到 600 秒以留出网络延迟余量，并保持 `context_idle_seconds` 至少等于该值。绑定、探活和共享核对只维护控制连接。

服务声明 `compact_http: 1` 后，Bot 在动作和 `/api/sign/request` 上使用 `X-Tong-Wire: 1`。二进制字段可用 `~` 加无填充标准 Base64，原始内容至少 2048 字节且 zlib 节省至少 12.5% 时用 `!` 加压缩后的 Base64。小于 6 字节或超过 512 KiB 的字段继续使用 Hex。Mac 以 `X-Tong-Commands` 回传当前上下文缓存的 `commands_rev`，版本变化时接收完整列表。协议回执在交给原签名及回调检查前恢复原始字段。代理需透传这些请求头。测量方法见 [签名链路流量](signing-traffic.md)。

## Linux O3 生成与转发边界

Tong.Bot 不生成或修改“干净报告”。Tong.sign 的 `linux-o3-fixed-healthy-v1` 策略固定四个文件 `wrapper.node/application.asar/major.node/package.json` 的检测字段为字符串 `"1"`，检测列表为 `[]`；这是策略输出，不是实测证明。GUID、签名身份、运行命令行、真实 UI 输入和通道错误不被该策略改写。签名的 `fixed-zero-v1` 是另一项策略。

Bot 通过 `actions next {connection_generation,seq}` 串行取得安全或 O3 任务。服务端优先选择安全任务；返回 `request:null` 表示空闲，不表示 token 已认证。正文、命令、签名及 callback 均来自同一个 owner；安全首次建链 `SsoEstablishShareKey` 与后续 `SsoSecureAccess` 分别按服务端命令发送。

- 单次签名响应使用 `sign/token/extra`；`next` 内嵌 `signature` 依当前服务端实现仍使用 `sec_sign/sec_token/sec_extra`，分别解析，不调用旧签名入口。
- 登录阶段在真实冷连接上拉取任务，包括匿名 O3。账号阶段复用 owner 锁处理安全和报告。v2 绑定有效时等待任务提示，兼容模式下空闲轮询退避到 60 秒。每次空闲拉取也消耗服务端台账额度。
- TCP `write` 确认至少写出一个字节后通知 `dispatched`；不等待完整 QQ 回包。回包必须匹配当前 socket、seq、command、账号及加密类型，登录正文继续按原流程解码验证。
- O3 回包保留实际 `sso_retcode`、正文长度；没有数字传输错误的匹配回包才使用 `transport_error:0`。明确安全 SSO 错误用 `security_failed`，未知网络错误不伪造错误码。报告超时、发送异常和取消回交 `unknown`，该报告不重发、不接受迟到完成。
- 安全/登录已写出后的未知结果通知 `timed_out`，阻止继续签名或自动重连推进；安全尚未发送时用 `cancel_security`，尚未发送的登录请求保留 Prepared 直到关闭。当前 Bot 超时后退出本次流程，不实现迟到登录回包恢复或自动验证码/短信继续。
- 尚未接入新的宿主 `ui_report` 事件来源。Mac 的 QR/A1、KeyExchange/EasyLogin、密码登录、安全和报告路径见专页。

生命周期 `generation`、SDK `sdk_generation` 和签名 owner 的 `connection_generation` 分开保存。连接回执还绑定实际 TCP 对象身份，账号在线状态中的连接计数不替代服务端代次。创建及具有状态快照的生命周期回执严格校验代次；`next`、`complete_report` 等服务端不提供快照的回执不会要求 Mac `progress`，也不发起补查 GET。

每次签名和生命周期变更固定 Idempotency-Key、路径、协商头和编码后的 JSON 字节。响应丢失、限流或网关临时故障时原键重试，单轮最多 3 次 HTTP 传输，总期限 45 秒。HTTP 429、502、503、504 和建连故障触发端点共享退避，随后只放行一个变更请求探测。明确的业务拒绝直接返回。已经出现未知结果后，对账期间的限流或接入拒绝不能证明原操作未执行，仍保留未知状态。等待 future 被取消后，有限对账仍继续，回执用于收尾而不授权再次发送 QQ 包。新逻辑操作才生成新键。对账仍无法确认时保留内存台账并禁止同 endpoint/device 新建 owner，返回 `SIGNING_HTTP_OUTCOME_UNKNOWN` / `SIGNING_OWNER_UNRESOLVED`。进程退出后不恢复此内存台账或旧安全 token。

DNS/TCP 建连或 TLS 握手失败由 HTTP 库的连接错误分类确认，返回 `SIGNING_SERVER_DISCONNECTED`。若此前没有任何一次结果未知，则创建失败释放设备占用，网络恢复后可在同一 Bot 进程内重新启动实例。普通请求超时、响应体截断、无效 JSON 和缺失回执仍按未知结果处理；此前已出现未知结果时，后续连接失败也不能解除占用。`sign-http` 日志记录固定接口类别、尝试次数、失败阶段、可用的 HTTP 状态及超时标记，不记录原始错误文本、URL、设备身份、幂等键、请求或响应正文。

关闭先对账可能变更代次的请求，再收尾待决任务并调用 close；额度耗尽返回 `SIGNING_RESOURCE_EXHAUSTED`，仍保留服务端预留的 close 通道。无法确认代次时不会猜测 close 请求，日志保留固定错误码供运维处理。HTTP 幂等冲突、代次冲突、失效上下文分别映射为 `SIGNING_IDEMPOTENCY_CONFLICT`、`SIGNING_GENERATION_MISMATCH`、`SIGNING_CONTEXT_EXPIRED`，不输出请求正文、密钥、签名或票据。

对照契约为独立 Tong.sign 仓库 `docs/linux-o3.md`；报告格式策略由该服务维护。

连接、QQ 在线、token 就绪和签名可用分别报告。HTTP 健康成功只表示服务进程可响应，不能证明账号登录或 QQ 消息送达。未支持的 profile、协议或来源返回明确错误。

## 账号与请求生命周期

每个账号拥有独立设备、会话和 owner 锁。账号运行时负责二维码登录、已有票据恢复、连接代次与业务请求关联；停止会取消运行任务，注销和迁移使用各自的显式接口。签名上下文与当前账号/连接状态关联，不把保存的票据视为已经认证在线。

HTTP、WebSocket 和管理台调试调用共用 Rust OneBot 分发。参数、别名、返回字段和可用条件以 `/admin/api/catalog` 为准。对可能已经写出的业务请求，失败、超时或取消会保留结果未知/部分完成信息，不自动重放有副作用的操作。

账号和管理员数据位于 `TONG_BOT_DATA/.private/tong-client/`；不再创建 `.private/tong-signing/`。迁移采用加密 `.tongaccount` 文件，导出会停止并暂停源账号，详细格式和恢复规则见 [迁移说明](migration.md)。

## 验证

```powershell
cargo test --locked -p tong-core -p tong-runtime -p tong-server
cargo build --locked --release -p tong-server
```

默认测试使用合成输入、临时私有目录和回环对端。真实 QQ 验收与本地回归测试分别记录，见 [验证记录](validation.md)、[OneBot 能力](ONEBOT11.md) 和 [支持矩阵](tong-api-support.md)。
