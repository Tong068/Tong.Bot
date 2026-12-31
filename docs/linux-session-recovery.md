# Linux 已有会话恢复（54395）

日期：2026-12-06。Bot 在 master、Tong.sign 在 main 工作，没有部署或重启现有服务。

## 证据等级与固定目标

使用用户已经打开的唯一 IDA 会话（PID 52640，现有 MCP 端点 127.0.0.1:13337）。未重开、替换、关闭数据库。数据库为 `F:\备份\LinuxQQ_3.2.35_261103\opt\QQ\resources\app\wrapper.node.i64`；输入是同目录的 `wrapper.node`，ELF x86-64 / metapc，image base=0，因此本文地址同时是 RVA。SHA-256：`dc5209e20002735e31a20c9cded0a807d1db4779277dec66c9221ea28a870328`，对应固定 LinuxQQ 3.2.35-54395 / `V1_LNX_NQ_3.2.35_54395_GW_B`。目录中的 261103 不作为 build 号。

下表是本次现有数据库的反编译、交叉引用和常量表复核；不是官方客户端动态抓包，也不是 QQ 服务器验收。原始伪代码保存在忽略目录 `artifacts/linux-restore/ida/`。沿用 SnowLuma 的既有 SDK 研究时，以当前数据库复核初始化、账号比较和 getter；没有把历史研究运行当作本次真实账号测试。Lagrange.Core 仅作只读参考，不作为官方行为证据。

