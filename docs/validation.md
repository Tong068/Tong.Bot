# 验证记录

## 0.1.4 媒体发送、OneBot 多连接与合并转发预览（2026-12-08）

视频上传保留原始文件，移除非 H.264 视频的强制转码；显式提供封面时跳过截帧，并按实际图片格式上报封面。WebP、BMP、TIFF 与已有 PNG、JPEG、GIF 一样保留原始字节，支持动画 WebP 和多页 TIFF 的元数据；上传服务器连接失败时尝试备用地址，已发送请求的响应丢失不重试。

同一账号允许多个同类型 OneBot 连接，按连接 ID 独立管理凭据、状态与生命周期。新增、编辑、删除或回滚某个连接时保留其他连接；同账号重名及监听端口冲突校验仍生效。旧配置可恢复。

合并转发预览按消息段生成 `[图片]`、`[视频]` 等可读文字，群聊默认标题为“群聊的聊天记录”，摘要显示实际节点总数；普通与嵌套转发共用默认值，自定义标题、摘要和预览保留。OneBot `raw_message` 的 CQ 码输出不变。

修复后的服务端全量测试通过：179 项单元测试、16 项集成测试，另 2 项需外部条件的测试默认忽略。媒体回归、双 WebSocket 独立收发及回滚、17 项转发测试在 Windows/Linux 均通过；Linux 全工作区全目标/全特性编译和隔离启动检查通过。服务器已部署这些修复，已核验进程二进制校验和、健康检查和原有连接配置恢复。上述自动化测试使用合成数据；真实图片发送与最终转发卡片显示待用户重新发送确认。

版本同步为 0.1.4 后，Rust 全目标/全特性编译、格式与 diff 检查通过；前端 128 项测试、类型检查及生产构建通过。发布包由 `v0.1.4` 标签触发现有 GitHub Actions 流程生成。

## 0.1.3 Cookie 域名兼容（2026-12-07）

修复 `get_cookies` / `get_credentials` 在 QQ 不签发可选 `p_skey` 时整次失败的问题：保留同一账号实际取得的通用 `skey`、`uin`，token 优先使用 `p_skey`，缺失时使用 `skey`。`docs.qq.com` 等域名的登录跳转缺少通用 Cookie 时，通过群服务入口补取 `.qq.com` Cookie；Cookie 域、过期、身份及连接代次检查保留，内部依赖域名票据的业务请求仍明确要求 `p_skey`。错误日志增加域名及明确的域名票据拒绝原因。

修复后的 `cargo test --locked --workspace` 共 418 项通过、0 失败、1 项原有真实账号探针默认忽略；`cargo check --locked --workspace --all-targets --all-features`、格式和 diff 检查通过。新增合成 SSO 队列与 HTTP 登录网关测试，覆盖 8 个域名拒绝、文档域名补取、缺失可选票据、其他协议拒绝、账号离线、身份不符及连接代次变化。

版本同步后，Rust 全目标/全特性编译检查通过；前端首次与 Rust 编译并发测试时 4 项等待超时，单独复跑原命令后 128 项全部通过，类型检查及生产构建通过。

通过现有 Mac 账号的 SSO 通道及登录跳转单独验证 jiuli 初始化查询的 19 个域名：均取得匹配账号的通用 Cookie，11 个取得 `p_skey`，另 8 个未签发域名票据；诊断仅输出 Cookie 名称和存在性，临时诊断插件已清理。该验证没有替换服务器二进制，不代表这些域名的所有业务接口均可使用通用票据。版本同步为 0.1.3，发布产物由 `v0.1.3` 标签触发现有 GitHub Actions 流程构建。

## 0.1.2 日志与签名恢复（2026-12-07）

包含签名服务重启后的账号恢复、统一活动日志、ICQQ 风格的图片等消息段标记、请求关联、重复状态合并，以及 Web 日志筛选和分段切换控件；删除日志正文前重复拼接的昵称。

本轮本地验证：Rust 全工作区测试 404 项通过、1 项真实账号探针默认忽略；前端 128 项测试通过；9 项浏览器检查覆盖图片摘要、媒体标记、筛选、键盘切换、深色主题和手机布局；临时实例验证 text/json/auto 三种启动日志。测试使用本地合成数据，没有执行真实 QQ 收发验收。

发布版本同步为 0.1.2 后，Rust 全目标/全特性编译检查、格式检查、前端类型检查及生产构建通过。发布包由 `v0.1.2` 标签触发既有 GitHub Actions 流程生成。

同日重新发布 0.1.2：程序及 Compose 默认改为 `TONG_LOG_FORMAT=text`；修正图片附带 ExtraInfo、匿名发送者信息和普通 GeneralFlags 时误报未解析内容，保留真正未知内容、畸形字段和未展开长消息的提示，并在日志详情中提供字段编号。Rust 全工作区 408 项测试通过、1 项真实探针默认忽略，全目标/全特性编译、格式及 diff 检查通过；临时实例验证未设置格式时的重定向输出为文本，以及显式 text/json/auto 三种模式。未执行真实 QQ 收发验收。

## Tong.sign 12 月 7 日协议适配（2026-12-07）

只读核对 Tong.sign 当日提交 `170b994`、`361d261`、`00ce2dd`，在 Tong.Bot 的 master 上适配 Mac 登录观察、普通/A2 共享通道命令、SSO reserve tag22 状态透传和 feature2 关闭时的空签名。服务端 AES、签名 token 混合与熵源修正不需要客户端复刻。现行契约见 [Mac 协议支持](mac-protocol.md)。

本地 HTTP/TCP 合成测试覆盖：QR 确认不冒充登录、A1/EasyLogin 成功通知、保存票据经注册和 D2 验证后触发强制刷新、缓存 token 保留、HTTP 原键重试、同账号通知保留未完成句柄、断线不重复通知、身份切换清除登录观察；四种通道命令和报告的空签名封包；reserve 状态缺失/缺字段/正负值/畸形输入；状态为零的无密文报告回执。Linux 签名长度和普通业务的 O3 禁入限制保持原检查。

`cargo test --locked --workspace`：390 项通过，1 个需真实账号的只读探针按默认设置忽略。`cargo check --locked --workspace --all-targets --all-features`、`cargo fmt --all -- --check`、`git diff --check` 通过。Windows 媒体工具构建需 libclang，按 CI 固定版本 18.1.1 安装到忽略目录 `target/validation-python`，通过当前命令的 `LIBCLANG_PATH` 使用。日志位于 `target/tong-sign-adaptation-tests.log` 和 `target/tong-sign-adaptation-check.log`。

未执行官方客户端对照、真实 Tong.sign/QQ 服务器验收或生产部署；本地合成回执不证明 QQ 接受新请求。Tong.sign 工作区未修改。

0.1.1 发布前同步 Cargo workspace、Cargo.lock 和前端包版本；版本更新后 `cargo check --locked --workspace --all-targets --all-features`、格式与 diff 检查通过，前端 125 项测试及含类型检查的生产构建通过。发布产物由 `v0.1.1` 标签触发既有 GitHub Actions 流程构建。

日期：2026-12-06（Asia/Shanghai）。当前后端为仓库根目录的 Rust Cargo workspace。当前签名模式为外部 API。本文下方“目录整理阶段”保留删除内置 sign 前的历史验证；早期其他后端的构建和在线验收不能作为当前 Rust 版本的验收证据。

## Mac 旧票据直接上线（2026-12-06）

继续只读核对本机 Tong.sign 的独立 Mac API、identity/token 缓存和 Linux signing_lifecycle。修正上一轮将所有 Tong.sign 路径都视为必须 EasyLogin 的判断：Linux `Account` 阶段确实要求实际登录结果及 `initialize_account`；Mac 则独立绑定当前账号并验证安全 token，不依赖 Linux 的登录状态机。未修改 Tong.sign 或 Lagrange.Core。

Mac 普通启动已有会话时，签名 owner 初始化与 D2 TCP 并行准备，Alive 后移交同一连接，完成实际安全任务（已有有效 token 时复用）、InfoSync 注册和首个同账号 D2 心跳；不发送 KeyExchange/EasyLogin，不写回旧票据，也不要求 A1。仅首次注册/首个心跳的 D2 回包明确拒绝时，先关闭原连接和 owner，再用原 A1 回退一次实际 KeyExchange/EasyLogin，复用其新票据连接注册。未伪造签名登录成功，也未跳过 token 或心跳验证。显式二维码续期/特殊设备确认及 Linux 恢复流程保留。

合成 HTTP + QQ 回环验证：普通启动无 A1 也可完成上线和签名业务；签名缓存 token 有效时，上线只需 Alive、InfoSync、D2 心跳三个 QQ 请求；首次注册拒绝和首个心跳拒绝分别触发一次实际 P256/AES-GCM EasyLogin；EasyLogin 拒绝不覆盖原文件，换票据后再次注册被拒不重复登录。身份不符、畸形注册回包、安全任务拒绝、取消、上线后踢出，以及上线后断线重连的注册拒绝均不触发这次回退。各分支核对 owner 释放、票据保存和连接复用。

`cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client`：373 项通过，1 个真实探针默认忽略（`artifacts/saved-suite.log`）。追加缓存 token 和上线后重连分支后，`cargo test --locked -p tong-runtime --lib` 最终 93 项全部通过（`artifacts/saved-final-runtime.log`）。本次没有真实 QQ 快路径验收或同账号同网络速度对照；减少请求数不代表已测出实际节省秒数。

