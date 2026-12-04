# 验证记录

日期：2026-12-04（Asia/Shanghai）。本文件区分可控测试、真实本机 HTTP、真实 QQ 和迁移恢复，不以模拟响应代替 QQ 验收。所有实机会话、二维码、凭据和消息内容保存在忽略的私有目录，不属于源代码交付。

## 构建与离线检查

| 检查 | 已观察结果 |
| --- | --- |
| ASP.NET Core Release 构建 | .NET SDK 10.0.404，零警告、零错误 |
| 后端集中 runner | AuthChecks、StorageChecks、MigrationIntegrationChecks、OneBotChecks、OneBotConnectionAdminChecks、OneBotConnectionChecks 全部通过；最后清理失败追踪补丁后专项两组复测通过 |
| Runtime 自检 | 最新 17 项通过；显式票据往返、快照独立、设备字段、停止/注销、取消时 worker 排空、有界重连分类及无 sign 拒绝 |
| 签名契约 | 58 项适配器检查与新增 8/8 组通过；详见 [独立签名记录](sign-validation.md) |
| 前端 | TypeScript 检查、34/34 Vitest 测试、Vite 生产构建通过 |
| Linux x64 发布 | 自包含发布包 `artifacts/linux-x64` 生成成功 |
| Linux 实际进程 | Debian WSL x86_64 启动成功，health、生产 JS、管理 401、目录 0700、文件 0600 通过 |
| Docker | Dockerfile/Compose 已提供，.NET 10 noble 两个基础标签在官方 MCR 返回 200；本机没有 Docker，镜像构建和 Compose 运行未实测 |

后端 runner 包含：CSRF/Origin、管理员哈希持久化、登出与流取消、登出取消排队操作、限流、存储权限、设备随机命名/自定义/稳定身份、加密导出、错误密码、密文篡改、版本/兼容拒绝、未知字段、多冲突、原子写失败、并发预览、预览深拷贝、过期/重放、失败重试、定长/chunked 上传上限。

OneBot 检查启动真实本机 Kestrel，验证 HTTP、正向/反向 WebSocket、HTTP POST/HMAC、鉴权、echo、超时 Unknown、严格消息段、事件/心跳、拒绝重定向、缓存条数/字节预算、慢订阅断开、诊断丢失计数与日志来源脱敏。其 QQ runtime 为可控测试对象，不计为 QQ 实机消息。

签名测试覆盖 Linux/Mac 分离、创建/身份同步/token 流程、HTTP 原幂等键及原正文对账、Unknown 隔离、请求关联、取消、超时、迟到/重复响应、连接切换、单组 pump、O3 回包正文长度与资源释放；没有把合成 token 或回环认证当作真实安全认证。

## 两个独立 HTTP 部署

使用 `scripts/start-test-deployments.ps1` 启动两个独立程序/私有数据目录，实际运行 `scripts/http-checks.py`。最后一轮通过：管理认证和 CSRF、创建设备和自定义名、GUID 保留、真实共享 debug dispatcher、后端下载加密文件、错误密码/篡改拒绝、第二部署上传预览/导入、设备完全一致、冲突/显式覆盖、登出后 401。测试结束已停止两个临时进程。

这轮使用合成离线实例；它验证实际 HTTP 和文件迁移，不宣称有有效 QQ 票据。WSL 缺 Python 且其 DNS 不可用，完整 Python HTTP 检查在 Windows 执行；Linux 使用独立 shell 启动检查。WSL 缺失的 ICU 取自官方 Debian 包并核对 apt 元数据 SHA-256，以私有目录 `LD_LIBRARY_PATH` 提供。

## 真实 Tong.sign 与 QQ

真实服务由用户提供，只在后端读取固定 Bearer。实际 health/capability 可用，服务报告 Linux x86_64 宿主及 Linux/Mac 两个 full_lifecycle profile。没有调用虚构 `/sign`。

