# Linux 已有会话恢复验证记录

日期：2026-12-06，Asia/Shanghai。对应工作区 `Tong.Bot/master` 与 `Tong.sign/main` 的未提交源码快照。两仓库原有其他改动保留；没有创建分支/worktree，没有部署、重启现有服务或向 QQ 用户/群发送消息。

## 验证等级

- **官方客户端静态证据**：在用户原有 IDA 数据库中复核 LinuxQQ 3.2.35-54395 ELF x86-64。地址、字段、调用链及不能推出的结论见 [分析报告](linux-session-recovery.md)。45 个伪代码/枚举证据文件位于忽略目录 `artifacts/linux-restore/ida`；manifest SHA-256 为 `86fd99feaa4f8d7ac649214a7e35afea7d5676829f4553a38f8051b973bfb120`。没有运行官方客户端或把函数名称当作协议验收。
- **离线/loopback**：Bot 使用真实本地 TCP、D2 加解密、HTTP 签名服务模拟器；安全 token 的业务有效性由模拟器控制。Sign core 使用合成 peer 验证实际 GCM/ECDSA、身份和期限检查。两者不是一次真实 QQ 联调。
- **真实本地 HTTP/native provider**：Linux Release 的 LoginSigner 实际生成安全任务与签名，检验并发幂等、畸形安全响应、上下文释放和真正的子进程崩溃/重启；没有模拟成功响应来声称 native provider 获得 QQ token。
- **真实 QQ**：未执行。旧票据是否被 QQ 接受、安全任务能否在该旧会话下完整成功、业务请求接受情况和线上时延均未验收。

## 检查结果

Linux 工作目录统一为 sshServers `default` 的 `/opt/Tong/recovery-20261206`，其下 `src`、`cargo-home`、`targets`、`tool-deps`、`tmp`、`logs`、`archives`、`artifacts` 集中管理。使用已有 Rust 1.97.1；缺少的 Clang 18 头文件只解包到该工作目录，未修改服务器全局安装。最终 Linux 结果来自该服务器，不使用之前中断的 WSL 构建结果。

| 检查 | 结果 |
| --- | --- |
| Bot Windows `cargo test --locked --workspace -- --test-threads=1` | 378 通过，1 忽略；最终测试目录修正后额外重跑 media_context 的2项均通过 |
| Bot Linux 同一完整命令 | 379 通过，1 忽略；多出的 Unix symlink 检查通过 |
| Bot 19场景恢复矩阵，Linux 再执行并开启计时 | 全部通过；每项均断言 KX/EasyLogin 次数与旧文件保留规则 |
| Bot fmt、core/runtime all-targets strict Clippy | Windows/Linux 通过 |
| Bot 整个 workspace strict Clippy | 未通过：现有 server 代码有38条诊断；包括过多参数、测试模块位置等，不声称整个 workspace lint 通过 |
| Bot 前端 | 12个文件、125项测试通过；TypeScript/Vite 生产构建通过 |
| Bot `cargo build --locked --release --workspace` | Windows/Linux 均通过；Linux生成三个可执行文件，并在隔离随机端口验证Release健康接口与静态管理页 |
| Sign `cargo test --locked` | Windows 248通过；Linux 265通过；均无忽略/失败 |
| Sign fmt、`cargo clippy --locked --all-targets -- -D warnings` | Windows/Linux 通过 |
| Sign 前端 | `npm run check`、`npm run build` 通过 |
| Sign `cargo build --locked --release` | Windows/Linux 均通过 |
| Sign Windows Release HTTP | 原HTTP、恢复并发/错绑定/重放、实际崩溃重启通过；不具备Linux native安全来源 |
| Sign Linux Release HTTP | 原HTTP要求native安全来源、新恢复测试、Mac HTTP以及实际崩溃重启全部通过 |
| vendor 来源/校验 | SOURCE.json保留；INTEGRATION.json的24个文件哈希逐一通过，本次补丁与证据manifest已记录 |

忽略项是已有 `onebot::live_reads::authorized_readonly_acceptance`，需要明确指定真实账号与临时签名环境，未将它计为通过。Linux 首次测试发现 `media_context` 的测试目录含 `../..`，被生产私有目录规则拒绝；修复仅对已创建的测试目录做 canonicalize，再执行完整回归通过。

## 恢复矩阵与请求次数

下列次数是本地 QQ 模拟对端实际收到的协议包，不是 HTTP 重试/轮询次数。安全任务栏不含普通签名探针（成功恢复另做1次签名）；业务包仅发送到 loopback。