续接审查发现注册回包只有外层字段 7、缺失或为空的内层结果字段 2 时，原解析器会误报 `REGISTER_REJECTED`，触发不必要的 EasyLogin。新增测试先复现了该问题；现统一返回 `REGISTER_RESPONSE_EMPTY`。协议解析与账号完整启动回归同时覆盖缺失/空结果，确保不创建第二个 owner、不执行 EasyLogin、不修改原票据；非空的实际拒绝结果仍回退一次。

续接后的完整应用回归 `cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client` 共 **376 项通过，0 失败，1 项原有真实探针忽略**（`artifacts/saved-continuation-suite.log`），包含之前最后补充的缓存 token/重连分支和本轮不完整注册回包回归。Rust 格式检查与 `git diff --check` 通过。

最终 `cargo build --locked --release -p tong-server` 通过（`artifacts/saved-continuation-release.log`），已重新生成包含本轮修复的 `target/release/tong-server.exe`。改动保留在 master，未提交、未部署或重启实际服务；真实 QQ 快路径耗时仍待更新运行服务后测量。

## 对照 Lagrange 的已有登录态恢复（2026-12-06）

只读对照本机 `F:\备份\Lagrange.Core` 的现有源码，未修改参考项目。`WtExchangeLogic.LoginCore` 在非 TongSignProvider/TongMacSignProvider 模式下有 D2/A2 直接 Online 快路；Tong.sign 模式明确执行新签名上下文、KeyExchange、EasyLogin。`Online` 沿用连接，注册成功即标记在线，再启动心跳。Tong.Bot 保留必须的实际 EasyLogin 和首个有效 D2 心跳验证，但原来会在 EasyLogin 成功后关闭连接，再做 TCP、签名 connect/connection_reset 和 Alive。

本次消除这段重复建连：已有登录态的 Linux/Mac EasyLogin 成功后，将已认证的新密钥、原 TCP、原 sequence、连接起始时间及签名绑定一起续接至注册/心跳。传输层在登录回包处暂停，经过账号/票据校验后一次性安装 D2 密钥；账号安装观察器与队列后再恢复读取。签名初始化、真实 KeyExchange/EasyLogin 和注册/首个心跳未跳过，普通扫码 QR/A1 的连接安排不变。日志 `connect_to_online` 新增 `reused_login_connection` 标识复用。

验证重点：实际 Mac EasyLogin/特殊设备验证的最后登录回包与新 D2 加密推送合并写入，仍正确解码推送；只设置暂停序号不能提前安装密钥，重复安装被拒绝；Linux/Mac 账号复用单个回环连接完成注册、心跳和业务/推送；Mac 不发第二个 Alive 或 connection_reset，注册完成但心跳未返回时仍不在线。使用隔离合成票据和本地 peer，未连接真实 QQ。本次没有同账号同网络的 Lagrange/Tong.Bot 计时对照，因此只确认减少的往返，不给出实际节省秒数。

`cargo test --locked -p tong-runtime -p tong-server -p tong-client`：294 项通过，1 个真实探针默认忽略（`artifacts/resume-suite.log`）；Mac 实际登录驱动 8 项专项回归通过（`artifacts/resume-handoff-tests.log`）。`cargo build --locked --release -p tong-server` 通过，产物为 `target/release/tong-server.exe`，日志为 `artifacts/resume-release-build.log`。未部署或重启账号服务。

## QQ 二维码与上线延迟（2026-12-06）

在已有 master 改动上继续优化登录，不连接真实 QQ、不修改现有账号票据。

- 管理页订阅已有 SSE 中的 account 事件，沿用 80 ms 批处理，只刷新账号快照。重连、事件丢失时也重新读取，5 秒轮询保留为兜底；普通请求/消息日志不触发账号列表刷新，隐藏页面恢复可见时再读。
- 事件到来时若快照请求尚未完成，旧响应作废，并合并为完成后的一次新读取，避免错过上线或让旧状态覆盖新状态。二维码从 fetching-qr 变为就绪后立即取图，取消旧请求；启动成功后的其他资源刷新不再阻止二维码显示。
- 新扫码和保存票据恢复登录均并行进行签名 owner 初始化与 QQ TCP 建连。附着 owner、安全任务和登录报文仍按协议串行推进；提前建立的连接关闭或空闲超过 10 秒时，在发送任何 QQ 报文前重新建连。失败/取消继续清理连接和签名 owner，真实注册与首个 D2 心跳仍是上线条件。
- 增加 login-timing 日志：signer_open、tcp_connect、qr_fetch、qr_poll、a1_tcp_connect、a1、key_exchange/easy_login/device_login、connect_to_online。日志只记录 profile、phase、elapsed_ms 和错误码，不记录密钥或原始报文；最后一项从业务建连开始计时，不是整个扫码耗时。

Edge 本地生产网页 + 隔离 API/EventSource 模拟回归：QR_READY 事件到图片可见约 **270 ms**，上线事件到“QQ 已登录”约 **217 ms**。两项都未手动刷新，且在 1.5 秒断言期限内完成。此前固定等待来自账号快照 5 秒轮询和二维码 2 秒轮询；这些代码周期不是线上耗时测量。上述数字只表示本地页面收到就绪通知后的响应，不含 Tong.sign/QQ 耗时，也不是线上 P95。

前端 125 项测试及生产构建通过。浏览器复跑：构建 web 后设置 PLAYWRIGHT_MODULE，执行 `node web/tests/browser-accounts.cjs`。`cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client` 共 367 项通过，1 个真实探针默认忽略。Rust 回归涵盖并行准备、取消、签名失败、TCP 失败、创建中的 owner 对账释放、慢签名导致预连接关闭，以及原 Mac QR/A1/EasyLogin/设备验证和敏感日志检查。完整结果保存在 `artifacts/login-tests.log`。

`cargo build --locked --release -p tong-server` 通过，生成 `target/release/tong-server.exe`；日志为 `artifacts/login-release-build.log`。本轮未部署或重启实际服务；需要同步发布后端与 web/dist 才会生效，真实网络改善幅度待新版本登录计时确认。

## 后端存储与响应性能（2026-12-06）

本轮在原有 master 上优化后端；未部署、未连接真实 QQ。保留 SQLite DELETE journal 与 FULL 同步落盘级别。

- 消息、发送者身份与资源元数据在同一事务中写入；第一视图历史同步的消息与会话元数据批量原子提交。只有提交成功后才发布实时消息事件。
- 每个账号复用最多 2 个空闲 SQLite 连接；消息接收、最近会话和历史列表的数据库工作移到最多 8 个并行阻塞任务，消息接收仍按顺序提交。任务取消不会提前释放并发许可；推送写入、历史消息索引与第一视图同步持有共享账号文件锁至任务结束。
- `user_version=1` 一次性迁移增加每会话最新消息表、排序索引及事务内触发器，覆盖历史乱序、同秒序号、内容更新、删除和回滚；历史消息 ID 保持不变。
- 管理接口在首次序列化时加入 requestId，使用有大小上限的写入器；普通 Axum 错误、鉴权、QR 图片和 SSE 路径保持兼容。
- 账号状态只缓存已校验的公开存储摘要；每次通过文件大小、创建/修改时间及账号身份检查缓存是否有效，磁盘读取在线程池进行。不会缓存票据内容用于授权。
- 媒体下载和 Highway 上传复用各自 HTTP 客户端，保持原超时、重定向和代理策略；诊断事件广播共享 Arc，保留原来的序号、订阅边界和缺口处理。

Windows / Rust 1.97.1 / SQLite 3.46.0，Release + thin LTO，本机隔离模拟数据的中位数：

| 场景 | 优化前 | 优化后 |
| --- | ---: | ---: |
| 1 千历史消息、100 会话，取最近 10 会话 | 7.05 ms | 0.53 ms |
| 1 万历史消息、100 会话，取最近 10 会话 | 63.55 ms | 0.62 ms |
| 10 万历史消息、100 会话，取最近 10 会话 | 1026.12 ms | 0.53 ms |
| 单条文本消息落库，无 sender UID | 9.20 ms | 6.72 ms |
| 单条文本消息落库，含 sender UID | 11.99 ms | 6.69 ms |
| 32 个模拟账号状态快照，无登录票据 | 10.78 ms | 4.44 ms |
| 约 4 MB JSON 完整响应构造 | 20.04 ms | 7.44 ms |
| 约 16 MB 调试 JSON 完整响应构造 | 80.85 ms | 30.45 ms |

最近会话执行计划由全消息扫描及临时排序变成 latest_messages_time 索引遍历与消息主键查找；每组预热一次、测量 9 次。单条落库每组 300 条，优化后按生产账号生命周期持有连接池。另测 300 条历史消息一次同步事务约 21.36 ms；该批量值不等同于实时消息吞吐。状态快照每组预热后测 31 次。

JSON 对比每组 11 次：旧路径为 Axum Json 序列化、收集、解析、补 requestId、再次序列化；新路径直接包含生产 api_json 模块，响应内容逐字节相同。输入克隆不计入计时，计入最终响应字节收集，不含网络。这组完整构造测试与前次只测额外解析/序列化的审计数字口径不同。以上均不是线上 P95 或网络时延承诺。

原始记录：`artifacts/backend-performance/run-01/result.json`、`optimized-01/result.json`、`snapshot-01/snapshot.json`、`snapshot-optimized-01/snapshot.json`、`json-optimized-01/json.json`。隔离测量工具位于同目录的 Cargo.toml/src/main.rs；使用其独立 target 目录构建，运行时传入新的输出目录，避免混用旧样本。

