# Mac 封包与回包解析交叉验证

此工具只读取 Lagrange.Core 源码，在 Tong.Bot 的新 `.private/mac-reference-*` 目录编译副本；不读取实际账号配置，不创建真实签名上下文，不连接 QQ。`--adapter-tests` 额外运行参考仓库自己的本地 HTTP / 回环测试。使用 .NET 10 SDK，副本中的 Core/Proto 编译目标改为 net10.0，协议源码保持原样。

```powershell
python scripts/mac-reference/run.py --reference F:\备份\Lagrange.Core --dotnet .private/tools/dotnet/dotnet.exe --output .private/mac-reference-output.json --response-output .private/mac-reference-responses.json --adapter-tests
cargo test --locked -p tong-core --test mac_reference --test mac_responses
```

`Program.cs` 直接调用参考的 WtLogin、SsoPacker、ServicePacker 和 ECDH/TEA，实现以下合成输出：QR、轮询、A1、匿名安全、报告、Alive。账号固定为 12345678，ECDH 私钥全 01，设备、票据、签名均为合成值；它们不是可用于登录的凭证。参考来源 SHA 在 `docs/mac-profile-sources.json`。

已审核输出存入 `crates/core/tests/fixtures/mac-lagrange-wire.json`，Rust 测试逐层解密对照完整字段；随机 TEA 填充、OICQ random key 和 SSO trace ID 按各自语义排除，QR 时间取自参考输出。A1 的 TLV144 先解密，再比较内部字段。测试覆盖 Mac 16 位 AppClientVersion、1 字节 QR TLV version、外层账号、ECDH 公钥/共享密钥，以及安全/O3 原正文所在的 SSO 层。

`ResponseVectors.cs` 另行构造合成服务端回包，再交给参考仓库实际的 `WtLogin.Parse` 和 `TransEmpService.Parse` 执行。覆盖共享密钥解密、本次登录随机密钥解密，以及压缩/非压缩 SEC1 公钥的嵌套 ECDH 解密。QR 包含非零元数据、D1 GenInfo、扩展 TLV，并省略 Linux 时间 TLV 0x1C。参考解析器返回值带七个 TEA 零尾字节，测试显式验证该尾部；Rust 解密按自身契约移除它们，比较有效正文。

响应基准位于 `crates/core/tests/fixtures/mac-lagrange-responses.json`，`--response-output` 只导出 `response_` 字段到单独文件；`--output` 包含全部生成字段。响应数据是独立构造并经参考解析器接受的合成样本，不是 QQ 抓包。Rust 的 `mac_responses` 测试核对这些样本并验证截断、错误密钥、非法曲线点、跨尝试随机密钥、未知加密分支和缺失票据；实际 QR/A1 回环驱动也使用压缩 ECDH 响应基准。

`response_qr_tag8_plain` 是 2026-12-06 真实失败的**脱敏结构重建**：D1 字段 2/bytes/68、3/bytes/32、8/varint/1，省略 DevInfo/GenInfo。URL、签名和字段值均为合成值，不是原包脱敏后保留的真实数据。工具实际调用参考 TransEmpService.Parse 验证生成解析器的 tag8 扩展跳过行为；Rust core 和 QR/A1 回环测试分别消费该样本。

重新生成的文件含随机填充、trace ID 和时间，整体哈希会变化；不要不经审查覆盖基准文件。修改参考来源后，应先核实 profile 和字段契约，再更新来源记录与基准。通过测试证明与所记录参考构造器/解析器一致，不代表真实 QQ 接受。
# 已绑定 Mac QR 更新基准

`Program.cs` 还以相同合成设备、已知合成 UIN 调用真实 `BuildTransEmp31(null)`、`BuildTransEmp12` 和 SSO 构造器，生成 `qr_owned`、`poll_owned`、`sso_qr_owned`。Rust 对照完整解密 code2d、OICQ 头和 SSO；此基准只证明已知身份封包与参考实现一致，不等于真实 QQ 接受或异常设备验证成功。

异常设备确认基准增加 `qr_device` 与 `device_login`：实际调用 `BuildTransEmp31(challenge)` 和 `UnusualEasyLoginService`，固定合成 NT 会话密钥后比较解密结构，确认挑战 TLV 0x11 和 A1/proof 两字段。`ResponseVectors.cs` 实际运行 TransEmpService.Parse，验证 proof-only 与附带普通票据的 0x3f 确认回包；Rust 使用同一参考解析器接受的合成样本，并额外拒绝错误账号、缺失/空/超长 proof、重复 TLV 和所有截断。所有凭证均为固定合成值。