| 地址/调用关系 | 观测到的内容 | 可以得出的结论/边界 |
| --- | --- | --- |
| `34ce500 → 34cc1c0 / 34ccad0 / 34ce080` | EnsureOpen 重新打开 `login.db`；创建/迁移 `login_table`、`login_misc_data_table`，旧表名为 quick_login_table / misc_data_table | 保存的登录记录来自本地数据库；不能把此登录记录数据库当作安全 sec_token 的磁盘缓存 |
| `34d1d20 → callback vtable 8e7e688+48 → 34d3910` | 发出记录查询，回调读取字段1000作为账号、1001/1007等字符串、1004二进制；1004经 `347ab40` 转换后写入记录+200（存在标志+224），最后持锁替换 manager+576 的账号树 | 将数据库加载与后续 GetLoginInfo 查询连接起来；记录+200与 QuickLogin 传给 EasyLogin 的 A1 blob 对应。其他字段不凭编号猜名称 |
| `347ab40 → 34faba0 / 34fabe0 → 3479aa0` | DecryptDataOtherOS 取16字节设备 GUID 值，读取16字节向量及密文，解密成功后再解析记录数据 | 旧登录记录的 A1 存储与设备材料有关；这里只确认调用和长度，不把它扩大为 D2 或安全 token 的完整磁盘格式结论 |
| `34a3450 → 3487700 → 34d2130` | QuickLogin 调用 GetLoginInfo；账号文本转整数后在 manager+576 的账号树中查询，持锁复制记录 | 保存的登录记录确实按账号检索。这里是内存记录读取，不声称已经还原全部磁盘格式 |
| `3487700 → 3487b90` | 有登录记录分支复制 A1 数据并调用 SendEasyLoginRequest | 此官方默认快捷登录路径确实使用 EasyLogin；不能据此证明官方所有冷启动均省略它 |
| `29dbb50 → 29db4b0 → 29e50f0 → MSF vtable+144 → 35286a0` | startNT 要求非空 UID；SessionInit 要求已初始化 MSF、非零 UIN，复制会话票据并创建新回调 | 账号 SDK 初始化由会话配置驱动，不是 SDK 内置的 EasyLogin 成功码检查 |
| `354db50` | config+0 UIN 转文本到 service+552；config+32 UID→+576；票据 blob +240/+264/+288→+600/+624/+648；`354e521` notifyLoginSuccess；`354ed78` connect | 会话/连接初始化消费已提供的账号与票据。blob 名称必须结合调用方/协议解释，不仅凭偏移给每个 blob 命名 |
| `35286a0 → 351fb20 → 3522650 → 6850dd5 → 6851289` | 新回调大小 0xb8；初始化 guard 清零；回调+64 QUA、+88 UIN、+112 device | SDK 账号、设备和版本在初始化绑定；不会因单次请求的 transport UIN 自动改变 |
| `6851289`、`6859f84` | 对 incoming UIN 与旧值做 strncmp；写 SDK config+0x60 | 账号相同/改变有不同缓存语义；生产模型保留原有前缀身份限制 |
| `68558c1`、`68558fc → 6be350c` | 更新 token store 当前账号、请求标志/时间并清 cache160；保留账号 token map 和签名状态 | cache160、已认证 token、SDK nonce/计数不是同一个缓存，不能一律清空或恢复 |
| `3521810 → 684c14b / 6859ac5` | SetSessionId 存连接/session id、通知 channel callback | 连接事件与账号 SDK 初始化是独立生命周期；不能用 connect 伪造账号登录成功 |
| `6830b70`（账号消费 `6830c80/6830c85`） | getter 读 SDK UIN、账号 token 表；expiry 必须大于 now，剩余不足 300 秒刷新、请求间隔至少 60 秒；非零账号文本长度门 | 无 token 时可进入真正安全任务，不要求重做密码登录。是否被 QQ 接受仍需真实旧会话验证 |
| `66415a0` | MSF-NG SendHeartBeat 生成 Heartbeat.Alive，正文 4 字节，超时 3000ms | Alive 是连接保活，不作为 D2 登录有效的证据 |
| `44cf100 → 44d75d0 → 44dee10` | MsgStatus OnLine 解码输入，构造请求后通过会话 registry 中的对象 vtable+208 发送 `StatusService.Register` | 找到了独立 Register 的真实发送链；不是从 Lagrange 的命令名推测。字符串未完整出现在 IDA 字符串索引，通过字节搜索定位并复核引用 |
| `44df450 → 44d7dc0 → 44d82e0` | 外层 result 非零回报失败；成功后解析正文，字段1非零为注册业务失败、字段2为错误信息；正常结果安排心跳 timer、限制间隔120–500 | 独立注册响应先检查 SSO、再检查正文。原生安排定时心跳，Tong 额外要求首个心跳通过才对外展示在线 |
| `44d9310 / 44de790 → 44d93a0 → 44e0260 → 44e0600` | StartHeartBeat 构造字段1=1、字段2静默状态、字段3电池状态、字段4触发时间；发送 `StatusService.SsoHeartBeat`；回调检查 result、protobuf 解码、读取响应字段3并限制120–500秒 | 与现有 Bot 的心跳字段一致。Tong 恢复入口要求字段3显式存在是保守的宿主验证策略；不是声称原生 protobuf 解码强制字段存在 |
| `42f5d50 → 42f56c0` | RegisterProxy 响应读取字段7的在线结果，再读结果字段1/消息字段2；失败时按 flag 0x40 决定重试 | 官方还存在 InfoSync/RegisterProxy 在线路径。没有把它与 Tong 的独立 StatusService.Register 混为一谈；generic 注册失败不能自动解释为票据过期 |
| 枚举表 `9032980`，映射函数 `67bed10` | 47 个字符串长度/整数条目，函数按数字查名称；`9032a58=-10001 SSO_D2_EXPIRED`、`9032b00=-10003 SSO_INVALID_A2D2` | 有数值映射支持的明确票据拒绝分类，不仅是字符串猜测 |
| `665e1d0`、`674aa90`、`35554e0 → 355a430 → 355a470` | SSO 错误经过队列/回调上报；多个不同错误码参与处理。-10119 协商版本，-10113 加密协商；-10006 身份不符，-10004 连接绑定问题 | 不是所有 SSO 错误都需要重新登录。未追到每个官方 UI 错误最终是否自动 QuickLogin，故本实现只采用明确的票据错误集合 |

没有找到足以证明 **Linux 安全 token 可跨进程从磁盘恢复** 的证据。`29b63d0/29b7360` 属于第三方 sig/PT4token，不是 sec_token 缓存。当前实现刻意不持久化/导入 Linux sec_token。服务重启后使用真实 provider、系统熵、固定 peer、公钥验签与 GCM/配置校验重新获取；进程内同一 owner 的已认证账号 token map 可由 `start_next(saved)` 复用，仍检查账号和过期时间。Bot 新建上下文不会自动获取别的上下文 token。