验证：runtime/server 完整回归 285 项通过、1 项原有真实探测跳过；最终取消/关闭逻辑调整后再次完整复跑，同样 285 项通过、1 项跳过；响应封装与 HTTP 鉴权/日志测试额外复测 4 项通过。应用工作区（core/runtime/server/client）所有 target 检查通过；最终 Release 构建和隔离浏览器冒烟通过（初始化、登录、配置保存、离线账号、全部页面、主题与桌面/手机布局）。全 workspace 检查被未改动的 tong-media-tool/silk-codec 构建环境阻断：本机未找到 libclang.dll；未修改媒体编解码依赖或工具链。

本轮未把所有小型数据库查找与通知写入异步化，也未改 OneBot HTTP 上报顺序或推送背压策略。首次打开旧库仍有一次性索引回填开销。


## 管理网页性能优化（2026-12-06）

在现有 master 修改，保留用户已有 README 改动。工作台只订阅事件流连接状态，概览和日志按所需快照订阅；普通诊断事件不再复制 QQ 日志数组。账号和节点派生数据复用引用。调试活动继续保留跨标签记录，但隐藏或浏览器后台时不刷新列表；可见时按 100 ms 合批，超过 40 条使用虚拟列表。暂停仍关闭订阅，清空不会被尚未刷新的批次恢复，过期连接回调被忽略；展开状态、筛选和消息草稿保留。时间显示复用 Intl.DateTimeFormat，消息构建的联系人查询推迟到首次打开。

登录、工作台和各功能页面按需加载，共享标签工具从页面模块移出；首次键盘导航等待目标标题挂载后转移焦点。构建最后一步生成 Brotli/gzip 文件，避免 Vite 改写依赖后压缩内容过期。内置服务提供内容协商、Vary、哈希资源 immutable 缓存、HTML 重新校验和缺失资源 404；API 仍为 no-store。

验证结果：

- `npm test --prefix web -- --reporter=dot`：12 个文件、120 项通过，包括新增的订阅隔离、后台缓冲、合批、暂停迟到回调、清空及草稿保留回归。
- `npm run build --prefix web`：TypeScript 与生产构建通过；入口 JS 从 552.16 kB 降为 244.25 kB，各路由独立加载。构建生成的 54 个压缩副本解压后与原文件逐字节一致。
- `cargo test --locked -p tong-server --quiet`：178 项通过、1 项既有真实探针忽略。包含编码选择、q=0 禁用压缩、缓存策略、缺失资源以及原管理/OneBot 回归。`cargo build --locked -p tong-server` 通过。
- `web/tests/browser-smoke.cjs`：临时目录、真实本地 Rust 服务与签名 fixture 通过。实际 HTTP 验证 Brotli/gzip/identity、解压一致、304、HTML/API 缓存隔离及缺失 chunk；首次设置、登录退出、所有路由、主题和移动导航通过。
- `browser-debug.cjs`、`browser-shell.cjs`、`browser-layout.cjs`：调试台交互、桌面/移动导航与首次懒加载键盘焦点、5 个视口的 58 项弹窗检查通过。
- `browser-performance.cjs`：生产包、模拟 10 个账号及合成事件；活动缓冲 300 条时可见 DOM 约 17 行，隐藏页无活动行，展开后跨标签恢复、滚动到第 300 条和筛选均通过。
- `git diff --check`、新增 Rust 模块 rustfmt、浏览器脚本语法检查通过。

性能测量使用本机 Edge 158，无头模式、4 倍 CPU 降速；页面加载另限制 200,000 字节/秒及 150 ms 延迟，三次冷加载取中位数。所有 API 数据为本地合成数据，未接入真实 QQ。

| 指标 | 优化前 | 优化后 |
| --- | ---: | ---: |
| 概览首次数据出现 | 5.42 秒 | 2.49 秒 |
| 首次内容绘制 FCP | 4.35 秒 | 1.08 秒 |
| 概览加载的 JS/CSS 编码后大小 | 650,165 字节（无压缩） | 156,409 字节（Brotli） |
| 活动页隐藏、持续活动更新：约 4 秒内主线程工作 | 4,101 ms | 171 ms |
| 同场景长任务数量 | 21 | 0 |
| 两路事件更新、活动页可见：长任务数量 | 10 | 0 |
| 活动记录挂载行数 | 300 | 17 |

这是不同运行时刻的实验样本，不是线上延迟或固定吞吐保证；事件定时器配置为 10 ms，受浏览器调度影响，各轮实际发出的事件数不同，原始记录保留 emitted 和时长。优化后高负载测试接收了更多事件，仍显著减少主线程工作。原始基线位于 `artifacts/perf-audit/result.json`，优化后交互记录为 `artifacts/web-performance/result.json`，最终压缩加载记录为 `artifacts/web-performance/compressed.json`。最后一轮只调整共享主题样式的加载归属，未改变已测量的事件处理逻辑。

复跑：先构建前后端，设置 `PLAYWRIGHT_MODULE` 指向可用 Playwright，执行 `node web/tests/browser-performance.cjs` 与 `node web/tests/browser-performance.cjs --compressed`。本轮未提交、未部署或重启实际账号服务；需要同步发布新的后端和完整网页产物才能启用服务器压缩与缓存。

## Mac 真实端到端验收完成（2026-12-06）

用户要求重新生成后，08:31:52 取得真实 QR，08:32:16.821 收到 QR_SCANNED；08:32:19.027 的 Mac `qr_poll / wtlogin.trans_emp / connection_generation=1` 确认回包触发 `MAC_QR_SPECIAL_LOGIN_UNSUPPORTED`。此错误唯一条件为 TLV 0x3f 非空、0x18 缺失；该次没有 A1 登录、注册或 D2 心跳，也没有创建恢复发送意图。旧二维码、原始 Unknown 发送结果和所有账号数据保留，proof 未持久化。

补齐显式 Account::confirm_device 入口：原账号 KeyExchange/EasyLogin 的认证回包必须为 140022011 且具有非空设备挑战；保持同次 NT 会话、原 A1、当前 QQ 连接及 SDK owner，通过含 TLV 0x11 的验证 QR 取得匹配账号的 0x3f proof，再调用专用 EasyLoginUnusualDevice。默认启动和普通 QR 不自动切换，Linux 路径不变。失败不替换票据；只有真实新票据、注册及 D2 心跳才可进入验收发送。

- `cargo check --locked -p tong-server -p tong-client --all-targets`：通过。
- `cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client`：345 通过、0 失败、1 个真实探针默认忽略。随后经实际参考解析器确认 proof 可附带普通票据，保留扩展而不安装这些票据；相关 core 的 10 项 mac_reference/mac_responses 测试复跑通过。
- `cargo build --locked -p tong-server` 和验收 example：最终源码构建通过。日志 `.private/mac-device-{check,tests,build,driver}.log`。
- 参考仓库只读，私有副本实际运行带挑战的 WtLogin 构造器、UnusualEasyLoginService 请求构造器及 TransEmpService proof 解析器；分别核对 QR 完整解密字节、NT 解密字段、proof-only 与附带普通票据的确认结构。日志 `.private/mac-device-reference-final.log`。
- 新回归覆盖认证/身份绑定、错误账号、缺失挑战、空/超长/重复 proof、截断、取消、失败保留旧票据和 SDK 收尾；传输测试覆盖 NT 回包暂停、恢复及取消，避免提前关闭或误解码 coalesced D2 推送。本轮未修改前端。

08:44:52 启动最终构建，只运行原 Mac 实例。此次 KeyExchange 后的普通 EasyLogin 已直接成功，没有再次收到 140022011，因此**新加入的特殊续接分支仅有合成/参考验证，未在最终真实尝试中执行**；未再生成二维码，也不需要用户重复扫码。此次成功不能作为该新增分支已真实验证的证据。

| 最终验收阶段 | 实际证据（Asia/Shanghai） |
| --- | --- |
| 真实 QR / 用户扫码 | 08:31:52 QR_READY，08:32:16.821 QR_SCANNED；用户回复“已确认”，08:32:19 确认回包为 proof-only。更早 03:43 的扫码已实际完成 A1 并保存原账号票据 |
| 真实 QQ 在线 | 08:44:53.480 REGISTER_OK，08:44:53.556 D2_AUTHENTICATED，当前账号连接 generation=1；08:50:53.769 第二次 D2 心跳成功，heartbeatCount=2。管理网页 Mac 行显示在线/已登录/认证就绪，Linux 行仍停止 |
| 发送前对账 | 指定群远端历史扫描 30 条、覆盖原尝试时间窗口、指定文本匹配 0 条；原未写出的 Unknown 尝试另有计数与死锁路径证据，原结果保留 |
| 单条发送 | 08:44:54.183 完成唯一 MessageSvc.PbSendMsg 写出，08:44:54.354 QQ 业务回复 server-accepted / businessCode=0 / normal-response，messageSequence=2579。仅一个恢复发送意图，无重发 |
| 群历史确认 | 认证管理页 get_group_msg_history(group=1043469453,count=1) 返回 source=qq、partial=false，唯一消息的 message_seq=2579、当前 Bot 发送者、raw_message 精确等于 `Tong.Bot Mac 协议验收测试`；qq_message_id=731391180，qq_message_uid=72057594769319116，本地 message_id=1 |

