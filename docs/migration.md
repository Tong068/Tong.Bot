# 独立存储与加密登录态迁移

## 集成 API

全部实现在 `Tong.Bot.Storage`，不依赖 runtime、签名服务或网络。

```csharp
var store = new FileInstanceStore(clientSettings); // IInstanceStore
var device = DeviceFactory.Create(Profiles.Linux); // Name == Model == Tong-xxxx
var named = DeviceFactory.CreateNamed(Profiles.Linux, "Tong-demo");
string id = DeviceFactory.NewId();
var migration = new MigrationService();
byte[] exported = migration.Encrypt(snapshot, exportPassword);
InstanceRecord candidate = migration.Decrypt(uploadedBytes, exportPassword);
MigrationPreview preview = migration.Preview(candidate);
// 主 API 验证一次性确认 token，确认目标 runtime 已停止后：
await migration.ImportAsync(destinationStore, candidate, overwrite: false, ct);
```

准确签名：

```csharp
FileInstanceStore(ClientSettings settings)
Task<IReadOnlyList<InstanceRecord>> ListAsync(CancellationToken ct = default)
Task<InstanceRecord> GetAsync(string id, CancellationToken ct = default)
Task SaveAsync(InstanceRecord record, bool overwrite = true, CancellationToken ct = default)
Task DeleteAsync(string id, CancellationToken ct = default)

static string DeviceFactory.NewId()
static DeviceIdentity DeviceFactory.Create(string profile, string? model = null)
static DeviceIdentity DeviceFactory.CreateNamed(string profile, string name, string? model = null)
static void InstanceValidation.Validate(InstanceRecord record)
static void InstanceValidation.ValidateDeviceName(string name)
static void InstanceValidation.ValidateModel(string profile, string model)
static void InstanceValidation.ValidateId(string id)

MigrationService() // 无依赖，不读取客户端/签名服务密码或 token
byte[] Encrypt(InstanceRecord record, string password)
InstanceRecord Decrypt(byte[] data, string password)
MigrationPreview Preview(InstanceRecord record)
Task ImportAsync(IInstanceStore store, InstanceRecord record,
    bool overwrite = false, CancellationToken ct = default)
```

`MigrationPreview` 字段：`MaskedId`、`MaskedDisplayName`、`Profile`、`ProtocolVersion`、`DeviceModel`、`MaskedDeviceName`、`MaskedAccount`、`MaskedNickname`、`Bound`、`HasTickets`、`CreatedAt`。短文本完全遮盖，其他身份文本只保留末两个字符元素；Mac 公共固定型号可见，Linux 自定义型号脱敏。没有 GUID、AndroidId、Qimei、SignDeviceId、UID、任何票据内容或完整账号。

主 API 持有解密后的候选记录，负责预览、短期一次性确认 token、过期/重放防护和目标 runtime 排他协调。预览和解密不会写入存储。确认时导入同一候选记录，不从前端接收另一个未验证的记录。`ImportAsync` 默认不覆盖；覆盖必须由 API 明确传入 `true`。自定义 `IInstanceStore` 必须自行提供原子 Save 语义；本模块的 `FileInstanceStore` 提供此保证。

管理 API 为用户核对迁移目标，展示真实设备名和型号、脱敏账号及迁移条件，不返回票据、GUID 或 sign 安全状态。预览缓存和请求持有独立票据数组，登出/过期只清理缓存，不破坏已取得的快照；请求结束清理自身副本。所有冲突在写入前检查，覆盖要求目标已停止；导入接口不会先停止目标再报告冲突。等待操作锁期间登出会取消排队操作。

## 存储与设备身份

每个独立 `ClientSettings.DataDirectory` 下建立私有 `instances` 目录，一条实例一个 `<id>.json`，另有 `.store.lock`。不会读取其他客户端、开发目录或旧 runtime 缓存。ID 限 1–64 位小写 ASCII 字母/数字/下划线/短横线，首位必须为字母或数字，拒绝 Windows 设备名、路径及目录穿越。文件内 ID 必须与文件名一致。

设备名称为 `Tong-` 加 4 位均匀采样的小写字母数字；名称只是展示标签，不用作唯一标识。实例 ID/GUID 使用 CSPRNG 生成 128 位随机数，AndroidId 使用 64 位，SignDeviceId 初始等于 GUID，Qimei 初始空，Bound 初始 false。加载、保存、导出、导入均原样保留身份，绝不重新生成；runtime 的首次 Mac 绑定更新由 runtime 自行负责。

