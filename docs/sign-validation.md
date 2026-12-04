# 离线签名生命周期验证与来源审查

记录日期：2026-12-04。工作区为 `F:\备份\Tong.Bot` 的共享 `master`，本任务不建分支/worktree、不提交。只维护 `tests/Tong.Sign.Adapter.Tests/**`、`scripts/test-sign-contracts.ps1` 和本文。`third_party/Lagrange`、Runtime、OneBot 及 `docs/validation` 由其他代理维护。

## 离线适配器检查

使用 .NET SDK **10.0.404**，只读执行 `F:\备份\Tong.sign\.private\dotnet\dotnet.exe`：

```powershell
pwsh -NoProfile -File .\scripts\test-sign-contracts.ps1
# 已恢复依赖后，禁止再次 NuGet restore：
pwsh -NoProfile -File .\scripts\test-sign-contracts.ps1 -NoRestore
```

这是控制台断言套件，必须用脚本执行；`dotnet test` 不会自动运行这些断言。失败返回非零退出码。初次 build 可能访问 NuGet 恢复包；测试执行仅使用合成 HttpMessageHandler、127.0.0.1 HttpListener 和 TCP 回环。构建中间产物、引用项目产物和 CLI home 放在测试目录的 `.artifacts`、`.dotnet-home`，不向只读 SDK 目录写入。每项新增检查有 30 秒上限，整个测试进程有 90 秒退出上限。

测试项目只引用 `../../third_party/Lagrange/Lagrange.Core/Lagrange.Core.csproj`，间接使用其余三个源码项目。必须保留 `AssemblyName=Tong.Adapter.Tests`：friend 声明在 `Lagrange.Core/Common/TongTestAccess.cs`，不是 `AssemblyInfo.cs`。本次编译自动选中 Core net9.0，独立测试目标为 net10.0。

没有读取真实 config、token、log、QR 或 session。所有票据、设备、账户与凭据由测试合成；禁用自动重连/登录和服务器优选；程序拒绝 URL、token、live-test 参数。Mac keystore 的序列化仅在内存进行。

| 范围 | 可核验行为 | 测试位置 |
| --- | --- | --- |
| Linux 登录绑定 | key_exchange、qr_fetch/qr_poll、captcha_continue；签名失败拒绝未签名发送；required 与 fixed_list 分流 | `Program.cs` |
| Linux 快捷登录 | 合成 A1/D2 留在本地；新 login_service SDK；实际 AES-GCM/protobuf 编解码；登录成功与 initialize_account 分开；未知挑战拒绝 | `EasyLoginChecks.cs` |
| Linux HTTP | 真实 HttpClient → 回环 HTTP：6 字段 sec-sign、整数 UIN/seq、GUID/QUA、body SHA-256、原始正文、Bearer、Content-Type、生命周期 headers、generation/action、完整 callback | `SignContractChecks.HttpShapeAsync` |
| HTTP 幂等 | Linux 丢回包后两次请求 key/raw JSON 相同；两次都失败后 action 被隔离，显式 reconcile 第三次沿用原键原正文且不重连 QQ；Mac 同样验证第三次 reconcile 原键原正文 | `RetryAsync`、`MacIntegrationChecks.RetryChecks` |
| SSO 回包关联 | command/seq/connection_generation 匹配；错误命令、旧连接拒绝；安全请求 Unknown 后原匹配迟到回包可完成 | `Program.cs`、`MacIntegrationChecks.cs` |
| Linux O3 | 实际 runtime pump；服务准备的 body/signature 原样走 SSO；不递归普通 signer；超时 complete_report unknown 为终态；迟到/重复回包和重连不重发；空闲不再 prepare | `SignContractChecks.O3Async` |
| Mac 隔离 | 只使用 `/api/tong/macos/v1/contexts`；逐动作精确字段，无 Linux generation envelope；完整 profile/policy/revision；SDK GUID、身份切换、冷态拒绝、长短签名、服务重启隔离 | `MacIntegrationChecks.cs` |
| Mac O3 | SDK 报告体/signature 原样发送；host_status 与 SSO retcode 分开；重复回包不重复完成；任意 trpc.o3 正文拒绝；空闲只读查询 | `MacIntegrationChecks.cs` |

接口期望只读参考 Tong.sign 的 `http-protocol.md`、`sign-service.md`、`linux-o3.md`、`macos-o3.md`、`macos-sdk-api.md`。对应内容 SHA-256 记录在 [source-review.json](../tests/Tong.Sign.Adapter.Tests/source-review.json)。