## 实现与接口

Tong.sign 新增独立 `flow.kind=saved`：`SavedTickets → SessionVerified → Account`。正常登录的 `AwaitingAccountSdk → initialize_account` 和 `LOGIN_SUCCESS_REQUIRED` 判断保留；恢复没有提交 `succeeded`。token 有效性是独立的 `token_valid_until`，不随 phase 变为 Account 自动成立。

恢复接口见 Tong.sign 的 `docs/sign-service.md`。宿主先在当前上下文执行 connect，然后 `begin_recovery` 预留注册/心跳序号，得到 60 秒有效的一次性 attempt。绑定上下文、SDK/生命周期代次、账号 UIN/UID、deviceId、连接代次及两个序号。**Bot 负责 QQ 响应验证**：当前 socket、序号和命令匹配、D2Key 解密、账号一致、SSO 成功、注册结果有效及首个心跳字段3存在且格式合法后，才能提交 `verify_recovery`。签名服务不接收 QQ 原始票据，也不声称独立验过 QQ 会话。随后 `initialize_recovered_account` 才执行实际 SDK 重初始化。

HTTP 操作继续使用鉴权和幂等收据；不同 key 的重复验证、旧连接/旧 attempt、错账号/设备均拒绝。取消/重试、上下文释放和代次变化清理恢复句柄；已验证但未初始化不能切换连接。崩溃后旧 context/boot ID 无效，磁盘只保留设备/profile/wrapper 绑定，不导入 QQ/安全状态。Store 改为持久 lock inode + OS 文件锁，进程退出自动释放；不删除仍可能被其他进程持有的 inode。

Bot 默认有合法保存票据且未显式要求设备确认时尝试：签名 owner 与 TCP 并行准备 → Alive → 旧 D2 注册 → 首个有效 D2 心跳 → host 验证 → SDK 初始化 → 安全 token 与普通业务签名能力验证 → `online-verified`。签名就绪等待有 75 秒上限并响应取消/断线；尊重 SDK 节流，不反复强制请求。普通签名能力探针不发送消息；本地测试另外实际发出签名业务包至 loopback 对端。

快路径成功没有 KeyExchange/EasyLogin。无 A1 也能尝试恢复；D2 首次验证前，仅 **关联且同账号的 D2 加密注册/心跳响应** 中 `-10001/-10003` 触发一次 EasyLogin 回退。先关闭旧连接和 owner，再走现有登录流程，成功后复用登录连接。回退需要 A1；缺失时返回 `EASY_LOGIN_A1_MISSING`，管理界面的现有二维码续期/重新扫码入口可用。网络错误走有限连接重试；身份、畸形响应、签名服务错误直接保留各自错误，不伪装票据过期。首个有效心跳后立即关闭回退资格，之后的签名、重连注册、业务错误不会再次登录。

快路径失败不写票据文件；正常 EasyLogin 的新票据通过既有结构/账号/响应校验后才保存，不把任意错误响应覆盖到原文件。公共在线状态要求 `online-verified`，不会把签名准备期间的内部心跳时间误显示为在线。

## 计时规则

`login-timing` 不含票据、密钥或 token。`saved_signer_open` 与 `tcp_connect` 是并行子阶段，禁止相加。`saved_restore_prepare` 是包含两者、连接绑定和 Alive 的墙钟时间；`connect_to_online` 从该准备结果交接后开始。二者可顺序相加估算单次恢复，注册、首个心跳及 `saved_signing_ready` 都是后者的子阶段，不能再次加入总时间。注册/首个心跳请求计数各1；签名准备分别记录 security/report 请求数及普通签名探针数1。重连每代单独计数，回退另外记录 `saved_ticket_fallback`。

`TONG_TEST_TIMING=1 cargo test --locked -p tong-runtime linux_saved_success -- --nocapture` 可复现本地阶段日志和命令次数。loopback 时延、合成对端的 token 或票据有效性不代表真实 QQ 提速；真实延迟、实际旧票据接受率与完整安全任务耗时待指定账号验证。

## 回归与部署

### 运行中签名服务重启恢复（2026-12-07）