| 场景 | 已观察结果与边界 |
| --- | --- |
| Mac 独立扫码登录 | 本轮新建独立设备；用户扫描当前二维码后 online、connected、tokenReady、signHealthy 均为 true |
| 基础查询与调试 | 浏览器 get_status 调用真实 dispatcher；返回与实际在线/离线一致，无假在线 |
| 指定群文本 | 管理 debug 调用和外部 OneBot HTTP 调用均返回真实 message_id，收到 QQ 自身消息推送 |
| 表情、图片和回复 | 向用户唯一指定测试群发送 face14，以及认证上传的小 PNG + 已缓存真实消息回复，均成功；对应日志显示 `[表情]`、`[图片]`、`[回复]` |
| 另一发送者入站 | 用户发送“Tong 入站验收”，确认 direction=in、selfSender=false，群名和发送者名称解析成功 |
| 正向 Universal WebSocket | 独立 OneBot token 建连，收到 lifecycle；get_status 返回 online/good=true，嵌套 echo 完整往返；收到真实群发送后的 QQ message_sent，message_id 与 HTTP 发送结果一致 |
| 最终 QQ 日志 | 最终重连验收消息只记录一次，方向 out、群名解析成功，品牌文字未被短凭据误过滤；日志仅含 lifecycle/message |
| Linux profile | 独立上下文完成连接并取得真实二维码，随后干净停止；本轮未扫码，Linux 在线登录未验收 |
| 私聊发送 | 实现及契约测试通过；用户未指定私聊测试账号，未向其他账号发送实机消息 |

## 真实票据跨部署恢复

源实例执行后端加密导出并停止，确认 connected=false、online=false、票据仍在；没有执行 QQ 注销。导出文件约 2 KiB，只留私有目录。

第二部署使用独立发布目录、独立私有数据目录、独立管理员与 API 凭据，预览/导入加密文件。设备名称、GUID、sign 设备标签保持原值，重新建立 runtime、sign context 与服务实例登记。有效 QQ 票据被 QQ 接受，无需再次扫码便恢复 online/tokenReady/signHealthy；随后外部 OneBot HTTP 群消息成功。

最新应用更新后的停止/重启也使用有效票据恢复成功。这些结果仅适用于本轮账号、有效票据、相同 sign 部署及兼容设备绑定。没有验证同时更换 sign 部署、不同出口 IP、票据撤销或到期后的免扫，不能保证永久免验证。

## 真实受控断线与重连

只对本轮部署已核验 PID/启动时间的唯一 QQ TCP 连接执行关闭，不改系统防火墙、不停止其他进程。首次测试暴露恢复登录的传输异常未进入有界重试，页面和 API 正确显示 error/offline。修复为初次上线后的传输失败最多三次 2/4/8 秒退避，并阻止心跳重叠及旧心跳影响新连接；不重放业务消息、不重试身份/认证拒绝或 HTTP 签名 Unknown。

复测于 20:14:11（上海时间）断线，第一次恢复期间 QQ 再次关闭连接，诊断确认 expected/actual connection 相同且 identity/account 均匹配。客户端经过下一次退避，在 20:14:27 恢复 online/connected/tokenReady/signHealthy 全 true，无需扫码。随后真实 WebSocket 状态/echo 与指定群发送及 QQ 推送验证通过。

第一次尝试被服务端关闭的具体远端原因没有协议证据，不能推断为票据失效或身份错误。本次证明一次真实断线后的有界自动恢复；不是长期稳定性或所有网络故障保证。

## 浏览器

真实 Chrome 桌面约 1463×888 与手机 390×844 检查：生产页面加载、管理登录、账号/签名分离状态、调试 get_status、实时 SSE、QQ 日志、深色主题、侧栏抽屉和虚拟列表。页面无整体横向溢出（手机 document 375 / viewport 390），调试标签局部可横向滚动。

新增“清空视图”在真实页面验证：清空后旧事件隐藏，新 API activity 与 heartbeat 继续显示；未删除服务端历史。错误状态在 API 和页面均显示离线。静态 fallback 已修为 nonfile，JS 返回 200。

