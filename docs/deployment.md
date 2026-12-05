# Linux 与 Docker 部署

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

```sh
npm ci --prefix web --ignore-scripts
npm run build --prefix web
cargo build --locked --release -p tong-server
```

Linux 发布二进制位于 `target/release/tong-server`。将 `web/dist` 与二进制一起部署，并设置 `TONG_BOT_WEB_DIR` 指向静态目录。运行时至少需要 Linux、glibc 和可验证 TLS 证书的 CA bundle。

常用环境变量：

| 环境变量 | 用途 |
| --- | --- |
| `TONG_BOT_HOST` / `TONG_BOT_PORT` | HTTP 监听地址与端口；容器默认 `0.0.0.0:8080`，本机默认 `127.0.0.1:8080` |
| `TONG_BOT_DATA` | 私有账号、管理凭据与连接配置的根目录 |
| `TONG_BOT_WEB_DIR` | React 构建产物目录，默认 `web/dist` |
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

每 owner 的空闲任务拉取从 10 秒逐步退避到最多 60 秒，取到任务后至少间隔 5 秒再拉取。按账号数量和运行时间规划 Tong.sign 请求台账；429 明确停止推进，保留 close。HTTP 结果未知最多原键对账 3 次、45 秒，仍未知则保留内存记录并阻止同设备自动重建。需要运维排查或有计划地停止客户端和签名服务；重启不导入旧 pending/token，不宣称恢复未知结果。

签名服务管理台的请求活跃账号数量仅表示活动窗口，不是 Bot 的 QQ 在线状态。Bot 在线证据继续来自本账号注册、经过验证的 D2 心跳和当前真实连接。

本次只完成 Linux 客户端适配和本地合成回归，不包含生产部署、Docker 验证、真实 QQ 登录或收发验证。详细回执、错误与未知结果规则见 [协议说明](protocol.md)。