Linux 默认 `Model == Name`。Mac profile 保留展示名称，但型号必须是 `Macmini8,1`，参考 `F:\备份\Lagrange.Core\Lagrange.Core\Common\TongMacSignProvider.cs` 的 `CreateAndBindAsync` 和 `F:\备份\Tong.sign\src\macos\device_provider.rs` 的 `MODEL`。仅接受 Contracts 中 Linux/Mac 两个 profile 和协议版本 `54395`。设备名称与型号按严格 UTF-8 编码最多 64 **字节**，拒绝控制字符、无效代理字符和空白名称；不会自动截断或修正旧身份。

Windows 复用 `Security.PrivatePermissions` 的当前用户唯一受保护 ACL，目录/文件禁止继承其他用户权限。Unix 目录 0700、文件（含锁与临时文件）0600。存储拒绝路径及祖先上的符号链接/reparse points。私有目录不应由其他以同一 OS 身份运行的不可信程序修改。

保存先验证并构建固定 DTO，获取跨进程文件锁，同目录 CreateNew 临时文件，写入并 `Flush(true)`，最后同文件系统原子 rename。提交前失败/取消保留旧目标，失败时清理临时文件；没有先删旧文件、逐字段写入或跨目录复制回退。默认创建冲突返回 409；显式覆盖为整个快照的替换，不进行字段合并。`.tmp` 不参与列表，异常退出残留的临时文件不会被自动导入。列表/读取遇到损坏记录会报错，不静默丢弃。

原子可见性以支持原子 rename 的本地文件系统为前提；这里不承诺网络盘语义，也未实现目录 fsync 的断电持久性保证。取消在 rename 前最后检查，rename 提交后不再抛取消异常。文件锁协调同目录的本实现，不能替代 API 对正在运行实例的生命周期锁。

## 明确的持久化字段白名单

记录 DTO：`schemaVersion`、`id`、`displayName`、`profile`、`protocolVersion`、`createdAt`、`device`、`tickets`。

设备 DTO：`name`、`model`、`guidHex`、`androidId`、`qimei`、`signDeviceId`、`bound`。`signDeviceId` 是本地公开设备绑定标识，不是签名 token/context。

票据元数据：`uin`、`uid`、`nickname`。`LoginTickets.Values` 只接受下列大小写敏感的键，映射成 DTO 的固定 camelCase 属性，字节以 JSON Base64 编码：

| BotKeystore.WLoginSigs / Values 键 | 内容 |
| --- | --- |
| A1, A1Key | 本地登录恢复材料 |
| A2, A2Key | QQ 登录票据与关联密钥 |
| D2, D2Key | QQ 会话票据与关联密钥 |
| NoPicSig, TgtgtKey | QQ 登录辅助材料 |
| Ksid, SuperKey | QQ 票据材料 |
| StKey, StWeb, St | QQ 票据材料 |
| WtSessionTicket, WtSessionTicketKey | QQ WtLogin 票据材料 |
| RandomKey, SKey | BotKeystore 中的 QQ 密钥字段 |

字段依据只读 `F:\备份\Lagrange.Core\Lagrange.Core\Common\BotKeystore.cs` 核对。缺失与空数组可分别往返保留。`PsKey` 是字典，不纳入 v1；不接受 `Values`、任意域名或额外键。禁止反射枚举 runtime 对象生成迁移数据。

导出**不含** QQ 密码、sign/API/admin/OneBot token、ClientSettings、HTTP 地址、BotContext、State、ECDH 私钥、登录尝试、QR/sms 验证上下文、context/lease/socket/generation、事件与聊天日志。只序列化这里的显式 DTO，绝不序列化整个 runtime 或 BotKeystore。

## 加密容器 v1

使用 .NET `Rfc2898DeriveBytes.Pbkdf2` / `AesGcm` 成熟实现：PBKDF2-HMAC-SHA256 固定 600,000 次，独立 16 字节随机盐，32 字节 AES-256 密钥，12 字节随机 nonce，16 字节 GCM tag。每次导出重新生成盐和 nonce。整个 48 字节头作为 GCM AAD 认证。仅支持明确的 suite/version，不降级，不接受不受限的 KDF 成本。