历史解码器仍将字段 9/37/16 记录为 unsupportedFields，completeText=false，所以首次自动 `history-result.json` 的完整文本断言为 false；未删除该结果或放宽解析检查。后续只读群历史核对与 QQ 业务成功回执共同确认目标文本送达，解码完整性仍单独保留为未满足。不得把“发送成功”解释为全部消息扩展字段已实现。

脱敏总证据为 `.private/mac-acceptance/acceptance-final.json`；对应 `pre-send-history.json`、`send-recovery-started.json`、`send-recovery-result.json`、`history-ui-reconciliation.json` 均以 create_new + sync_all 保存，发送防重标记继续保留。实际日志 `.private/mac-live-device-20261206-084452.jsonl` 只出现一次 MESSAGE_FRAME_WRITTEN。服务保留在线，未再重启；未向其他目标发送、未改 Tong.sign、未提交或部署。本次限定的真实 QR、用户确认、QQ 在线和指定群单条文本验收已完成。

## Mac SECURITY_PROTO_FIELDS 与此前真实验收过程（2026-12-06）

在现有 master 和现有 Mac 实例直接修复，保留此前未提交改动及设备/票据；未创建分支、worktree 或提交。Tong.sign 与参考仓库只读。03:34:31 实际重现 `qr_fetch / wtlogin.trans_emp / connection_generation=1 / qr.d1` 的 `SECURITY_PROTO_FIELDS`：D1 的字段 8/wire 0 被客户端白名单拒绝。字段 2/3/8 的类型、长度为 2/68、2/32、0/1；不保存真实 QR 正文作为 fixture。参考生成解析器跳过字段 8，实际 TransEmpService.Parse 已接受脱敏结构重建样本。

修复 Mac D1 对字段 8 的兼容解析，保持其他 schema、类型、长度、重复和必需条件。新增 2 项 core 回归和 1 项实际 Rust QR/A1 回环驱动，覆盖该故障、相邻非法编码与 Linux/Mac 契约分离。普通日志仅有结构化诊断；账号与消息正文日志在真实验收进程关闭。

| 验证阶段 | 当前结果 |
| --- | --- |
| Lagrange 实际参考解析器 | 通过；私有副本运行，新增 tag8 合成样本，无真实凭证 |
| 本地 Rust check/test/build | 最新全套 341 通过、0 失败、1 个真实探针默认忽略；cargo check 全 targets、tong-server debug 构建通过，验收 example 随当前源码构建。先前 D1 修复轮 336、发送死锁修复轮 337、实例隔离轮 340 通过 |
| 真实二维码取得 | 03:39:51 首次真实 QR 后过期；按用户要求重新生成，03:43:06 第二次 QR_READY，保存为私有目录 qr-attempt-2.png 并展示 |
| 用户扫码确认 | 用户回复“已确认”；03:43:37 QR_SCANNED，03:43:41.459 A1_STARTED |
| 真实 QQ 在线 | 03:43:42.009 TICKETS_ISSUED，03:43:42.148 REGISTER_OK，03:43:42.231 当前账号连接 generation=1 的 D2_AUTHENTICATED，heartbeatCount=1；证明该次真实上线，非当前持续在线保证 |
| 群 1043469453 单条文本 | 03:43:42 已记录一次发送意图；发生签名等待死锁，停止后返回 CONNECTION_CLOSED / Unknown。没有业务成功回执，未宣布发送成功，原始结果保留 |
| 恢复与实例冲突 | 03:57:31 EasyLogin 被拒绝。04:15:44 修复后的服务已完成原 Mac 身份绑定，两实例 pendingLogin=false；04:15:45 真实恢复诊断为 Head.ErrorInfo.ErrCode=140022011（参考定义 LOGIN_ERROR_UNUSUAL_DEVICE），非字段解码失败。尚未发起恢复发送 |

本地验收工具 `crates/server/examples/mac_acceptance.rs` 显式要求环境开关，调用当前 server/router、Manager 和 Account，不改认证配置、不启动其他实例。`.private/mac-acceptance/send-started.json` 以 create_new + sync_all 在发送前落盘；存在后任何重跑均禁止再次发送。只有确认当前连接注册与 D2 心跳的 online 状态，并存在本地发送触发标记时才调用既有 `Account::send`。结果未知仍保留标记；回执与群历史对账分开保存。它不根据 HTTP 200 或本地入队判定成功。

首次发送的诊断证据：03:50:08 认证管理接口 nc_get_packet_status 显示该连接完成写出 3 包/1151 字节，分别为 Alive、注册和首次 D2 心跳；结合签名 future 持锁且尚未进入业务 dispatch 的路径确认消息未开始写出。03:50:51 连接取消关闭，旧进程退出。`.private/mac-acceptance/not-written-reconciliation.json` 保留该结论及计数局限，`send-result.json` 的 Unknown 原样保留。恢复发送还必须查询指定群历史并覆盖原尝试时间窗口，确认目标文本不存在；使用独立 create_new 的 send-recovery-started.json 防止再次恢复发送。任何对账不完整或出现匹配消息均停止，不盲目重发。

实例修复回归覆盖 Linux/Mac 同 UIN 绑定与重新打开、原票据字节不变、同 profile 重复拒绝、同一次 snapshot 中两个待绑定实例竞争、导入预览/导入一致以及同 QQ 两实例的 OneBot/活动流隔离。仅 UIN 查找遇到多个实例必须显式选 UUID。网页验证使用已有管理员会话，无认证重置。

04:15 恢复失败位于 Mac profile、phase=easy_login、command=trpc.login.ecdh.EcdhService.SsoNTLoginEasyLogin、connection_generation=1、decode_layer=nt_login.head.error。认证解密通过，服务端要求异常设备验证；该特殊续接分支仍拒绝。按用户本次真实验收授权显式 renew_qr，原设备和旧票据保留到新 A1 成功；不自动回退、不伪造在线。此时整体验收仍未完成。

04:16 的显式 QR 更新暴露第二个客户端问题：已有 Mac 票据却把 SDK 身份切成匿名。04:20:53 脱敏实际动作回执依次为 identity(token_ready=false, security_ready=true)、配置请求完成(token_installed=false, security_ready=false)、report_next，以及 next(request=null, token_ready=false)。Tong.sign 已有账号 token 不能给匿名签名；客户端更新路径丢失了身份。网页现场确认 Mac 已正确显示绑定 QQ，ACCOUNT_ALREADY_EXISTS 消失，当前停在该安全准备错误。

修正为：仅当同 profile/设备名/GUID 的现存 Mac 票据通过校验，显式 QR 更新保留该账号身份；首次 QR 仍匿名，Linux 路径保持原契约。运行参考仓库的私有副本，实际调用非零合成 UIN 的普通 BuildTransEmp31(null)/BuildTransEmp12 和 SSO 构造器，增加 qr_owned/poll_owned/sso_qr_owned 三个 fixture；完整 Rust 字节对照通过。新增完整 QR/A1 驱动回归验证 SDK identity、code2d、OICQ、SSO 和确认账号一致。未修改服务端、不删除设备或旧票据、不支持未实现的 ST/特殊验证分支。

04:30:47 当前构建成功取得已绑定身份的真实 QR（598 字节 PNG，私有文件 qr-1796502647250475.png），网页扫码弹窗实际显示图像与等待扫码状态，账户冲突消失；04:32:48 未扫码过期，未当作协议失败。需再次展示有效 QR 等待用户操作。最新本地全套 341/0/1、check/debug/example 构建通过，记录在 `.private/mac-owned-{check,tests,build,driver}.log`。本次未修改前端源码，无新增前端构建；浏览器验证连接真实本地后端。恢复发送标记尚未创建，尚无指定群消息成功证据。

原服务无活跃账号，退出后留下的 owner 标记在核实原 PID 已结束、锁无占用后归档到 `.private/mac-live-retired-owner-*.lock`；设备、票据和注册表未删除或重建。后续验收工具通过 shutdown 标记走正常 close 释放 owner。当前日志位于 `.private/mac-live-*`，均不入 Git。

## Mac OICQ 响应分支修复（2026-12-06）

针对用户报告的 `OICQ_RESPONSE_BRANCH`，发现 Mac 回包的 flag、encryptType、state 曾共同套用 Linux 全零断言。现拆分 Mac 响应解密：共享密钥、state=180 的本次随机密钥、type=4 的嵌套 ECDH；保留 Linux 原条件。Mac QR 同时按参考 schema 解析 GenInfo 和非零响应元数据，不依赖 Linux TLV 0x1C；2 秒轮询和 120 秒本地等待窗口分别标明来源和策略。仅凭用户错误码无法判定当次加密类型，也未据此宣称真实二维码恢复。

新增 `mac_responses` 五项测试覆盖实际参考解析器接受的合成回包、压缩/非压缩公钥、跨尝试随机密钥拒绝、错误密钥、非法曲线点、完整截断检查、绑定字段、未知加密类型、Mac QR 元数据、轮询状态和缺失/特殊票据。实际 Rust QR/A1 回环驱动改用该 ECDH 响应基准，验证二维码落盘、扫码等待期间匿名报告、身份更新及后续 A1。回包数据独立合成，不是 QQ 抓包。

