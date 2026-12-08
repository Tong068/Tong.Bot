# LinuxQQ 双版本

默认继续使用 54395。协议版本与 Bot 或 Tong.sign 宿主操作系统无关。

| profile | QUA | SSO appid | 固定签名命令数 |
| --- | --- | --- | --- |
| `linux-x64-3.2.35-54395`（默认） | `V1_LNX_NQ_3.2.35_54395_GW_B` | 537403759 | 167 |
| `linux-x64-3.2.36-55173` | `V1_LNX_NQ_3.2.36_55173_GW_B` | 537404842 | 179 |

管理台「创建实例 → 协议版本」选择对应版本。已有实例的版本固定；切换时创建新实例并重新扫码。签名服务必须在能力接口中报告所选版本的完整生命周期支持；旧服务没有55173能力时显示不可用，不回退到54395。

管理 API `POST /admin/api/instances`（使用已有管理员会话及 CSRF 请求头）的新版正文：

```json
{"displayName":"Linux 55173","profile":"linux-x64-3.2.36-55173","deviceName":"Tong55173"}
```

旧版使用 `"profile":"linux-x64-3.2.35-54395"`。既有默认 Rust 接口、旧 registry 中省略的 profile、旧设备格式和旧账号目录继续指向54395；不会把历史状态改标新版。管理创建接口仍要求显式 profile。

## 实现与状态隔离

版本身份集中在 `crates/core/src/profile.rs`：QUA、版本、线上SSO appid、协议平台参数、wrapper来源哈希、签名名单。55173共享现有Linux QR/OICQ、SSO v12、EasyLogin、账号初始化、安全通道、O3和会话恢复代码。两个版本均使用 `fixed-zero-v1`；没有复制Frida检测位，也没有硬编码“前三次”材料分支。

创建 `/api/tong/v1/contexts` 与 `/api/sign/request` 都显式发送所选profile。创建回执校验profile/QUA，每次签名和安全/O3任务校验extra的QUA。只有54395接受旧服务省略profile/QUA的创建回执。409 `CONTEXT_PROFILE_MISMATCH` 是终止性错误，不重试、不降级、不改QUA继续发送。Bot不再调用旧 `sec-sign`；该服务接口要求QUA属于上下文版本。

本地未决HTTP台账按 `profile:GUID` 隔离；不同版本可用相同GUID创建独立owner。同一版本同GUID仍被锁定。QQ连接、请求序号、签名状态及业务缓存隶属各账号实例，实例保存到独立UUID目录。设备绑定profile和wrapper哈希；会话绑定profile、设备和SSO appid。导入、启动、恢复均校验绑定，不跨版本复用票据。切换版本必须创建新上下文。

恢复仅用当前实例的保存会话验证真实注册和D2心跳，再初始化账号SDK及安全通道；Tong.sign重启后的上下文重建保留原profile。不持久化或跨owner导入签名token。

`trpc.login.ecdh.EcdhService.SsoNTLoginQrLogin` 属于55173签名名单，但其独立登录生命周期尚未实现。现有扫码仍用 `wtlogin.trans_emp → wtlogin.login`；普通SSO入口拒绝登录生命周期命令，不能把新命令当业务请求发送。

## 官方来源及证据

本地参考：Tong.sign的 `docs/linux-profiles.md`、`docs/linux-55173-validation.md`、`resources/linux-55173-v1/provenance.json` 和 `vendor/snowluma/crates/core/src/sso/signed_commands_55173.txt`，均只读。

- 官方安装包 `QQ_3.2.36_261202_amd64_01.deb` SHA256：`a294bfa86aa1c660734a061301ee3fe39b3349d707cd27f7bbaf0cb3d6621ec9`。
- wrapper SHA256：`81e4fc55328996902706dedecddb145114a74bf805702632ac6685027bd23c77`。
- 179项命令文件SHA256：`f3f85a86dfc462b7f5ccd91b8cbf69ae9d8256cea1af3bf36ae1ff35319941c5`，完整包含旧167项。
- Tong.sign已有官方扫码观察记录：`wtlogin.trans_emp → wtlogin.login`、安全建立/访问回调、token长度由0变为12；末段变换54次匹配各自材料阶段，其中51次初始化后、3次初始材料。这不等于服务生成的完整签名获QQ验收。
- 本次2026-12-08另启隔离HOME/XDG/Xvfb官方冷启动实例，只观察wrapper ELF VA `0x67358a0`（SSO v12 `EncodeReqHead`）的公开协议字段。`wtlogin.trans_emp` 和O3报告均观察到SSO appid **537404842**、locale2052、protocol12、空版本字符串。函数将配置首个u32写入SSO appid字段（写入点 `0x673590e`）。观测family=3属于测试宿主网络能力，不固定到profile。

包内 `appid_linux=537404088` 只是安装包元数据，本实现未把它当线上SSO appid。冷启动观察未扫码、未替换签名或参数，结束后仅关闭此次创建的进程；它仅支持上述编码字段结论。

## 可重复验证

离线：`cargo fmt --all -- --check`、`cargo test --locked --workspace`、`cargo check --locked --workspace --all-targets --all-features`、`cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`；`npm test --prefix web -- --maxWorkers=2` 和 `npm run build --prefix web`。测试只使用合成数据。

实际Tong.sign HTTP测试需独立服务、环境变量 `TONG_TEST_SIGN_URL` 与 `TONG_ACCESS_TOKEN`：

```sh
cargo test --locked -p tong-runtime actual_tong_sign_dual_profile_http -- --ignored --nocapture
```

该测试使用Bot的实际签名客户端、合成正文，检查两个版本创建和签名、QUA、409、缺省profile、错配后序号未消费、同GUID隔离、关闭与重建。它不连接QQ，也不伪造成功登录或安全回调。

真实QQ验证使用可选示例程序：

```sh
cargo run --locked -p tong-runtime --example linux_login_probe -- \
  linux-x64-3.2.36-55173 .private/validation/55173 http://127.0.0.1:19173
```

通过环境变量提供 `TONG_ACCESS_TOKEN`。相同命令再次运行会使用该目录的保存会话恢复；旧版用另一个目录及旧profile。程序关闭消息正文日志、不开放OneBot、不调用发消息/加好友/改资料接口。二维码写到指定私有目录的 `qr.png`，由账号持有人扫码。仅在注册、认证token和在线心跳均满足后才报告通过，退出时关闭自己的连接。二维码、凭据、签名、会话均不得加入Git。

本次执行结果与未完成项见 [验证记录](linux-55173-validation.md)。