Linux 和 Mac 账号创建签名上下文时记录 `boot_id`。同一签名端点的在线账号共享启动代次检测。控制通道 v2 在握手和核对时校验 `boot_id`，建立连接后立即唤醒检测任务。通道不可用时每 15 秒共享查询一次 `/healthz`。账号只比较订阅之后的检测结果，HTTP 在途时恢复的 WS 优先提供代次。健康请求独立于签名 owner 锁。

共享探测遇到网络故障、HTTP 429 或 5xx 时，分别等待 1 秒和 2 秒重试。连续三次失败时，旧服务按原规则启动恢复，支持 v2 的端点继续共享探测和重连，等待代次或实际签名结果。明确的鉴权拒绝直接返回。检测到 `boot_id` 变化，或签名操作报告 `SIGNING_CONTEXT_EXPIRED`、`SIGNING_SERVER_DISCONNECTED`、`SIGNING_HTTP_OUTCOME_UNKNOWN` 时触发恢复。

恢复先关闭旧 QQ 连接及其业务消费者，撤销公开在线状态，然后保持 Bot 进程与账号存储锁，以 1、2、4、8、16、30 秒间隔加最多 500 毫秒抖动持续重试，直到恢复或用户停止账号。同一端点最多并发恢复 8 个签名上下文，HTTP 变更请求并发上限为 24。服务启动标识变化时可废弃旧服务的上下文，同一服务进程则必须先对账并关闭旧 owner。HTTP 结果未知时仅使用原幂等键和原正文获取收据，收据不授予重发 QQ 包的权限。创建响应丢失时也先对账并关闭孤立 owner，再创建新的上下文。

新上下文使用保存的同账号、同设备会话，重新建立 QQ 连接；Linux 再执行注册、D2 心跳、恢复证明、SDK 初始化、安全任务与普通签名能力检查。上下文是否需要恢复验证与首次登录回退资格分别保存，重建上下文不会重新开启 EasyLogin 回退。Mac 使用现有账号绑定、安全初始化和 D2 验证流程。QQ 拒绝旧票据、鉴权/身份/协议/安全校验错误不会无限重试或被当成服务重启。恢复期间不排队跨连接重发业务请求。

新增本地测试覆盖验证途中服务重启、上线后连续两次重启、无业务流量的启动标识检测、同一服务进程长时间不可用后恢复、退避等待取消、恢复后 QQ 明确拒绝旧票据、Mac 在线重启恢复，以及创建/关闭收据丢失后的相同幂等键对账。所有 QQ 数据包仅发送至 loopback 模拟对端；未进行官方客户端动态验证或真实 QQ 验收。

本轮 Windows 验证：workspace 393 项测试通过，1 项既有真实账号验收忽略；前端 125 项测试、类型检查与构建通过；fmt 和 core/runtime 的 all-targets 严格 Clippy 通过。整个 workspace 严格 Clippy 仍受 server 中既有 38 条诊断阻塞。Release workspace 构建、隔离双实例管理 API/静态网页 HTTP 冒烟通过。Tong.sign 源码未修改，未部署或重启现有服务。

本地矩阵覆盖无 A1 的有效旧会话、无/有模拟 token、注册过期/心跳无效后的单次回退、EasyLogin 拒绝、缺少 A1、错账号/设备、畸形注册/空心跳、普通 SSO 失败、初始化/注册取消、注册断线、上线后重连、重连后票据错误不回退、服务 context 丢失、安全任务拒绝、业务错误不回退和实际 loopback 签名业务包。core 单测使用合成 peer 的真实 GCM/ECDSA 验证，不是生产 token 导入；HTTP smoke 使用真实 LoginSigner/provider 验证准备和坏回包拒绝，不能据此宣称 QQ 安全任务成功。

完整执行结果、构建路径和剩余限制见同目录的 `linux-session-recovery-validation.md`。部署时先升级 **Linux x64 Tong.sign**，确认 `session_recovery.revision=1` 且 `full_lifecycle=true`，再升级 Bot。旧签名服务不满足能力时明确返回 `SIGN_RECOVERY_UNSUPPORTED`，不会偷偷退回登录。服务升级应正常退出旧进程后再启动新版本，避免混用旧版会删除锁文件的实现。此任务未执行部署、现有服务重启或向他人发送消息。