| 检查 | 本次结果 |
| --- | --- |
| `cargo check --locked -p tong-server -p tong-client --all-targets` | 通过 |
| `cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client` | 32 个测试目标，333 通过、0 失败、1 个既有真实 QQ 探针默认忽略；包含 Linux 安全/O3、业务、OneBot、管理首次设置和持久化回归 |
| `cargo build --locked -p tong-server` | 通过；更新 `target/debug/tong-server.exe`，未启动真实账号 |
| Lagrange 参考运行 | 私有源码副本内 63 项 adapter/contract 检查通过（其中 Mac 40 项）；实际 WtLogin/SSO 构造器及 WtLogin/TransEmpService 响应解析器均执行通过 |
| 来源与格式 | 39 项只读来源、2 份 fixture 哈希验证通过；本次 Rust 文件 rustfmt、Python 语法和 `git diff --check` 通过 |
| 前端 | 本次未修改或重跑；前一轮 117 项测试、构建、profile 浏览器验收和首次设置两条浏览器路径的结果见下表 |

OICQ 失败日志仅追加三字节公开分支信息，不记录包、账号或票据。WtSessionTicketKey/ST QR、特殊 proof、验证码和短信流程仍明确不支持，不试解其他密钥或回退 Linux。所有新验证仅使用本地 HTTP fixture、回环 QQ peer 和参考解析器；没有真实 QQ 登录、消息或生产部署。日志位于忽略目录 `.private/mac-response-{check,tests,build,reproduce}.log`；来源和响应 fixture 见 [来源清单](mac-profile-sources.json)，复现见 [参考测试说明](../scripts/mac-reference/README.md)。

## Linux / Mac QQ profile 客户端与 Tong.sign（2026-12-06，前一阶段）

在既有 `master` 直接实施，未建分支、worktree、提交或生产部署。Tong.sign 只读；当时[来源清单](mac-profile-sources.json) 的 35 项 SHA-256 均与本地文件相同，并记录实际参考构造器生成的合成 wire fixture（随后响应解析修复扩充为 39 项）。Mac 固定为 `macos-x64-7.0.3-54395`，签名仍只使用 Tong.sign。现有 Linux 路径与旧 Linux 数据兼容；Mac 设备、票据和账号 profile 必须一致。

严格 Mac HTTP fixture 与 Linux fixture 独立，未知路由、字段、旧动作和错误次序直接拒绝。Mac 单次签名、context/identity、安全/刷新、`report_next`/`report_complete`、重连/close、丢失响应同键同正文对账、取消、未知 QQ 发送、过期 handle、额度及服务端拒绝都有合成测试。回环 TCP peer 验证实际 Mac QR/A1、KeyExchange/EasyLogin、InfoSync 注册、D2 心跳及签名业务的发送与匹配回包；回包是合成数据，不构成真实 QQ 接受证据。管理测试检查首次管理员设置、签名地址/密钥保存、能力测试、创建 Linux/Mac、不可用提示、profile 固定和重启恢复。

| 检查 | 本轮结果 |
| --- | --- |
| `cargo check --locked -p tong-server -p tong-client --all-targets` | 通过；当前实际 crate 名是 `tong-*`，用户列出的 `snowluma-*` 为旧名 |
| `cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client` | 31 个测试目标，328 通过、0 失败、1 个既有真实 QQ 探针按默认忽略；包含封包交叉验证、冷匿名报告及阶段超时 |
| `cargo build --locked -p tong-server` | 通过；用户关闭运行中的服务后生成最终 debug 可执行文件，未启动真实账号 |
| Lagrange 参考客户端运行 | 在私有副本运行其 63 项本地 adapter/contract 检查（其中 Mac 40 项），再运行真实 WtLogin/SSO 构造器导出合成字节；复现脚本也再次通过 |
| `npm test --prefix web` | 12 个文件、117 项通过 |
| `npm run build --prefix web` | TypeScript 和 Vite 构建通过；保留现有入口 JS 超过 500 kB 的 Vite 提示 |
| `node web/tests/browser-profiles.cjs` | 本机 Edge 无头浏览器及严格本地 API fixture 通过：Mac 能力不可用提示、显式 Linux/Mac 选择与保存、刷新后 profile 展示、已创建实例不可修改 profile |
| `node web/tests/browser-smoke.cjs` | 最终 debug 二进制、本地临时数据与能力 fixture 通过；普通与 `TONG_TEST_SKIP_SIGN=1` 两轮覆盖首次管理员设置、签名配置保存/测试、刷新、重登、离线建号、页面导航及密钥不回显 |
| 参考、格式与隔离 | 35 项只读来源哈希一致、`git diff --check` 通过；无真实 QQ 登录、真实消息发送或生产部署 |

针对用户二维码前 `REQUEST_TIMEOUT`，已追到 C# 字段类型并运行构造器：Mac OICQ 内部 sequence=0，app-client version 为 ushort，位于 22–23，密文偏移 75；QR TLV 0x1D 的 version 为 byte。此前“偏移 77 / 参考测试矛盾”的判断错误，已纠正。参考测试在偏移 20 读取 int32，读到的是 short 0 + ushort 13172。另修正 A1 SSO 账号固定为 0，以及冷 Mac SSO 缺失显式空 UID。`mac_reference` 两项跨语言测试核对完整解密字段、ECDH、QR/轮询/A1、安全/报告 SSO 与 Alive，而非只断言自己构造的常量。

三个新增静默回环测试分别截断 Alive、安全和二维码匹配回包，验证对应 `MAC_*_TIMEOUT`、实际写出 Unknown、禁止重发、正确收尾、close、无会话/二维码落盘及敏感日志。实际 QR/A1 驱动测试额外验证扫码等待阶段的匿名 O3：SDK 原正文通过冷连接发送，匹配回包后只完成一次，再更新账号身份。O3 使用服务的固定检测策略，不宣称执行 macOS 检测扫描。

旧日志不足以确定当次超时阶段；这批本地测试不证明真实 QQ 二维码已经恢复。密码、验证码、短信及特殊设备续接未实现；Mac 收藏表情与旧群语音下载在证据不足时明确拒绝。其他 OneBot 业务未逐项进行 Mac 验证，既有业务矩阵不能据此解释为全部 Mac 已支持；详细范围见 [Mac 协议说明](mac-protocol.md)。

## 当前：WebUI 初始化、等待反馈与弹窗修复（2026-12-05）

在既有 `master` 上实施，保留工作区已有的 Rust 迁移及前端改动。初始化合并管理员与签名表单，`POST /admin/api/setup` 直接签发会话；允许跳过签名，保存失败只重试签名，网络结果不确定时先读取会话。PBKDF2 改用 `ring`，保留 SHA-256、600,000 轮及旧凭据格式；验证期间释放凭据锁，签发会话前再次确认凭据。签名健康检查采用 15 秒共享缓存、并发合并及配置版本隔离，页面先返回“检测中”。

- `npm test --prefix web -- --reporter=dot`：8 个文件、77 项通过。覆盖一次提交无需登录、重复点击、签名失败重试、主动跳过、丢失响应恢复、并发初始化、字符/字节校验、测试取消和迟到结果、静态配置不轮询、超时与中文错误提示。
- `npm run build --prefix web`：TypeScript 和生产构建通过。登录背景为静态装饰，移除强制 Motion 分块；入口 JS 406.32 kB（gzip 129.33 kB），调试页按需加载。
- `cargo test --locked -p tong-server --quiet`：172 项通过、0 失败，1 项既有实机探针忽略。包含 3 项初始化/签名 HTTP 集成测试；验证旧凭据算法向量、并发初始化、Cookie/CSRF、改密会话撤销、密钥不回显及重启恢复。
- 签名 fixture 验证：阻塞探测期间面板读取正常；密钥错误明确返回 `SIGNING_UNAUTHORIZED`；测试及健康检查在 10 秒上限内结束；新鲜缓存不重复调用，15 秒后合并刷新；更换配置后旧探测不能覆盖新状态。
- `cargo build --locked --release -p tong-server`、修改的 Rust 文件 `rustfmt --check`、`git diff --check`：通过。
- `web/tests/browser-smoke.cjs`：release 后端、临时数据目录和本地合成签名服务通过。完整初始化只请求一次 setup、不请求 login；签名测试/保存、离线建号、六个页面、主题、密钥不回显、刷新、退出及再次登录正常。设置 `TONG_TEST_SKIP_SIGN=1` 的第二轮也通过，覆盖主动跳过后刷新、重登直达面板及补充签名配置。
- `web/tests/browser-layout.cjs`：58 个弹窗检查通过，页面错误 0。覆盖 1440×1000、768×900、390×844、320×568、390×400，普通弹窗中心坐标、视口边界、内部溢出、Tab/Esc/焦点恢复、侧栏悬停不移动正文；六个页面的空数据、读取失败、长名称和地址，以及浅/深主题。普通弹窗使用显式 `margin:auto`，抽屉独立贴边；修复长地址撑宽概览网格。

本机隔离 HTTP 单次测量（毫秒，非统计基准）：

| 操作 | 优化前 debug | 优化后 debug | 优化后 release |
| --- | ---: | ---: | ---: |
| 创建管理员并返回 | 6690 | 1733.9 | 106.6 |
| 管理员登录 | 7414 | 1479.6 | 108.2 |
| 保存签名配置 | 未测量 | 7.9 | 5.5 |
| 测试签名连接（本地 fixture） | 未测量 | 28.3 | 3.2 |
| 读取签名健康状态 | 未测量 | 1.9 | 1.1 |