## 尚未实机覆盖

Linux profile 完整扫码上线、原生 macOS 客户端宿主、Docker 引擎、私聊实发、所有 notice/request 类型、长期 token 更新/O3 调度、跨 sign 部署恢复均未实测。未支持的 action、审批、语音/视频/文件发送等明确拒绝，完整子集见 [OneBot 支持矩阵](onebot-v11.md)。

## OneBot 网页配置实机追加

2026-12-04，部署更新至 `.private/migrated/app-web-connections`，管理仍为本机 18084。仅使用自己的当前账号及本机接收端，没有向其他 QQ 用户发送验收消息。

- 管理配置测试启动真实 Kestrel，覆盖未认证、CSRF、凭据不回显、留空保留/轮换、并发 revision、绑定/名称/端口冲突、原子失败、私有 ACL、删除和迁移不携带 OneBot 配置。
- 传输测试覆盖独立 HTTP/WS 监听、账号重绑定隔离、旧 WebSocket 随 token 轮换关闭、停用释放端口、监听占用、多反向/POST worker、HTTP Authorization/HMAC、未知 POST 结果不重放、自身消息过滤、独立心跳和动态凭据脱敏。测试 runtime 为可控对象。
- 实机通过管理员 HTTP 接口创建 HTTP 3001、正向 WS 3002；真实 `get_status` 返回 online，嵌套 echo 保留。轮换后旧 token 返回 403，旧 WebSocket 关闭，新 token 成功；停用后端口不可连接，再启用成功。最后还原原有本机 OneBot token。
- 反向 WS 连接自建本机接收端，核对 Authorization、Universal 角色头、真实状态 action 与 echo；HTTP 上报接收真实 lifecycle 事件并验证 Authorization 与 HMAC。临时接收端与节点已清理，未虚构用户的外部机器人地址。
- 真实浏览器完成桌面和 390×844 手机布局检查、创建默认停用 HTTP 上报节点、编辑 HTTP 超时且保留密钥、取消编辑、删除确认取消、正向 WS 启停。手机 document.scrollWidth=375，viewport=390；编辑弹窗内部可滚动。网页创建的临时节点随后通过鉴权 API 清理。
- 再次停止 QQ 连接（保留票据）、终止已核验的所属进程、启动相同部署：两个节点的 ID、revision 及非秘密配置 SHA-256 与重启前一致；自动恢复监听，原 token 的 HTTP/WS 状态查询成功。QQ 无需扫码恢复 online/connected/tokenReady/signHealthy。
- 最新 Linux x64 自包含产物重新发布，Debian WSL 实际进程通过静态 JS、管理 401、目录 0700/文件 0600 检查。WSL 镜像网络配置报错后回退无网络模式，本机 loopback 启动检查仍通过；不计为 Linux 外部 QQ 网络验收。

验收辅助脚本的两处问题（PowerShell 数组筛选、Python websocket-client 不支持 context manager）已修正；没有把辅助脚本异常当作产品错误或成功证据。最终接口验收、重启比对结果全部通过，原始结果只留私有忽略目录。当前保留可用本机 HTTP/正向 WS 节点；反向 WS 和 HTTP 上报由管理员填写实际机器人应用地址后启用。

## 复现命令

```powershell
dotnet run --project tests/Tong.Bot.Tests -c Release -p:IsAotCompatible=false
dotnet run --project third_party/Lagrange/runtime-selfcheck -c Release -p:IsAotCompatible=false
pwsh -File scripts/test-sign-contracts.ps1 -Dotnet /path/to/dotnet
npm run typecheck --prefix web
npm test --prefix web
npm run build --prefix web
```

签名与 runtime 检查为控制台断言 runner，不能用一次无断言的 `dotnet test` 代替。真实 QQ 验收需要有效 sign 部署、用户扫码和明确授权的消息目的地。
