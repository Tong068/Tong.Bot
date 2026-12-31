# Linux 与 Docker 部署

可直接使用 CI/CD 提供的 Windows/Linux 发布包或 GHCR Docker 镜像，下载与自动发布规则见[流水线说明](ci-cd.md)。

生产路径使用 Rust `tong-server`、独立外部签名 API和 React 静态页面。Node.js 只参与网页构建。容器构建过程分为 React、Rust 和精简 Debian runtime 三个阶段。Cargo workspace 位于仓库根目录，后端源码位于 `crates/`；下述命令均在仓库根目录执行。

## Docker Compose

直接启动 Compose，打开 `/admin/` 完成管理员创建和签名 API 配置，不需要 `.env`。使用 HTTPS 反向代理时，可通过 `.env` 设置固定 `TONG_BOT_ADMIN_ORIGIN`。首次密码至少 12 个字符，管理员哈希与签名配置写入数据卷。

```sh
docker compose build
docker compose up -d
```

Compose 将管理页绑定到宿主 loopback，并预映射 OneBot HTTP/正向 WS 的 3001/3002 端口。远程访问使用自有 HTTPS 反向代理，将 `TONG_BOT_ADMIN_ORIGIN` 设置为浏览器访问的完整公网 Origin，不带路径和末尾斜杠。代理需支持 WebSocket 升级及 SSE 禁缓存；不要记录 Cookie、Authorization、查询令牌或请求正文。

OneBot 连接通过管理页面创建和维护。容器内监听地址应设为 `0.0.0.0`，且宿主端口需在 Compose 中显式映射。反向 WS 和 HTTP 上报为出站连接，无需额外入站映射。详见[网页连接配置](onebot-web-config.md)。

镜像以 UID 10001 的非 root 用户运行，只读根文件系统；账号、管理员哈希与连接配置写入 `/data` 持久卷。新卷由镜像预设为该用户可写的 0700 目录。备份卷前停止服务并使用加密备份工具；QQ 登录票据属于敏感数据。

在网页“系统设置 → 签名服务”填写 Tong.sign API 地址及密钥。URL 使用服务根地址，旧式 `/api/` 后缀会归一化。签名暂不可用不会阻止管理台启动；容器内的 loopback 指向容器自身，请使用容器可访问的签名地址。保存前可以独立测试，测试不会落盘。修改配置要求所有账号停止。

## 直接构建和运行

网页构建会同时生成 `.br` / `.gz` 静态文件，部署时保留完整的 `web/dist/`（或容器内 `wwwroot/`）。内置服务按浏览器支持选择 Brotli / gzip；带内容哈希的 JS/CSS 使用一年 `immutable` 缓存，HTML 使用 `no-cache` 重新校验，管理 API 保持 `no-store`。缺失的资源返回 404，不回退为 HTML。更新时一并发布后端和网页；若通过反向代理访问，保留 `Vary: Accept-Encoding`，不要把静态资源的缓存规则用于 API 或 SSE。

在同一台 Linux 服务器反复拉取源码构建时，推荐使用以下命令（Node.js 24、npm、仓库指定的 Rust 工具链及原生编译依赖）：

```sh
git pull --ff-only && node scripts/build-production.mjs
```

脚本首次运行会用 `npm ci` **重装 `web/node_modules`**，后续校验通过则直接复用网页产物。Rust 默认 `-j 1`；有空闲 CPU 和内存时可用 `git pull --ff-only && CARGO_BUILD_JOBS=2 node scripts/build-production.mjs`。缓存条件及强制重建方式见[构建性能说明](build-performance.md)。脚本只构建，不会重启服务。

手动分步构建的等效命令（不复用整份网页）：

```sh
npm ci --prefix web --include=dev --ignore-scripts
npm run build --prefix web
cargo build --locked --release -j 1 -p tong-server -p tong-media-tool
```

