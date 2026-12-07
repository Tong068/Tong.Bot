# 在网页配置 OneBot v11

打开管理台的“OneBot 连接”，从左侧选择账号，按类型/状态筛选，通过新增/编辑弹窗配置，点击保存后后端立即保存配置，账号已上线时应用连接，无需重启 QQ 实例。一个账号可以有多个连接，每个连接拥有独立鉴权和状态。

| 类型 | 网页字段 | 机器人应用连接方式 |
| --- | --- | --- |
| HTTP API | 监听 IP、端口、可选 Access Token | 请求 `http://IP:端口/get_status` 等标准 action |
| 正向 WebSocket | 监听 IP、端口、可选 Access Token | 连接 `ws://IP:端口/`；也支持 `/api`、`/event`、`/universal` |
| 反向 WebSocket | 机器人应用的 `ws://` 或 `wss://` 地址、可选 Access Token | Tong.Bot 主动建立 Universal 连接 |
| HTTP 事件上报 | 接收地址、可选 Access Token、可选 HMAC Secret | Tong.Bot POST 真实 OneBot 事件；Secret 用于标准 `X-Signature` |

可设置心跳间隔、请求超时、反向连接重试间隔及是否上报自身消息。当前事件消息格式为数组。未知 action 或消息段仍明确拒绝，详细能力见 [支持矩阵](onebot-v11.md)。编辑界面不展示未实现的协议选项。

新节点默认停用，填写配置后可启用；启用状态与实际监听/连接结果分开显示。端口占用、目标不可达、身份不存在等会显示真实错误，不以“保存成功”代替连接成功。改变连接配置会先关闭旧监听/连接再建立新连接，旧 WebSocket 在凭据轮换后关闭；不重新登录 QQ，不重放已经执行的机器人 action。

正向 WS 的“监听中”表示服务端端口可用，当前不报告客户端数量，不等同于已有机器人连接。心跳用于事件连接；重连间隔用于反向 WS 与 HTTP 上报重试调度，HTTP API 的对应参数不产生后台连接。

默认监听 `127.0.0.1`。同机应用可直接访问；用户需要局域网接入时，可改为实际网卡 IP 或 `0.0.0.0`，并自行配置相应网络和防火墙。专用监听器只提供 OneBot，不提供管理 API 或静态网页。HTTP API、正向 WS 使用独立端口，多个已启用监听节点不能占用同一端口。

Access Token 对所有连接类型均为可选，不设最小或最大长度；填写时仅支持可见 ASCII 字符，不含空格。未设置时，HTTP API / 正向 WS 允许无令牌访问，反向 WS / HTTP 上报不发送 Authorization 头；设置后按令牌认证。HMAC Secret 仅用于 HTTP 上报。已有凭据只显示“已设置”，编辑留空表示保留，勾选“清空已保存的访问令牌”并保存可移除令牌；凭据只在后端私有配置持久化，响应不回显原值。网页不会写到 localStorage/IndexedDB。不要将 token 放入 URL 查询、用户名或密码，接收地址禁止 query/userinfo/fragment。

旧环境变量入口已彻底移除。`TONG_BOT_ONEBOT_TOKEN`、`TONG_BOT_ONEBOT_INSTANCE`、`TONG_BOT_REVERSE_WS_URL`、`TONG_BOT_HTTP_EVENT_URL`、`TONG_BOT_HTTP_EVENT_SECRET` 均不再读取。管理端口上的 `/onebot/{instanceId}` 及根 action 路由不再开放；根 `/` 跳转管理台。升级前依赖旧入口的应用，需要先在网页建立对应节点并更新接入地址。旧环境配置不会自动导入；已保存的网页节点及版本 1 配置文件无需迁移。

## 持久化和应用

配置保存在 `TONG_BOT_DATA/.private/tong-client/onebot-connections.json`，文件拥有私有权限；不进入账号迁移文件。每次保存使用同目录临时文件和原子替换，版本号用于防止多个浏览器相互覆盖。进程启动只恢复连接配置。启用的节点等待所属账号通过注册和心跳确认上线后，才启动 HTTP / 正向 WebSocket 监听、反向 WebSocket 连接和 HTTP 事件上报；未登录时显示“等待账号上线”。账号离线、停止、退出或恢复签名期间关闭这些连接，恢复上线后按最新配置重新建立，不重放旧连接的请求或事件。最多 32 个连接；名称在同一账号下唯一。

修改已持久化后，即使管理 HTTP 客户端断开，后端仍完成旧连接撤销与新配置应用。保存响应包含配置和实际节点状态；离线保存时不占用监听端口；上线后若端口被占用，节点显示错误，可编辑修复后重试。在线修改启动失败时恢复先前配置和连接。删除会撤销对应连接并释放端口和订阅。管理认证、CSRF、操作排他锁与审计适用于所有配置操作，审计不记录地址、token 或请求正文。

## 启动时的 Cookie 查询失败

部分机器人适配器在连接后会预先调用多个域名的 `get_cookies`。QQ 对 `aq.qq.com` 等域名可能拒绝签发 `p_skey`（`1003 / domain no permission`），但登录跳转仍会返回适用于该域名的通用 `skey`、`uin`。`get_cookies` 和 `get_credentials` 会返回这些实际取得的 Cookie，缺少 `p_skey` 不再导致整次调用失败；`get_credentials` 的 token 优先使用 `p_skey`，缺少时使用 `skey`。Cookie 获取成功不表示该域名的全部业务接口都支持通用票据。

依赖域名票据的内部业务请求仍要求 `p_skey`，被拒绝时返回 `WEB_DOMAIN_DENIED`。错误日志包含具体域名。账号离线、连接代次变化、身份不匹配、其他协议异常仍明确失败，不会用旧 Cookie 冒充成功。

某些域名（如 `docs.qq.com`）能取得 `p_skey`，但其登录跳转不返回通用 `skey`。此时会通过群服务登录入口补取同一账号的 `.qq.com` Cookie，并保留原域名票据；补取后仍缺少必要 Cookie 时返回 `WEB_COOKIE_MISSING`。

## Docker

Compose 示例预映射 loopback 的 3001/3002，网页中相应监听 IP 要设置为容器 `0.0.0.0`。在网页改用其他端口时，也需同步更新容器端口映射并重建容器；网页无法修改 Docker 宿主映射。反向 WS 和 HTTP 上报是出站连接，无需新增入站端口。`127.0.0.1` 在容器内指容器自身，连接宿主/其他容器时请使用实际可达地址。