优化前 setup 只创建管理员，优化后还返回会话，首次设置不再重复执行登录验证。外部真实签名服务耗时不计作前端性能；未采集优化前 release，不能用 debug/release 跨模式比较改进比例。

结果位于忽略的 `artifacts/webui/performance.json`、`artifacts/webui/result.json`、`artifacts/webui/skip-sign/result.json` 和 `artifacts/webui-layout/result.json`，同目录保存截图。浏览器使用本机 Edge 与模拟视口；未连接真实 QQ、未做实体手机验收或生产部署。

复跑浏览器：先构建前后端，设置 `PLAYWRIGHT_MODULE` 为 Playwright 模块路径；`TONG_TEST_BINARY` 可指定 release 可执行文件，未设置时使用 debug。执行 `node web/tests/browser-smoke.cjs` 和 `node web/tests/browser-layout.cjs`；设置 `TONG_TEST_SKIP_SIGN=1` 可复跑跳过签名路径。

## Tong.sign 单次签名与任务拉取（2026-12-05）

依据 Tong.sign `docs/sign-request.md`，只读核对 `src/dto.rs`、`src/state.rs`、路由及 Linux 核心生命周期；未修改 Tong.sign。正常签名只调用 `/api/sign/request`，安全/O3 使用 `actions next`，删除上下文 GET、两步 bind 和旧 sec-sign 调用。服务端当前的任务内嵌 `signature` 仍为 `sec_sign/sec_token/sec_extra`，与单次签名的 `sign/token/extra` 分别验证。

严格 fixture 位于 `crates/runtime/tests/support/tong.rs`，只接受明确路由、动作和字段集合；认证、JSON Content-Type、幂等键及禁用 headers 均断言。未知路由、旧调用或不合法顺序直接失败；同键对账要求原始正文逐字节一致。回环 QQ peer 使用合成密文和正文，验证实际 TCP 写出、匹配与收尾，但不证明 QQ 服务端接受。

覆盖范围：QR 获取/轮询/A1、KeyExchange/EasyLogin、SDK 初始化、安全优先于 O3、首次建链与 SecureAccess 刷新、匿名报告、空闲退避、普通签名 callback:null、登录 callback 全部绑定字段、独立代次与重连、跨 socket 回调拒绝、HTTP 已执行但响应丢失、取消中的签名/创建/初始化、同键回执不重复发送、写出后超时/取消、O3 unknown 终态、安全错误真实 SSO code、额度耗尽与 close。对账耗尽测试验证最多三次传输及同设备禁止新建；签名与 QQ 发送的未知状态分开保留。

- `cargo check --locked -p tong-server -p tong-client --all-targets`：通过。
- `cargo test --locked -p tong-runtime -p tong-server -p tong-client`（最终运行加 `--quiet` 仅压缩输出）：231 项通过，0 失败，1 项真实 QQ 探针忽略；runtime 61 项、server 170 项，client 编译及测试目标通过。
- `cargo test --locked -p tong-core`：59 项通过，0 失败；包含新冷连接任务封包、QR/A1 解码及 EasyLogin 密码学合成测试。
- 修改的 Rust 文件逐文件 `rustfmt --check`、`git diff --check` 和修改的 Python 脚本语法检查通过。
- 管理设置、辅助客户端和只读探针复查：继续使用能力接口，无被删除的实例/上下文查询；主服务禁止本地签名的检查补充 `/api/sign/request`。

前端源码本次未修改；网页配置的 HTTP 集成回归包含首次创建管理员、签名测试不落盘、保存/密钥不回显与重启恢复。本次没有运行真实 QQ 登录、收发消息、生产部署或 Docker；验证码/短信/Mac、宿主新增 UI 报告和超时后的迟到回包恢复未扩展。内存对账记录不跨进程恢复。

## 历史：仅保留 Tong.sign

2026-12-05：删除旧 `/v1` 签名传输、运行时分支及网页协议选择；账号登录、辅助客户端和只读探针统一使用 Tong.sign。签名页面仅填写地址与密钥，继续使用原生必填/长度校验及显式测试与保存。

- `cargo test --locked -p tong-runtime -p tong-server -p tong-client`：212 项通过（runtime 42、server 170），1 项授权实机探针默认忽略，0 失败。包含 Tong.sign QR/A1、EasyLogin、账号 SDK、安全回调、O3 与取消契约。
- `cargo check --locked -p tong-server -p tong-client --all-targets`：通过，覆盖辅助客户端最终配置文件调整。
- 新增配置升级回归：已有 Tong.sign 标记和无标记配置均保留；新配置不序列化 protocol；旧签名配置停用且不复用旧密钥；旧协议保存和测试请求均拒绝。
- `npm test --prefix web`：69 项通过；`npm run build --prefix web`：TypeScript 和生产构建通过。
- `node web/tests/browser-smoke.cjs`：Edge 实测通过；签名 fixture 只接受 Tong.sign 能力路径及响应格式，网页已无协议选择。首次设置、登录、签名测试/保存、重载、各页面及手机布局均通过，页面错误 0。截图位于忽略的 `artifacts/webui/`。
- 修改的 Rust 文件逐文件 rustfmt 检查、PowerShell/Python/Node 脚本语法和 `git diff --check` 均通过。

已保存的旧签名 `sign.json` 保留原文件但不加载，管理员需通过网页保存 Tong.sign 地址与密钥。辅助客户端旧 `connection.json` 不再加载，改用 `tong-connection.json`。生产运行时不存在旧签名调用或降级分支。本轮未连接真实 QQ 或部署生产服务。

## WebUI 迁移与首次设置（此前阶段）

2026-12-05：迁入并适配 SnowLuma WebUI 主题、基础控件和控制台框架；新增网页初始化管理员、修改密码、签名配置持久化及测试连接。无管理员/签名环境变量时可直接启动管理台，未配置签名时 `/readyz` 返回 503。

- `npm run build --prefix web`：TypeScript 和 Vite 生产构建通过，调试与动效独立分块。
- `npm test --prefix web`：8 个文件、69 项测试通过。
- `cargo test --locked -p tong-core -p tong-runtime -p tong-server`：core/runtime、server 单元及 account_transfer/http/onebot 目标通过；在旧 roles 启动断言处中止。该断言已按零配置启动契约更新，随后单独补跑 roles（3 项）、setup（1 项）、tong_sign（2 项）及三个 crate 的 doc-tests 全部通过。既有授权实机探针仍忽略。
- `setup.rs` 使用真实隔离 HTTP 验证并发初始化只允许一次、弱密码拒绝、Origin/CSRF、未认证访问拒绝、签名测试不落盘、密钥不回显、版本冲突、换地址不复用密钥、重启恢复以及改密撤销会话。
- `roles.rs` 启动实际服务进程，验证未设置和空字符串旧配置都可进入首次设置；无签名配置 readiness 返回 503。
- `web/tests/browser-smoke.cjs` 使用本机 Edge 无头浏览器、随机临时数据目录及合成签名能力服务，验证首次创建/登录、签名测试与保存、离线建号、六个页面、深色模式、390px 手机布局、移动导航和退出。截图和结果保存在忽略的 `artifacts/webui/`；不连接真实 QQ。
- PowerShell 启动脚本语法检查通过；SnowLuma 原许可与新增运行时依赖声明随静态构建提供。

浏览器脚本需要安装 Playwright；可设置 `PLAYWRIGHT_MODULE` 指向已有模块，`PLAYWRIGHT_CHANNEL` 默认为 `msedge`，后端默认 `target/debug/tong-server`。构建好前后端后执行 `node web/tests/browser-smoke.cjs`。

本轮未执行真实 QQ 扫码/收发消息、Docker 构建或生产部署。以下保留此前阶段记录。

## 历史：仅外部签名 API

删除了本地签名服务、算法、状态机、平台采集和 O3 正文生成器；主入口必需外部地址和凭据，默认 `tong-v1`。外部 API 失败没有本地回退。

| 检查 | 结果 |
| --- | --- |
| Rust core/runtime/server/client | 各测试目标合计 266 项通过、1 项实机探针忽略；包含 QQ 登录/传输、账号/迁移、OneBot、外部 API 契约和配置拒绝 |
| 签名服务移除 | 本地 `/v1/contexts*` 与 `/api/sign/*` 全方法 404；缺少/非法配置在创建数据目录前失败；远端断开时 `/readyz` 返回 503 |
| Tong.sign 能力适配 | 真实 `profiles` 契约、完整生命周期检查、协议路径和设备模板回归通过 |
| 发布构建 | `cargo build --locked --release -p tong-server` 通过 |
| 发布版隔离 HTTP | 两个 Rust 进程连接独立合成 HTTP 能力 API，实例创建/编辑、共享 OneBot 调试、管理认证、Origin/CSRF、catalog、静态 JS、已移除路由均通过；无 Windows CRUD 跳过，测试子进程已退出 |
| 文档与脚本 | Rust doc-tests、PowerShell/Python/shell 语法、目标 Rust 文件格式和 diff 检查通过 |

全套测试首次在旧测试错误响应断言处停止；修正测试以符合既有管理 API 后，补跑 HTTP/OneBot/roles/Tong.sign 剩余测试目标全部通过。汇总仅计入每个成功目标一次。日志位于忽略的 `.private/external-sign-tests.log`、`external-sign-api-tests.log`、`external-sign-build.log`、`external-sign-smoke.log`、`external-sign-doc-tests.log`。