## 实际运行结果与 runtime 交接

按用户要求直接通知 runtime 代理后，已确认 O3 修复到位，并且由验证代理**仅重跑一次完整套件**。该次构建成功，**0 warning / 0 error**；移植的 **58 项**通过（Mac 39 项），新增 **8/8 组全部通过**，脚本最终退出 **0**。原失败断言全部保留，无跳过或“已知失败算通过”。runtime 代理另行执行的自检不计入本次单次复测。

| 检查与最新状态 | 原始复现结果 | 实现定位与修复方向 |
| --- | --- | --- |
| Linux unknown create 不得换键再创建：已通过 | 第一次创建两次丢回包后，再次 StartLoginAsync 曾发出第三个请求，使用新键 | runtime 已增加 `_uncertain` 隔离和显式 ReconcileAsync，复测不再新键创建 |
| Linux O3 非零 SSO 回包长度：已通过 | 输入 retcode=-7、body=0405，原 complete_report 为 `{"kind":"response","transport_error":0,"sso_retcode":-7,"body_bytes":0}` | runtime 将 `SsoPacker.Parse` 非零 retcode 分支改为 `new BotSsoPacket(command, payload, sequence, retCode, extra)`；本次实测保留 retcode=-7 且 body_bytes=2 |
| Linux HTTP 504 Unknown：已通过 | 合成 504 JSON 返回后曾 `OutcomeUnknown == false` | runtime 已将 504 归为未知 HTTP 结果并保存原键正文；复测 Unknown 成立 |
| Mac HTTP 504 Unknown：已通过 | 合成 504 返回后曾 `OutcomeUnknown == false`，待决 HTTP 操作被清除 | runtime 已将 504 从确定拒绝路径分离；复测 Unknown 成立 |

504 fixture 的 `code=1504/message=HTTP_OUTCOME_UNKNOWN` 是合成错误封装，不声称真实服务采用此稳定码。断言针对 `sign-service.md` 明确规定的 HTTP 504 未知结果行为，不依赖某个 message 的拼写。

修复由 runtime 代理完成，验证代理未改上述实现。新 CloseAsync 读取 status.generation 后，测试桩补齐文档要求的 generation 字段。最终复测的源码输入摘要、程序集 SHA-256、执行时间与结果记录在 source-review.json；回环运行输出保存于被忽略的 `tests/Tong.Sign.Adapter.Tests/.artifacts/last-run.txt`。本套件没有运行生产 Rust 服务，没有重复或替代主代理的在线检查。

通过仅证明客户端契约、真实序列化与回环传输行为。合成 HTTP 服务不会验证 Rust 状态机、P256/GCM/proof 或真实 token。O3 的业务接受不由 retcode=0、空正文或模拟 authenticated=true 推断；不构成真实 QQ 登录、扫码、收发消息、长期重连或官方行为等价验收。

## 主代理反馈的 live 结果

2026-12-04 用户在本任务明确反馈：实际 sign 服务两个 profile 的 health/capability 可用；live Mac 已扫码、token ready，且指定群文本 send 和 QQ push 均真实通过。本节是用户/主代理提供的现场结果记录，不是上述离线套件的执行结果；验证代理没有读取现场配置、凭据、二维码、会话或日志，没有再次做 live 操作。migration 恢复由主代理负责，其完成状态不在本次已验证范围内。

## 来源检查

