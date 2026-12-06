# Tong 登录态迁移

Tong.Bot Rust 后端使用 `Tong/account-device/v2` 设备格式与 `Tong/session/v1` 会话格式。导出的文件为 Tong `Envelope` JSON，扩展名为 `.tongaccount`。本项目尚未投产，本次统一命名不提供旧名称、旧账号格式或旧迁移文件的兼容支持。

## 管理 API

网页使用当前 `/admin/api`，所有写请求都需要管理员 Cookie、匹配 `TONG_BOT_ADMIN_ORIGIN` 的 Origin、`X-Tong-Admin: 1` 和 `X-CSRF-Token`。浏览器会话绑定迁移预览；预览有效期为 10 分钟。

| 操作 | 路由 | 请求 | 成功响应 |
| --- | --- | --- | --- |
| 导出 | `POST /admin/api/instances/{id}/export` | JSON：`{ "password": "...", "stopSource": true }` | 附件 JSON Envelope，文件名 `.tongaccount` |
| 预览 | `POST /admin/api/migration/preview` | `multipart/form-data` 字段 `file` 和 `password` | `previewId`、脱敏账号、profile、设备名、迁移条件 |
| 导入 | `POST /admin/api/migration/import` | JSON：`{ "previewId": "..." }` | 新建的 Tong.Bot 实例 |
| 恢复源端 | `POST /admin/api/instances/{id}/resume` | 空请求体 | `{ "resumed": true, "started": false }` |

导出必须确认 `stopSource: true`。运行中的源实例会先停止，再保存最终设备和会话快照，并设置 `transferSuspended`；其后启动会被拒绝，直到管理员显式调用 resume。导出失败时后端不会标记迁移完成。网页导出成功后会给出恢复本机入口。

预览时服务端会校验密码、格式、profile、设备身份和会话绑定。预览只在内存中保存短期候选数据，绑定到当前管理员会话；登出、会话过期或预览过期会清除候选数据及密码缓冲。导入时再次解密校验，创建未启动的新实例，不会覆盖任何已有实例。相同 QQ 账号或设备身份重复导入会被拒绝。

导入后目标实例不会自动启动。请先在目标端确认账号可用，再按迁移计划处理源端。只有确认目标停止后才恢复源端；同一 QQ 账号不应在两端同时运行。

## 文件格式与限制

Envelope 使用 `Tong/account-transfer/v1`，字段为 `format`、`kdf`、`saltHex`、`nonceHex` 和 `ciphertextBase64`。密钥派生参数固定为 m=19456 KiB、t=2、p=1，派生 256 位密钥；使用 AES-256-GCM 认证加密。Salt 为 16 字节，Nonce 为 12 字节，文件最大 2 MiB，明文最大 1152 KiB。KDF 参数固定，不接受文件自行提高成本的参数。

密码至少 8 个 Unicode 字符，UTF-8 长度最多 256 字节。文件中包含设备和登录会话票据，不包含管理员、OneBot 或独立签名服务凭据。严禁把迁移密码、文件内容或明文会话写入日志。

主要错误代码：

| 错误 | 含义 |
| --- | --- |
| `TRANSFER_AUTHENTICATION_FAILED` | 密码错误，或密文认证失败 |
| `TRANSFER_FORMAT_INVALID` | Envelope/明文格式无效或文件损坏 |
| `TRANSFER_VERSION_UNSUPPORTED` | Tong 文件版本或固定 KDF 不受支持 |
| `TRANSFER_SIZE_LIMIT` | 文件或解密后数据超过限制 |
| `TRANSFER_PASSWORD_INVALID` | 密码不符合长度限制 |
| `ACCOUNT_ALREADY_EXISTS` | 此 QQ 账号已导入 |
| `ACCOUNT_DEVICE_ALREADY_EXISTS` | 此设备身份已导入 |
| `ACCOUNT_TRANSFER_SUSPENDED` | 源账号已导出暂停，需先由管理员恢复 |
| `MIGRATION_PREVIEW_EXPIRED` | 预览已过期或不属于当前会话 |

## 旧网页 API 已移除

旧管理网页及其浏览器管理 API 没有迁入。旧 `/api` 地址不再注册管理处理器；所有 HTTP 方法返回 404，GET 等有响应体的方法返回 `ROUTE_NOT_FOUND` JSON，且不会回退为管理 SPA 页面。Tong.Bot React 管理页面使用自己的 `/admin/api`。本地签名接口已移除，签名仅通过外部 API 调用，OneBot API 仍由配置的 OneBot 连接提供。

## QQ profile 绑定

账号注册表新增类型化 `profile`；缺失该字段的旧注册表只按既有 Linux 格式解释，并在使用和展示时检查保存的设备确为 Linux。旧 Linux device v2/session v1 的 GUID、票据与格式继续保留。未知格式不会猜测为 Linux。Mac 使用 device v3、独立 SDK 标签和 SDK 生成 GUID；session v1 另含显式 Mac profile、固定 sub app ID。跨 profile 设备、会话及 sub app ID 不匹配会拒绝。

`.tongaccount` 沿用加密格式 v1，内部设备 JSON 保留 profile/标签/GUID，导入从已校验设备恢复注册表 profile，不启动 QQ。Mac 迁移还要求目标 Tong.sign 具有与原 SDK 标签/GUID 配对的持久缓存；Bot 迁移文件不含服务端 SDK 私有认证缓存。普通备份或导出不能把 Linux 票据转换成 Mac。切换协议应创建独立实例并重新登录，当前服务仍禁止重复 QQ 账号，不自动清理或覆盖原实例数据。