| 场景 | 注册 | D2心跳 | 安全任务 | KeyExchange | EasyLogin | 签名业务包 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 有效旧票据、无token、无A1 | 1 | 1 | 1 | 0 | 0 | 1 |
| 有效旧票据、有模拟token、无A1 | 1 | 1 | 0 | 0 | 0 | 1 |
| 注册明确D2过期后回退成功 | 2 | 1 | 1 | 1 | 1 | 1 |
| 首心跳明确A2/D2失效后回退成功 | 2 | 2 | 1 | 1 | 1 | 1 |
| 回退EasyLogin失败 | 1 | 0 | 0 | 1 | 1 | 0 |
| 票据拒绝且缺A1 | 1 | 0 | 0 | 0 | 0 | 0 |
| 错账号 | 1 | 0 | 0 | 0 | 0 | 0 |
| 错设备 | 0 | 0 | 0 | 0 | 0 | 0 |
| 畸形注册 | 1 | 0 | 0 | 0 | 0 | 0 |
| 空心跳 | 1 | 1 | 0 | 0 | 0 | 0 |
| 普通SSO拒绝 | 1 | 0 | 0 | 0 | 0 | 0 |
| 注册途中取消 | 1 | 0 | 0 | 0 | 0 | 0 |
| 初始化途中取消 | 0 | 0 | 0 | 0 | 0 | 0 |
| 注册断线后有限重连 | 2 | 1 | 1 | 0 | 0 | 1 |
| 首次上线后断线重连 | 2 | 2 | 1 | 0 | 0 | 1 |
| 签名服务context丢失 | 1 | 1 | 0 | 0 | 0 | 0 |
| 安全任务拒绝 | 1 | 1 | 1 | 0 | 0 | 0 |
| 已上线后的重连票据拒绝 | 2 | 1 | 1 | 0 | 0 | 0 |
| 已上线后的业务拒绝 | 1 | 1 | 1 | 0 | 0 | 1 |

服务端另覆盖60秒恢复过期、时钟倒退、跨上下文/代次/UID/设备/序号重放、取消/重试/close、4个并发同幂等键重放、账号切换及真实认证token过期。现有HTTP结果未知对账/取消与普通Linux扫码、EasyLogin、Mac回归均在完整测试中执行。

## 计时

Linux本地单次样本，2026-12-06 17:26 CST。0ms代表小于日志的毫秒分辨率，非零成本。未作多轮线上性能对比。

| 阶段 | 无token | 有模拟token |
| --- | ---: | ---: |
| 签名owner准备（与TCP并行） | 4ms | 3ms |
| TCP建连（与owner并行） | 0ms | 0ms |
| 恢复准备墙钟，含上述并行工作和Alive | 7ms | 6ms |
| 注册请求 | 0ms | 0ms |
| 首个有效D2心跳请求 | 0ms | 0ms |
| 签名就绪，含安全任务/普通签名探针 | 8ms | 1ms |
| 连接交接至在线墙钟 | 16ms | 12ms |
| 顺序总计（恢复准备+交接至在线） | 23ms | 18ms |

注册/心跳/签名就绪属于交接至在线的子阶段，不能再加到总计。并行owner/TCP也不能相加。计时日志不包含票据、密钥、token或完整签名。这些数字只验证计时边界与请求数，**不代表线上提速**。新Linux服务进程没有磁盘sec_token，实际必须执行安全任务；有token样本不代表跨进程恢复已实现。

## 交付和部署约束

构建产物与校验清单集中在 `artifacts/linux-restore/release/`；服务器副本位于 `/opt/Tong/recovery-20261206/artifacts/`。包名为 `Tong.Bot-linux-x64.tar.gz`、`Tong.sign-linux-x64.tar.gz`、`Tong.Bot-windows-x64.zip`、`Tong.sign-windows-x64.zip`。源码快照、逐文件哈希及执行日志放在 `artifacts/linux-restore/ssh/`。最终二进制/压缩包哈希以交付目录 `SHA256SUMS.json` 为准，不能仅凭仓库HEAD复现已有脏工作区。

Linux包在Ubuntu 24.04服务器构建，x86-64、动态glibc，要求 **glibc 2.39及以上**。Bot包包含三个Rust可执行文件和完整web静态资源。Sign包保留vendor SOURCE/INTEGRATION及第三方声明；Windows Sign仅用于离线/HTTP契约检查，Linux安全任务生产运行使用Linux x64包。

准备部署时先正常停止旧版Sign进程，再升级Sign并确认 `full_lifecycle=true`、`session_recovery.revision=1`；随后升级Bot及web资源。不得混用旧版会删除owner.lock的生命周期。此任务未执行上述部署动作。

快路径需要匹配profile/设备的D2、D2Key、账号/UID及可用签名服务。只在首个有效心跳之前，对关联且同账号的D2加密注册/心跳回包中 `-10001/-10003` 执行一次正常EasyLogin。网络、签名服务、身份、畸形数据及上线后的错误不触发登录回退。无A1且旧会话有效可以上线；必须重新登录而缺A1时返回 `EASY_LOGIN_A1_MISSING`，使用现有二维码续期/重新扫码入口。

正常Bot退出释放签名context，重启重新验证会话；若强杀Bot而Sign仍保留旧owner，新进程不会接管活跃上下文或导入其token。现有owner空闲回收默认900秒，未回收时可能返回占用错误；不能把该错误解释为QQ票据失效。Sign自身崩溃重启后的OS锁释放、旧context拒绝及新context创建已实测。未新增跨上下文接管协议或Linux安全token磁盘缓存。

真实QQ验收尚需指定可用测试账号/现有账号目录、匹配设备，以及隔离签名服务的连接信息；建议先运行已存在的授权只读验收入口，检查旧会话上线、真实安全任务和需要签名的只读请求。消息发送另行授权。