源为本地 `F:\备份\Lagrange.Core`，HEAD **b3e4d2152fdeb1add9bc07e61baaccbad6dcb3b3**，origin 为 [Tong068/Lagrange.Core](https://github.com/Tong068/Lagrange.Core)，upstream 为 [LagrangeDev/Lagrange.Core](https://github.com/LagrangeDev/Lagrange.Core)。来源必须表述为 **该提交 + 本地 dirty 补丁 + Tong.Bot runtime 修改**，不是干净上游提交。

只读 Git 状态发现 9 个 tracked dirty 路径：`BotSsoPacket.cs`、`TongMacSdkClient.cs`、`TongMacSignProvider.cs`、`PacketContext.Mac.cs`、`TongLoginBridge.cs`、`SsoPacker.cs`、`docs/tong-mac-sdk.md`、`docs/tong-mac-source.json`、`tests/Tong.Adapter.Tests/MacIntegrationChecks.cs`（完整相对路径见快照）。没有读取这些 docs 的实际内容，也没有将来源仓库 reset/clean。

`Program.cs`、`EasyLoginChecks.cs`、`MacIntegrationChecks.cs` 从原测试改编，保留原断言和合成 transport 辅助逻辑；移除 Milky DI、Milky message、container smoke 和真实 HTTP 入口，Mac 内存序列化改用 System.Text.Json，补充严格 HTTP 字段断言与超时上限。没有搬入 Milky 源码或以重新声明生产 DTO 的方式冒充实际客户端序列化。

[source-review.json](../tests/Tong.Sign.Adapter.Tests/source-review.json) 保存：源 HEAD、dirty 路径、3 个复用原文件的 SHA-256、5 篇契约文档 SHA-256、四项目 `.cs/.csproj` 文件数及排序映射摘要、复制目标与源的差异 SHA-256、独立测试文件 SHA-256。排除 bin/obj/.artifacts，不扫描运行数据。快照只表示记录时点；共享工作区后续 runtime 修复会改变目标摘要。

## 许可证检查（仅 primary sources）

2026-12-04 核对本地根目录与 `git ls-tree --name-only HEAD`：当前源没有根 LICENSE/COPYING。原测试三文件和测试 csproj 没有独立许可证声明；本次按用户授权仅进行本地移植和验证，不发布，不据此声称已获得再分发许可。

| 对象 | 证据与准确结论 |
| --- | --- |
| 上游当前 master | GitHub 官方 [repo API](https://api.github.com/repos/LagrangeDev/Lagrange.Core) 返回 `default_branch=master, license=null`；[license API](https://api.github.com/repos/LagrangeDev/Lagrange.Core/license) 返回 HTTP 404；固定 [e1bd4baa16fa86ef000154e3eecb7816a29b63a7 根树](https://github.com/LagrangeDev/Lagrange.Core/tree/e1bd4baa16fa86ef000154e3eecb7816a29b63a7) 无根许可证。null/404 表示本次未获得根许可证，不能推断整个项目任意使用或历史上从无许可。 |
| 上游历史 v1 | [固定提交 e17fe35641d3a1dc9955566fa875232551224441 的 LICENSE](https://github.com/LagrangeDev/Lagrange.Core/blob/e17fe35641d3a1dc9955566fa875232551224441/LICENSE) 存在，内容为 GNU GPL Version 3（2007-06-29）；该文件 Git blob 为 `e72bfddabc15be5718a7cc061ac10e47741d8219`。这只证明该分支文件，不能自动覆盖当前 V2、dirty 补丁或新增测试。 |
| Lagrange.Proto | 本地 csproj 以及上游固定 [Lagrange.Proto.csproj](https://github.com/LagrangeDev/Lagrange.Core/blob/e1bd4baa16fa86ef000154e3eecb7816a29b63a7/Lagrange.Proto/Lagrange.Proto.csproj) 明确声明 `PackageLicenseExpression=GPL-3.0-or-later`。 |
| Lagrange.Proto.Generator | 本地 csproj 以及上游固定 [Lagrange.Proto.Generator.csproj](https://github.com/LagrangeDev/Lagrange.Core/blob/e1bd4baa16fa86ef000154e3eecb7816a29b63a7/Lagrange.Proto.Generator/Lagrange.Proto.Generator.csproj) 明确声明 `GPL-3.0-or-later`。 |
| Lagrange.Core / Core.Generator | 本地两个 csproj 无 PackageLicenseExpression；上游固定 [Core.csproj](https://github.com/LagrangeDev/Lagrange.Core/blob/e1bd4baa16fa86ef000154e3eecb7816a29b63a7/Lagrange.Core/Lagrange.Core.csproj) 同样未声明。不能把 Proto 的包许可推成整个源码树的统一许可。 |
| Tong fork / 本地补丁 / 原测试 | [fork repo API](https://api.github.com/repos/Tong068/Lagrange.Core) 本次返回 `license=null`；本地根无 license，原测试无额外声明。作者和具体补丁的授权链尚未解决；没有补写、猜测或重新许可第三方代码。 |

四个程序集/项目必须分别记录许可证据；当前仅 Proto 两项有明确 SPDX 元数据，Core 两项和复用测试仍未确认。这是来源审查结果，不阻塞用户明确要求的不发布本地验证。