Linux 发布二进制位于 `target/release/tong-server` 和 `target/release/tong-media-tool`。构建全部成功后，将两个二进制和完整的 `web/dist` 一起部署，并设置 `TONG_BOT_WEB_DIR` 指向静态目录。构建目录应与线上静态目录分开，Vite 会先清空输出目录。运行时至少需要 Linux、glibc 和可验证 TLS 证书的 CA bundle。

常用环境变量：

| 环境变量 | 用途 |
| --- | --- |
| `TONG_BOT_HOST` / `TONG_BOT_PORT` | HTTP 监听地址与端口；容器默认 `0.0.0.0:8080`，本机默认 `127.0.0.1:8080` |
| `TONG_BOT_DATA` | 私有账号、管理凭据与连接配置的根目录 |
| `TONG_BOT_WEB_DIR` | React 构建产物目录，默认 `web/dist` |
| `TOKIO_WORKER_THREADS` | Tokio 工作线程数；默认取可用 CPU 数与 4 的较小值，内存紧张时可设为 1 或 2，高吞吐部署可显式增加 |
| `TONG_BOT_ADMIN_USERNAME` / `TONG_BOT_ADMIN_PASSWORD` | 旧部署兼容：仅无管理员时导入 |
| `TONG_BOT_ADMIN_ORIGIN` | 可选固定 CSRF Origin；未设置时允许同源 IP/localhost HTTP 或同源 HTTPS |
| `TONG_BOT_SIGN_TOKEN_FILE` | 直接启动时可用私有 token 文件替代 token 环境变量 |
| `TONG_BOT_DEVICE_OS_VERSION` | Tong.sign 不返回设备模板；可指定新账号 Linux 协议设备版本，默认本机 Linux 内核或 `6.8.0` |
| `TONG_BOT_SIGN_URL` / `TONG_BOT_SIGN_TOKEN` | 旧部署兼容：仅无 sign.json 时导入；可在网页设置 |

应用只接受精确 Origin 和同源管理会话。反向代理应保留原始 Host 与浏览器 Origin，不要依赖未配置的转发头。管理 API、二维码、导出和事件流均禁止缓存。

## 数据备份与迁移

备份前停止 Rust 服务和账号实例。私有目录使用 Unix 0700，敏感文件使用 0600；不要把真实登录态、管理员密码或 OneBot 凭据打入镜像。

跨机器迁移使用管理页导出 `.tongaccount` 文件、预览并导入。导出会停止并暂停源实例，导入会创建未启动的新实例；确认目标可用后，源端可由管理员显式点击“恢复本机”。同一 QQ 账号不可在源端和目标端同时运行。迁移文件使用 Tong 的固定成本口令派生与 AES-256-GCM 格式；Tong.Bot 旧 `.tongstate` 文件不属于该格式，不能直接导入。

当前工作环境没有 Docker Engine，因此 Docker 镜像构建和 Compose 启动仍需在有 Docker 的 Linux 主机验证。Rust 服务、前端单元测试和生产静态资源构建会在本地分别验证。

`start-live.ps1` 可直接启动首次设置；旧私有 settings 中的 Tong.sign `url`、`tokenFile` 继续支持一次性导入；不再配置协议选项。旧 `signProtocol` 若不是 `tong-v1` 则拒绝启动，需清除旧协议、地址和密钥项，再通过网页配置 Tong.sign。已保存的 Tong.sign `sign.json` 继续有效；旧签名配置停用并保留原文件，直到管理员显式保存新配置。`/healthz` 只检查进程；`/readyz` 会查询外部 API 能力，不可用时返回 503。

辅助 `tong-client` 同样只连接 Tong.sign，连接配置改存 `tong-connection.json`。旧 `connection.json` 属于已移除的签名服务，保留原文件但不加载；需重新填写 Tong.sign 地址与密钥。

## Tong.sign 单次签名接口迁移（2026-12-05）

现行 Linux 适配要求 Tong.sign 提供 `POST /api/sign/request` 及 `actions next`。更新服务后停止旧账号尝试，再由现有网页配置启动新尝试；已有 `sign.json` 地址和密钥继续使用，无需新增协议选择或签名环境变量。只读能力/健康测试继续调用 `/api/tong/v1/capabilities`，不登记实例、不发实例 heartbeat、不查询上下文明细；健康成功不等于实际 QQ 登录或安全 token 认证。