发布版测试使用 `scripts/sign-api-fixture.py`，只返回合成能力数据，POST 签名请求明确拒绝。它不属于生产签名实现。可在 Windows/Linux 运行：

```powershell
python scripts/linux-smoke.py target/release web/dist
```

本轮没有真实 QQ 登录/消息、生产部署或 O3 完整契约验收。固定健康报告策略在外部 Tong.sign 中；当时 Bot 的登录前 pump、unknown/错误回执存在缺口；现行实现详见 [协议说明](protocol.md#o3-生成与转发边界)。前端代码本轮未变，沿用下方前一阶段构建产物；Docker 和可选音频工具限制仍见历史记录。

## 目录整理阶段（删除内置 sign 前）

- 后端源码统一到 `crates/`；`Cargo.toml`、`Cargo.lock` 和 `rust-toolchain.toml` 位于仓库根目录。
- 默认 Cargo 成员为 `tong-server`，构建输出位于 `target/`；React 前端继续使用 `web/dist/`。
- 启动脚本和 Docker 使用根目录 workspace；Docker 编译上下文包含 `docs/onebot-actions.json` 与 `docs/onebot-local-extensions.json`。
- 修复内嵌签名服务随机端口注册：客户端连接监听器实际分配的地址，避免使用端口 `0`；隔离 HTTP 检查加入签名服务健康断言。
- 隔离启动脚本正确移除并恢复环境变量、等待进程健康后返回；HTTP 检查正确处理 HEAD 空响应，并单独记录 Windows 原生 profile 限制。

## 目录整理阶段检查（历史）

| 检查 | 结果 |
| --- | --- |
| Rust core/runtime/server/client | `cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client`：303 项通过，0 失败，1 项授权实机探针默认忽略 |
| Rust Release 构建 | `cargo build --locked --release -p tong-server` 及默认 `cargo build --locked --release` 均通过 |
| 前端测试 | `npm test --prefix web`：7 个文件、63 项通过 |
| 前端构建 | `npm run build --prefix web`：TypeScript 与 Vite 生产构建通过 |
| workspace 元数据 | 根路径、5 个 crate、默认服务成员及 `target/` 输出目录正确 |
| 隔离 Windows 发布进程 | 两实例启动、健康、生产 JS 静态资源、管理登录/登出、内嵌签名连通性、Origin/CSRF、catalog、旧 `/api` 全方法 404 均通过；测试进程已停止 |
| 脚本与改动检查 | PowerShell/Python 语法、Linux 启动脚本 shell 语法、服务入口 rustfmt、`git diff --check` 通过 |
| 可选音频工具 | `cargo test --workspace --locked` 在 `silk-codec` 的 bindgen 阶段因本机缺少 `libclang` 失败；默认服务不依赖该工具，主后端测试与构建单独运行 |
| Docker | 本机无 Docker CLI，未执行镜像构建或 Compose 启动 |

主后端测试使用合成协议数据、临时账号目录和回环 HTTP/SSO；本轮不执行真实 QQ 登录、消息或上线部署。各业务能力此前的实机/合成证据继续见 [OneBot 记录](ONEBOT11.md) 和 [支持矩阵](tong-api-support.md)。

历史版本 Windows 发布进程使用内嵌 signer 时，创建 Linux QQ 账号返回 `503 SIGN_PROFILE_UNAVAILABLE`，因为该宿主没有 Linux 设备模板来源。检查脚本在 Windows 上验证这一精确拒绝并标记账号 CRUD/调试分发为跳过，不将其计为成功；Linux 检查仍要求创建成功。相关业务行为在 Rust 合成集成测试中覆盖。HTTP 签名连通性不等同于当前宿主可提供完整 QQ 登录签名生命周期。

## 复现命令

在仓库根目录运行：

```powershell
cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client
cargo build --locked --release -p tong-server
npm test --prefix web
npm run build --prefix web
```

可选 `tong-media-tool` 使用 `silk-codec` 原生构建，需要 C 编译环境和 libclang；安装相应工具并设置 `LIBCLANG_PATH` 后可运行 `cargo test --workspace --locked`。

Windows 隔离 HTTP 检查会启动两个无 QQ 票据的临时部署及一个独立 Python 能力 API fixture；fixture 不生成签名，拒绝所有签名 POST。脚本拒绝覆盖已存在的测试进程清单；测试凭据只保存在 Git 忽略的私有目录，并通过进程环境传给检查程序。

```powershell
pwsh -File scripts/start-test-deployments.ps1
try {
    $state = Get-Content -LiteralPath .private/test-deployments.json -Raw | ConvertFrom-Json
    $env:TONG_TEST_USERNAME = $state.username
    $env:TONG_TEST_PASSWORD = $state.password
    python scripts/http-checks.py
    if ($LASTEXITCODE -ne 0) { throw 'HTTP checks failed.' }
} finally {
    Remove-Item Env:TONG_TEST_USERNAME,Env:TONG_TEST_PASSWORD -ErrorAction SilentlyContinue
    pwsh -File scripts/stop-test-deployments.ps1
}
```

Linux 部署可使用 `scripts/linux-startup-check.sh <发布目录>` 检查静态页面、健康、鉴权与权限，或运行 `python3 scripts/linux-smoke.py <发布目录>` 检查两个隔离进程。发布目录需要 `tong-server` 和 `wwwroot/`。

## SnowLuma 调试台移植验证（2026-12-05）

用户要求直接沿用 SnowLuma 的操作逻辑。调试页改用其测试台、消息构建、实时活动、API 浏览器及相关控件，接入 Tong.Bot 的真实管理接口；来源和改动边界见 [前端来源](frontend-source.md)。

| 检查 | 本轮结果 |
| --- | --- |
| 前端回归 | `npm test --prefix web -- --maxWorkers=2`：9 个文件、82 项通过。包含文档试用、草稿/历史、JSON 与消息段恢复、账号切换、选择器再次展开、上传分片/完成/取消/失败、未知或部分接受回执及 SSE 暂停/恢复 |
| 类型与构建 | `npm run build --prefix web` 通过；调试页独立懒加载包 228.42 kB（gzip 72.41 kB） |
| Rust 回归 | `cargo test --locked -p tong-runtime -p tong-server` 全部通过，1 项既有测试忽略。新增测试验证跨账号事件合并、队列溢出计数、登出断开、未认证拒绝及真实 NDJSON 流的 CSRF 边界 |
| 调试台浏览器 | `node web/tests/browser-debug.cjs`：Edge 无头浏览器，1440/768/390/320 宽度四页无横向溢出；API 搜索/说明/示例、消息段、事件/调用、暂停恢复、深色主题、Home/End 均通过。1440×1000 和 320×400 确认弹窗中心、边界、焦点及 Esc 取消不调用接口有实际断言 |
| 全站弹窗回归 | `node web/tests/browser-layout.cjs`：5 个视口、58 项弹窗检查通过，覆盖初始化及六个页面的正常、空、失败、长文本状态 |
| 真实管理接口 smoke | `node web/tests/browser-smoke.cjs`：临时数据目录与本地签名能力 fixture，初始化→面板、页面导航、签名保存/检测、主题、手机导航、退出/登录通过 |
| 改动检查 | 前端和文档 `git diff --check` 通过；新增 Rust 模块经 rustfmt；仍在 master，没有创建分支或提交 |

调试台截图和断言结果在忽略目录 `artifacts/debug-workbench/`；全站截图在 `artifacts/webui-layout/`，真实管理接口 smoke 截图在 `artifacts/webui/`。运行浏览器脚本需 Playwright 与 Edge，可用 `PLAYWRIGHT_MODULE` 指向已有 Playwright 模块。

调试台浏览器中的 QQ 账号、事件、调用、上传均使用本地 fixture，未给真实 QQ 联系人发消息。Rust 流式测试通过真实分发器的 `test_download_stream`；这不等同于真实 QQ 媒体发送或登录验收。全站 smoke 使用当前 debug 二进制，初始化时间会受同时运行的浏览器及测试影响，不作为本轮性能对比依据。

## SnowLuma 侧栏与主题续接验收（2026-12-05）

完成上一段会话中断时的侧栏、明暗主题及外观设置移植验收。工作仍在现有 `master`，保留工作区原有修改，没有创建分支或提交。来源及适配边界见[前端来源](frontend-source.md#snowluma-侧栏与主题移植2026-12-05)。

| Before | After | Why |
| --- | --- | --- |
| 手机导航在非减少动态效果模式下，键盘打开仍播放滑入动画；Esc 和键盘关闭还等待 220ms | 键盘开关与 Esc 立即执行，鼠标和触屏保留滑动效果 | 避免键盘操作等待动画；保留焦点恢复和跳转后的标题焦点 |
| 导航验收只确认隐藏项和刷新恢复 | 同时断言包含隐藏项的完整顺序、重新进入编辑时的顺序，以及刷新后的可见顺序 | 防止排序未持久化却被隐藏项掩盖 |

| 检查 | 本轮结果 |
| --- | --- |
| 前端回归 | `npm test --prefix web -- --maxWorkers=2`：10 个文件、89 项通过 |
| 类型与生产构建 | `npm run build --prefix web` 通过；入口 JS 547.72 kB（gzip 175.96 kB），调试页 JS 104.38 kB（gzip 32.41 kB）。Vite 仍提示入口超过 500 kB，未调整告警阈值 |
| 侧栏与主题专项 | `node web/tests/browser-shell.cjs` 通过：64/248px 侧栏、悬停覆盖、固定偏好、键盘导航、排序／隐藏／恢复、浅深系统三态、系统变化、跨标签页同步、主脚本加载前恢复主题、圆形过渡及键盘回退 |
| 手机和触屏 | 专项覆盖 768/390/320px 宽度、390×400 短屏，以及 1024×768 宽屏触摸模拟；抽屉边界、焦点、Esc、遮罩关闭和键盘直接响应通过 |
| 全站布局与弹窗 | `node web/tests/browser-layout.cjs`：5 种视口、58 项弹窗检查通过；六页面正常、空、失败、长文本与浅深主题无横向溢出 |
| 调试台回归 | `node web/tests/browser-debug.cjs` 通过，覆盖四种宽度下的文档、测试台、消息构建、实时活动与确认弹窗 |
| 真实管理接口 smoke | `node web/tests/browser-smoke.cjs` 通过；另设 `TONG_TEST_SKIP_SIGN=1` 执行跳过签名、刷新、重新登录、后补配置分支，也通过 |
| 来源与格式 | `provenance.json` 的 37 项来源 SHA-256 均与参考目录一致；前端及本轮文档 `git diff --check` 通过 |

侧栏与主题截图和断言结果在 `artifacts/sidebar-theme/`；全站弹窗在 `artifacts/webui-layout/`；管理接口 smoke 在 `artifacts/webui/` 及其 `skip-sign/` 子目录。运行浏览器脚本需 Playwright 与 Edge，可通过 `PLAYWRIGHT_MODULE` 指向已安装的模块。

专项和全站 UI 使用本地模拟接口；管理接口 smoke 使用已有 debug 二进制、临时数据与本地签名能力 fixture。此次仅修改前端和文档，未重新运行 Rust 测试，也未验收真实 QQ 登录或消息发送。手机检查是浏览器视口与触摸模拟，不等同于实体手机测试；本轮并行运行下的初始化耗时不作为性能对比数据。

## Tong 命名统一（2026-12-06）

项目自身的 Rust 包、模块引用、可执行文件、启动脚本、环境变量、OneBot 返回标识及前端组件目录统一为 Tong 命名。前端目录为 `web/src/tong/`，CSS 前缀为 `tong-`，支持矩阵文件为 `docs/tong-api-support.md`。账号设备、会话与迁移格式分别为 `Tong/account-device/v2`、`Tong/session/v1` 和 `Tong/account-transfer/v1`；迁移附件改为 `.tongaccount`，加密 AAD 同步使用新格式名。按用户说明，项目尚未投产，不增加旧名称、旧格式或旧迁移文件的兼容处理。

来源、版权和许可声明继续保留原名称；两份原始许可证及 `web/src/tong/provenance.json` 与改名前逐字节相同。Cargo 锁文件仅更改本项目包名及对应引用，第三方依赖版本未变。

| 检查 | 本轮结果 |
| --- | --- |
| Rust 回归 | `cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client` 通过；真实账号只读探针仍按原设置忽略 |
| 全工作区与全部功能 | `cargo check --locked --workspace --all-targets --all-features` 通过，包含 `tong-media-tool`。检查进程通过 `LIBCLANG_PATH` 使用项目外临时解包的 libclang 18.1.1，未新增项目依赖 |
| 前端回归 | `npm test --prefix web`：11 个文件、97 项通过 |
| 类型与生产构建 | `npm run build --prefix web` 通过；Vite 仍提示入口包超过 500 kB |
| 浏览器验收 | `node web/tests/browser-shell.cjs` 和 `node web/tests/browser-smoke.cjs` 通过，覆盖主题、导航、首次设置及本地签名能力 fixture |
| 脚本与差异 | 三份 PowerShell 启停脚本语法检查及 `git diff --check` 通过；旧包名、模块名、前端目录引用、环境变量、CSS 前缀及迁移扩展名在源码中均已清除 |

本轮沿用 `master`，未部署服务；浏览器 smoke 使用临时数据和回环签名对端，没有连接真实 QQ。

## 多账号内存优化与完整服务对照（2026-12-08）

本轮继续在现有 `master` 修改，所有构建、测试和性能测量均通过 `sshServers` 在服务器 `/opt/Tong/memory-20261208` 执行。本地只编辑、审查和同步证据。对照版本为 `ee4ebdc281719eb5cd58d8445a4b4ce21f04007d`，基线与优化版本的五份基准源码 SHA-256 完全相同，均使用 Rust 1.97.1 release 构建。

实现包含：订阅环按需分配及回收、登录 future 上线后释放、完整摘要的紧凑去重、写库共享消息、全局解码与已打包数据预算、无损压缩与每账号一个匿名暂存文件、有限并发的阻塞 I/O、SQLite 空闲连接及 lookaside 缩减、HTTP 连接池共享、OneBot 初始缓冲区缩小、Linux GNU 空闲页归还。未缩减消息内容、历史存储、协议大小限制或原有订阅容量；详细边界见 [内存策略与测量](memory.md)。

| 检查 | 结果 |
| --- | --- |
| 全工作区回归 | `cargo test --locked --workspace -- --test-threads=1`：486 项通过，2 项默认忽略（授权真实账号只读验收、完整 FFmpeg 编码器的视频用例） |
| 全目标及全部功能 | `cargo check --locked --workspace --all-targets --all-features` 通过 |
| Clippy | `cargo clippy --locked --workspace --all-targets` 完成；有既有风格及账号存储 future 类型复杂度等告警，不声明 `-D warnings` 通过 |
| 正式 release 构建 | `cargo build --locked --release -p tong-server -p tong-client -p tong-media-tool` 通过，未启用 `synthetic-peer`；产物及 SHA-256 保留在服务器证据目录 |
| 正式版本 smoke | 两个隔离实例通过账号 CRUD、OneBot 分发器、鉴权、签名健康、Origin/CSRF、目录及不支持 profile 拒绝、退出、静态 JS 和 Linux 0600/0700 权限检查 |
| 格式与差异 | 服务器 `cargo fmt --all -- --check` 通过；格式化源码同步回本地，本地 `git diff --check` 通过 |
| 慢 I/O 与取消 | 占满全部 4 个暂存槽位，40 条推送后的控制消息仍及时收到；释放后逐条按序交付且数据库已提交；取消等待中的账号无需释放 I/O 槽即可退出、交还 Store |
| 暂存与额度 | 2000 槽共享一个文件、任意释放/空洞复用、持续流量不持续扩大文件、压缩与回读逐字节一致、写失败保留原文、解码错误/取消释放预算均通过 |
| 大消息与隔离 | 压缩 JSON/XML 按展开内容计费；嵌套引用和资源容量回归通过；大 Unicode WebSocket 消息、动作、事件及账号隔离回归通过 |

完整服务基准使用真实 App/Manager、HTTP、账号状态机、SQLite、协议 TCP 连接和每账号一条反向 OneBot WebSocket；QQ/签名及 WebSocket 消费 fixture 在独立子进程，被测 RSS 不包含这些测试对端。100 个账号各 20 条消息，每个场景逐条校验正文、归属、ID、序号和顺序，并检查持久历史、账号在线状态及接收计数。优化前后共六次运行均通过 2000 条消息校验，采样 Swap 均为 0。

| 场景 | 优化前峰值 RSS | 优化后峰值 RSS | 优化前处理后 RSS | 优化后处理后 RSS |
| --- | ---: | ---: | ---: | ---: |
| 1 KiB 伪随机文本 | 86.1 MiB | 55.8 MiB | 86.1 MiB | 54.2 MiB |
| 64 KiB 伪随机文本 | 370.1 MiB | 136.2 MiB | 368.3 MiB | 66.9 MiB |
| 64 KiB 重复文本 | 372.0 MiB | 126.3 MiB | 371.5 MiB | 68.8 MiB |

空闲在线 RSS 约从 51 MiB 降至 36 MiB；表中“处理后”为完成消息验证后等待 6 秒的快照。大文本峰值下降约 63%–66%，回落值下降约 82%。结果不等于整体下降 100 倍，大消息突发峰值仍超过 100 MB。原始收包队列、慢消费者、媒体处理和磁盘写失败兜底仍可能突破估算预算；暂存文件缓存可能计入容器内存，需另外测量。

服务器共享磁盘拥塞使最初并行测试有 6 项超时；串行磁盘运行也有昵称用例超时。独立跟踪同一用例通过，但观察到单次 `fsync` 约 0.3–0.6 秒。最终全量功能测试使用 `/opt/Tong/memory-20261208/test-tmp` 的隔离 256 MiB tmpfs，串行执行，完成后卸载，未放宽断言或超时。完整服务压力测试始终使用真实磁盘目录；磁盘负载不一致，因此本轮不据耗时宣称吞吐提升。

首次 smoke 指定的历史前端目录只有 `app.js`，缺少入口页面，导致 `/admin/` 404；更换为服务器已有完整发布资源 `/opt/Tong/recovery-20261206/artifacts/Tong.Bot-linux-x64/web/dist` 后通过。本轮后端优化没有修改前端，也没有重建前端；smoke 验证的是静态资源服务和管理接口，不是浏览器视觉验收。

结果 JSON、日志及二进制在服务器 `/opt/Tong/memory-20261208/artifacts`，证据副本在本地忽略目录 `artifacts/memory-20261208/`。本轮没有登录 100 个真实 QQ 账号，RSS 不含外部签名服务、浏览器、FFmpeg 和文件缓存；未替换或重启现有服务。