| 偏移 | 字节数 | 内容 |
| --- | --- | --- |
| 0 | 8 | ASCII `TONGBOTM` |
| 8 | 1 | 容器版本 1 |
| 9 | 1 | 算法套件 1 |
| 10 | 2 | 保留，必须为零 |
| 12 | 4 | Big-endian iterations = 600000 |
| 16 | 16 | CSPRNG salt |
| 32 | 12 | CSPRNG nonce |
| 44 | 4 | Big-endian 密文/明文长度 |
| 48 | N | 密文 |
| 48+N | 16 | GCM tag |

解密后的独立 **ExportDto** 为：

```json
{
  "schemaVersion": 1,
  "clientCompatibility": "tong.bot/1",
  "exportedAt": "2026-12-04T12:00:00+00:00",
  "instance": { "schemaVersion": 1, "createdAt": "2025-01-02T03:04:05+00:00" }
}
```

示例 `instance` 仅展示时间区别，实际必须包含全部必填实例/设备/票据元数据。`exportedAt` 每次 Encrypt 取 UTC 当前时间，必须晚于 Unix epoch，且不能比解密端当前时间未来超过 5 分钟。`instance.createdAt` 是实例原始创建时间，原样保留。`clientCompatibility` 是数据兼容代号，当前只接受 `tong.bot/1`；应用补丁版本不改变此代号，数据契约破坏性升级必须有显式版本处理，未知旧/新版本一律拒绝。容器版本、导出 schema、记录 schema、客户端兼容代号、QQ profile/protocol 分别验证，不猜测兼容性。

导出密码由调用者单独提供，不从 QQ/管理员/签名配置派生。要求至少 12 个 UTF-16 字符且 UTF-8 不超过 1024 字节，不能全为空白；不 trim、不正规化。调用端应提供独立的迁移密码输入。派生密钥、密码 UTF-8 缓冲和明文缓冲在 finally 中清零；托管字符串/返回 DTO 的生命周期仍由调用端负责，禁止记录日志。

明文记录/导出最多 256 KiB，容器最多 262208 字节（`MigrationService.MaxFileBytes`）；单票据最多 16 KiB，总票据最多 128 KiB；严格限制 JSON 深度为 8、拒绝重复/未知属性、缺少必填属性、类型不符、错误 Base64、非法 ID/账号/设备/profile、超限输入、截断及尾随字节。入站 HTTP 上传也必须在读全 body 前执行同样的大小上限。存储 JSON 是私有权限保护的本地明文；迁移文件才使用上述密码加密。

## 错误与检查

对外校验错误使用 `ClientFault`：`instance_conflict` 为 409，`instance_not_found` 为 404，大小超限为 413，不支持的版本/兼容代号为 422。错误密码与认证失败（密文/tag/salt/nonce 篡改）统一为 `migration_authentication_failed`；未知容器/算法版本为 `migration_version_unsupported`，不兼容客户端为 `migration_client_incompatible`。文件 I/O/权限故障不伪装成密码错误。主 API 应将未处理 I/O 失败映射为不包含本地路径的通用服务错误。

`Tong.Bot.Tests.StorageChecks.RunAsync()` 是无 xUnit 静态检查，失败抛异常，由共享测试入口集中调用。已在 Windows、指定 .NET 10.0.404 SDK 的独立临时运行器中实际通过：

- CSPRNG 身份与重启保存；Linux Name/Model 一致，Mac 型号约束；UTF-8 64/65 字节边界。
- 两个独立数据目录的实际导出/解密/导入，全部身份与票据逐字节一致，源目录原字节不变。
- 默认冲突、显式覆盖、取消、8 个独立 store 并发创建仅一个成功。
- Windows 文件拒绝 delete-sharing 触发真实原子替换失败，目标字节完整、临时文件清理；目录占位触发实际 I/O 提交失败，其他实例与占位原态完整。
- Windows 当前用户唯一受保护 ACL；Unix 0700/0600 检查代码也已包含，但本轮没有 Linux 执行环境，不声称已实测 Unix。
- 错误密码、密文/tag/salt/nonce 篡改、KDF 降级/过量成本、容器版本、大小与截断。
- 使用独立测试容器加密器重新认证非法明文，验证不兼容 clientCompatibility、导出时间、记录 schema/profile/protocol、重复/未知字段、非法票据、设备与账号。
- 脱敏预览、固定字段集合、禁止输出运行时和配置秘密。

检查使用临时生成的测试身份和票据，不接入 QQ、不证明线上免扫码恢复或 QQ 服务端接受迁移。迁移后的 runtime 需要新建自身网络/签名上下文，不能恢复源进程 context/lease/socket/generation。