先升级 Tong.sign，确认能力列表中的 `presence_ws`、`presence_control: 2` 和 `compact_http: 1`，再升级 Bot。签名服务的反向代理应允许 `/api/tong/v1/presence` 升级为 WebSocket，透传 `Authorization`、`X-Tong-Client-Id`、`X-Tong-Control`、`X-Tong-Wire` 和 `X-Tong-Commands`，建议读写空闲超时至少 600 秒。跨主机部署使用 HTTPS，Bot 自动通过 WSS 上报。复制私有目录部署另一台并行运行的 Bot 时，请排除 `accounts/presence-client-id`，让新实例自动生成独立的 ID，避免同一 ID 的新连接替换旧连接。详见[上报协议和确认窗口](protocol.md#tongsign-控制通道与在线状态)。

v2 绑定有效时按任务提示领取，兼容模式下每个 owner 的空闲任务拉取从 10 秒逐步退避到最多 60 秒。HTTP 429、网关临时错误及结果未知时复用同一幂等键、请求头和正文，单轮最多 3 次、45 秒。仍未知则保留内存记录并阻止同设备盲目重建。服务端保留 close 通道。详见[运行中签名服务重启恢复](linux-session-recovery.md)和[流量复测方法](signing-traffic.md)。

创建签名上下文时若报 `SIGNING_SERVER_DISCONNECTED`，修复 DNS、TCP 或 TLS 连接问题后可直接重新启动实例，无需重启整个 Bot。该分类仅适用于确定未发出的请求。若报 `SIGNING_HTTP_OUTCOME_UNKNOWN`，先检查相邻 `operation=sign-http` 日志的 `stage`、`attempt`、`http_status` 和 `timeout`：`connect` 为建连/握手失败，`request` 为请求或等待响应失败，`response-body` 为响应读取失败，`response-json` / `response-envelope` 为回执格式异常。对账过程中的连接失败不会抹掉此前的未知结果。

签名服务管理台的请求活跃账号数量仅表示活动窗口，不是 Bot 的 QQ 在线状态。Bot 在线证据继续来自本账号注册、经过验证的 D2 心跳和当前真实连接。

本次只完成 Linux 客户端适配和本地合成回归，不包含生产部署、Docker 验证、真实 QQ 登录或收发验证。详细回执、错误与未知结果规则见 [协议说明](protocol.md)。

## Linux / Mac QQ profile 与宿主

网页“创建实例 → 协议版本”选择模拟的 QQ 客户端。LinuxQQ 为 3.2.35-54395，MacQQ 为 7.0.3-54395；该选择与 Bot 的操作系统无关。已有实例显示保存的协议，不能通过配置编辑切换。

Bot 继续采用上面的 Rust/Linux 容器部署；Mac profile 不需要 macOS 宿主或官方 QQ 进程。本次在 Windows x64 构建并用隔离 HTTP/回环 QQ peer 验证了客户端；没有在 Linux/Docker 进行本次运行验收。Tong.sign 的 Mac SDK 必须运行在 Linux x64，其他签名宿主明确拒绝。网页分别显示 Bot 宿主与签名服务报告的宿主，后者是能力声明。

签名配置仍只有地址和密钥。测试仅调用能力 GET，不创建上下文、登录态或 QQ 连接；Mac 仅在 Bot 实现、远端固定 profile/full_lifecycle/transport/policy 同时符合时可选。创建实例本身仅保存本地设备模板，首次登录创建 Mac owner 后检查策略，再将 SDK GUID 原子保存到设备文件。

同时备份 Bot 账号目录和配对 Tong.sign 的 Mac 持久缓存。SDK 设备标签保持稳定；重启重新创建上下文并同步身份，GUID 必须与本地保存值相同。GUID 不匹配、设备/会话跨 profile 或旧连接代次均拒绝，保留文件供恢复。迁移完整流程、支持范围和 unknown/close 规则见 [Mac 协议支持](mac-protocol.md)。本次未执行生产部署、真实 QQ 登录或真实消息收发。

更新 Mac 二维码封包修复后，停止自己启动的服务，再在现有目录执行 `cargo run --locked -p tong-server`。不需要重建实例、删除设备/票据或修改签名服务。若仍未取得二维码，查看新的 `MAC_ALIVE_TIMEOUT` / `MAC_SECURITY_TIMEOUT` / `MAC_QR_FETCH_TIMEOUT` 与相邻 `mac-login` 阶段记录；无需打开原始包或敏感票据日志。普通启动日志已分别列出 QQ 默认 profile、客户端实现列表和 Bot 宿主，不再用全局 `profile=linux...` 代表当前账号。

`OICQ_RESPONSE_BRANCH` 的 Mac 解析修复也需要重启到新构建：现在按 Mac 的共享密钥、随机密钥或嵌套 ECDH 分支解包，并独立解析 Mac QR 元数据。若出现 `MAC_OICQ_SESSION_KEY_UNAVAILABLE`、`MAC_QR_ST_KEY_UNAVAILABLE` 或 `MAC_QR_SPECIAL_LOGIN_UNSUPPORTED`，表示遇到尚未实现的票据/挑战流程，不能解释为已登录；解码日志仅增加三个公开分支字节供定位。二维码轮询间隔为 2 秒，本地等待窗口为 120 秒，过期后由用户重新开始。

Mac O3 上报使用 Tong.sign 的固定策略及实际任务，扫码等待和在线阶段均有任务推进；这不代表 Bot 或 Tong.sign 执行了真实 macOS 检测扫描。完整限制见 [Mac 协议支持](mac-protocol.md)。


## 消息数据库升级

后端首次访问已有账号的 messages.sqlite 时，会在事务中迁移到 user_version=1，回填最近会话索引并安装维护触发器；首次访问可能比后续请求慢。消息 ID 和原记录保留，SQLite journal/synchronous 设置不变，无需手动执行 SQL。运行时复用账号数据库连接，删除账号会关闭空闲连接。

## 登录耗时定位

性能使用 release 构建（`cargo build --locked --release -p tong-server`）及配套 `web/dist`。保持管理 SSE 及时透传，反向代理不要缓冲 `/admin/api/events`；账号状态会由事件触发刷新，5 秒轮询只作兜底。

日志 `operation=login-timing` 的 `elapsed_ms` 可区分签名初始化（`signer_open`）、QQ 建连（`tcp_connect`）、二维码请求（`qr_fetch`）、扫码确认后的 A1（`a1`）或票据恢复（`key_exchange` / `easy_login`）、业务建连到首个有效心跳（`connect_to_online`）。`qr_fetch` 和登录交换包含前置安全任务及签名等待；这些阶段可能嵌套或并行，不能直接全部相加。结合相邻 login/mac-login 状态记录定位，不需要记录二维码内容、票据、签名密钥或完整报文。

Mac 已有登录态默认启用旧 D2 票据直接上线，无需新增配置或清理缓存。`saved_signer_open` 记录签名 owner 准备耗时，`saved_ticket_online` 表示旧票据已通过当前连接首个 D2 心跳验证；若先出现 `saved_ticket_fallback`，表示旧票据被明确拒绝，随后执行一次 KeyExchange/EasyLogin。签名服务自身已有有效缓存 token 时继续复用；缺少 token 时仍需完成实际安全任务。Linux 保留签名接口要求的 EasyLogin。更新服务二进制并重启后生效；本次只进行了本地合成验证，尚未部署或测量真实 QQ 的快路径耗时。

注册响应缺失结果或结果为空时报告 `REGISTER_RESPONSE_EMPTY`，不触发自动 EasyLogin；签名失败、身份不符以及已上线后的断线/踢出也不会触发旧票据回退。没有 A1 的旧票据仍可尝试直接上线，但被明确拒绝后无法执行 EasyLogin，报告 `EASY_LOGIN_A1_MISSING`，需通过现有二维码续期入口重新获取票据。
