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

启动不需要签名环境变量；通过网页配置 Tong.sign 地址和密钥，并持久化到私有目录。仅支持 Tong.sign 的 Linux `/api/tong/v1`、Mac `/api/tong/macos/v1` 生命周期及统一 `/api/sign/request`，旧 `/v1` 签名适配已删除，不再提供协议选择。本地不生成 token 或监听签名端口，外部 API 错误不会触发本地回退。主服务 `/v1/contexts*` 及 `/api/sign/*` 返回 404。

登录由 Bot 构造 QQ 请求、绑定实际连接和 sequence、调用外部 API 取得签名，然后发送 QQ 请求，再回交真实登录结果。实际生命周期见 `crates/runtime/src/remote.rs`、`remote/tong.rs`、`login.rs` 和 `account.rs`；回环契约测试位于 `crates/server/tests/tong_sign.rs`。

管理启动接口返回 200 表示账号任务已启动，不表示 QQ 已登录。Mac 已有票据默认直接建立绑定原账号的签名 owner 和 D2 连接，完成安全 token 准备、注册和首个有效 D2 心跳，跳过 KeyExchange/EasyLogin；不要求存在 A1，也不重写旧票据。只有首次注册或首个心跳的同账号 D2 回包明确拒绝时，才关闭旧连接和 owner，用原 A1 回退一次真实 KeyExchange/EasyLogin。签名错误、身份不符、畸形响应、取消或上线后错误不触发此回退。Linux 签名服务仍要求真实登录结果及 account 初始化，因此保留 EasyLogin。显式设备确认和二维码续期仍走各自原流程。管理台仅在 `fetching-qr`、`waiting-for-scan`、`waiting-for-confirmation` 阶段请求二维码。进入认证、注册、恢复或在线阶段后取消二维码轮询，后端对这些运行阶段返回 204，不返回旧二维码。

已有票据恢复成功后保留当前 TCP、单调 sequence 和签名 owner 的实际连接绑定，不再关闭并建立第二条连接。Linux/Mac 的 EasyLogin（及显式设备确认续接）回包先暂停读取；只有登录响应认证、账号绑定和新票据格式校验成功后，才一次性安装新的 D2 解密密钥，保存票据，并移交账号任务。账号安装观察器和请求队列后恢复读取，保留紧随登录回包的加密推送。之后仍要成功注册和验证首个 D2 心跳；旧票据存在或新密钥安装不代表在线。失败保持原有关闭/取消语义，普通 QR/A1 的连接边界不变。

签名服务的 `DEVICE_SIGNING_BUSY` / `DEVICE_OWNER_BUSY` 映射为 `SIGNING_DEVICE_BUSY`，表示同一设备仍有未关闭的签名上下文；`SESSION_STORE_BUSY` 映射为 `SIGNING_DEVICE_STORE_BUSY`，与 Bot 本地账号存储锁区分。`sign-http` 日志记录接口类别、HTTP 状态和已知远端错误码，不记录凭据、正文、上下文 ID 或任意远端错误文本。正常结束、停止及登录连接建立失败会等待签名上下文关闭；强制终止后的旧上下文仍需停止旧实例或等待签名服务按其空闲回收配置释放，不通过换设备、重发登录或清除票据绕过占用。

Tong.sign 能力接口的 `profiles` 数组被转换为客户端内部能力结构，按所选 profile 检查 `cold_signing=true`、`full_lifecycle=true`、固定 transport；Mac 另检查固定策略，创建回执必须为 revision 1。它不提供设备模板；Mac 使用固定 Darwin `22.6.0`，GUID 来自独立 Mac SDK owner。Linux 新实例 `osVersion` 使用 `TONG_BOT_DEVICE_OS_VERSION`、本机 Linux kernel release 或非 Linux 宿主默认协议模板 `6.8.0`。该值保存在账号设备中，不声称是远端签名宿主的实际检测结果。已有设备不改写。

## Linux O3 生成与转发边界

Tong.Bot 不生成或修改“干净报告”。Tong.sign 的 `linux-o3-fixed-healthy-v1` 策略固定四个文件 `wrapper.node/application.asar/major.node/package.json` 的检测字段为字符串 `"1"`，检测列表为 `[]`；这是策略输出，不是实测证明。GUID、签名身份、运行命令行、真实 UI 输入和通道错误不被该策略改写。签名的 `fixed-zero-v1` 是另一项策略。

Bot 通过 `actions next {connection_generation,seq}` 串行取得安全或 O3 任务。服务端优先选择安全任务；返回 `request:null` 表示空闲，不表示 token 已认证。正文、命令、签名及 callback 均来自同一个 owner；安全首次建链 `SsoEstablishShareKey` 与后续 `SsoSecureAccess` 分别按服务端命令发送。

- 单次签名响应使用 `sign/token/extra`；`next` 内嵌 `signature` 依当前服务端实现仍使用 `sec_sign/sec_token/sec_extra`，分别解析，不调用旧签名入口。
- 登录阶段在真实冷连接上拉取任务，包括匿名 O3；账号阶段复用 owner 锁处理安全和报告。任务请求至少间隔 5 秒，空闲指数退避到 60 秒；QQ Alive/D2 心跳保持原有职责。每次空闲拉取也消耗服务端台账额度。
- TCP `write` 确认至少写出一个字节后通知 `dispatched`；不等待完整 QQ 回包。回包必须匹配当前 socket、seq、command、账号及加密类型，登录正文继续按原流程解码验证。
- O3 回包保留实际 `sso_retcode`、正文长度；没有数字传输错误的匹配回包才使用 `transport_error:0`。明确安全 SSO 错误用 `security_failed`，未知网络错误不伪造错误码。报告超时、发送异常和取消回交 `unknown`，该报告不重发、不接受迟到完成。
- 安全/登录已写出后的未知结果通知 `timed_out`，阻止继续签名或自动重连推进；安全尚未发送时用 `cancel_security`，尚未发送的登录请求保留 Prepared 直到关闭。当前 Bot 超时后退出本次流程，不实现迟到登录回包恢复或自动验证码/短信继续。
- 尚未接入新的宿主 `ui_report` 事件来源，密码、验证码或短信交互尚未扩展；Mac 已接入独立 QR/A1、KeyExchange/EasyLogin、安全和报告路径（见专页）。保留已有 QR/A1 与 KeyExchange/EasyLogin 流程，不制造这些能力。

生命周期 `generation`、SDK `sdk_generation` 和签名 owner 的 `connection_generation` 分开保存。连接回执还绑定实际 TCP 对象身份，账号在线状态中的连接计数不替代服务端代次。创建及具有状态快照的生命周期回执严格校验代次；`next`、`complete_report` 等服务端不提供快照的回执不会要求 Mac `progress`，也不发起补查 GET。

每个逻辑 HTTP 变更持有固定 Idempotency-Key、路径和原始 JSON 字节。响应丢失只用原键、原正文对账，最多 3 次 HTTP 传输、总期限 45 秒；首次收到确定的拒绝不重试；已经出现未知结果后，对账期间的限流或接入拒绝不能证明原操作未执行，仍保留未知状态。等待 future 被取消后，有限对账仍继续，回执用于收尾而不授权再次发送 QQ 包。新逻辑操作才生成新键。对账仍无法确认时保留内存台账并禁止同 endpoint/device 新建 owner，返回 `SIGNING_HTTP_OUTCOME_UNKNOWN` / `SIGNING_OWNER_UNRESOLVED`；不自动 retry/cancel/rebuild 掩盖未知结果。进程退出后不恢复此内存台账或旧安全 token。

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
