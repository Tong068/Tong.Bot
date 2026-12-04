# Lagrange 来源与许可证核对

来源只读工作树：`F:\备份\Lagrange.Core`，提交 `b3e4d2152fdeb1add9bc07e61baaccbad6dcb3b3`。复制时的分支、时间、所有 dirty 文件 SHA-256、457 个实际源文件路径及复制前 SHA-256 保存在 [lagrange-provenance.json](lagrange-provenance.json)。该清单保留当前工作树的 Mac adapter/O3 未提交修复，绝非仅复制 HEAD。

只选取 `Lagrange.Core`、`Lagrange.Proto`、`Lagrange.Core.Generator`、`Lagrange.Proto.Generator` 四目录中的明确 `.cs/.csproj/.tt` 与许可证文件；不复制 `.git`、bin/obj、配置、账号、私有目录或 Milky 应用。runtime-selfcheck 是 Tong.Bot 新增的离线验证项目，不来自参考树。构建生成物仅为本地编译结果。

## 许可证事实与缺口

核对日期 2026-12-04。参考树根目录没有 LICENSE/COPYING，`git ls-files '*LICENSE*' '*COPYING*'` 也没有结果。保留的 Proto 与 Proto.Generator csproj 明确含 `PackageLicenseExpression=GPL-3.0-or-later`；Core 与 Core.Generator csproj 未声明对应表达式，不能据此臆测整个当前工作树统一许可证。

同时核对当前上游 [Lagrange.Core 根目录](https://github.com/LagrangeDev/Lagrange.Core) 和 [归档 LagrangeV2](https://github.com/LagrangeDev/LagrangeV2)：GitHub contents API 成功返回根清单，其中均无 LICENSE/COPYING；两个 `/license` API 均返回 404。本地 origin `Tong068/Lagrange.Core` 的 `/license` API 同样 404。API 404 只记录未找到许可文件，不将其他分支、文档仓库、旧版本或类似项目许可证套到当前 Core。

为保留明确 GPL 声明对应文本，附 [GNU GPL v3 正文](../third_party/Lagrange/licenses/GPL-3.0.txt)，取得自 [GNU 官方文本](https://www.gnu.org/licenses/gpl-3.0.txt)，SHA-256 `3972dc9744f6499f0f9b2dbf76696f2ae7ad8af9b23dde66d6af86c9dfb36986`。这是标准许可全文，并非伪称在上游根目录发现的文件；`or-later` 仍以原 csproj 表达式为准。已保留复制文件中的原有归属/声明。Core/Core.Generator 当前工作树的整体授权范围仍未由本次公开文件核实，应在对外再分发前向权利人确认。

## Tong.Bot 本地补丁

JSON 另记 vendored 当前哈希和与 source 不同的路径，便于区分参考 dirty 修复与本项目补丁。主要补丁为：

- provider context 创建回调、只读 context/Unknown 状态；Linux API URL 规范化、唯一安全/O3 pump、HTTP 504 原键对账及不重放。
- Linux O3 精确回包长度、迟到隔离、生命周期/report 串行、无序列复用；Mac 保留当前工作树的 O3 reserve 解码与 GUID 绑定。
- BotContext 连接状态/代次与停止排空接口，事件请求/服务端处理及迟到回调排空；事件委托缓存改为实例所有，避免已停止 runtime 被静态缓存保留。
- 独立 DeviceModel → InfoSync.DevType；Mac 固定型号与用户设备名分离；普通 FaceEntity 构建。
- 固定字段传输诊断、心跳单在途及连接代次隔离；runtime 的三次重连预算覆盖恢复阶段临时传输失败，不重放 Unknown 业务请求。

## 本轮验证与代码冻结

2026-12-04 主代理报告 Mac 受控断线复测通过：12:14:11 UTC 强制关闭本进程 QQ TCP，首次恢复出现 `QQ_SOCKET_RECEIVE_FAILED`（连接代次 1=1，身份和账号匹配），随后以 `TONG_MAC_CONNECTION_REQUIRED` 进入重试；第二次退避后 12:14:27 UTC 免扫码恢复，connected/online/tokenReady/signHealthy 全 true。首次恢复失败为可恢复的传输暂态，并非身份不匹配；底层接收失败诱因未定位。此前同 sign 跨独立发布/数据目录迁移、免扫码恢复也由主代理实机确认。上述 live 操作不由本 runtime 代理执行。

沿用重连诊断版本已完成的独立签名验证 58 项 + 8/8、runtime 自检 17 项，构建 0 warning / 0 error。本轮只更新这两份文档及 JSON 记录，不修改源码、不重构建、不重跑测试。JSON 的 `validation` 记录证据来源与边界，`source_freeze` 记录当前 runtime、四项目及自检源码映射指纹；原 commit、dirty 哈希和复制前 source_sha256 保持不变。

没有修改参考目录，没有创建分支/worktree，没有提交。
