# 来源与第三方声明

本仓库为本地开发和验收交付，未推送或发布。没有为整个项目声明 MIT、GPL 或其他统一许可证；第三方代码保留各自原声明。公开再分发前仍需补齐下述许可缺口。

## Lagrange 独立协议实现

`third_party/Lagrange` 选取本地 `F:\备份\Lagrange.Core` 的四个协议/生成器项目，来源提交 `b3e4d2152fdeb1add9bc07e61baaccbad6dcb3b3` 加来源工作树已有未提交补丁，再施加本项目的设备、生命周期、安全关联及回收修复。

- 项目归属：[LagrangeDev/Lagrange.Core](https://github.com/LagrangeDev/Lagrange.Core)，本地 fork 为 [Tong068/Lagrange.Core](https://github.com/Tong068/Lagrange.Core)。不暗示上游认可本客户端。
- `Lagrange.Proto` 与 `Lagrange.Proto.Generator` 的原 csproj 声明 `GPL-3.0-or-later`，保留声明并附 [GNU GPL v3 正文](third_party/Lagrange/licenses/GPL-3.0.txt)。
- 当前来源根目录无 LICENSE/COPYING；Core、Core.Generator 和改编适配器测试未找到独立完整许可声明。不能将旧版本或 Proto 包的许可自动套用于当前整个树；其再分发授权仍未确认。
- [逐文件来源与目标哈希](docs/lagrange-provenance.json)、[本地补丁和许可依据](docs/lagrange-provenance.md)、[测试来源检查](docs/sign-validation.md) 记录具体范围，不复制参考配置或运行数据。

## SnowLuma 功能参考

SnowLumaDevs 的 SnowLuma 为 Source-Available Non-Commercial License v1.0，含另建项目、商业使用及公开修改版限制。用户确认改为只参考功能、独立实现后，本仓库没有迁入其源码、样式、图片、字体、品牌资源、原生组件或 Hook 后端。

参考提交 `9d95a1dd5134b3b450ef61edcde47c3042c43ef2`；许可及指定文件哈希、功能映射、原创边界见 [前端来源记录](docs/frontend-source.md)。没有宣称已取得 SnowLuma 代码迁移授权。

## 网页依赖

React / React DOM、TanStack Virtual（MIT）以及 Lucide React（ISC，并保留其 MIT 衍生图标声明）通过锁定的 npm 依赖使用。完整版权和许可文本保存在 [web/public/third-party-licenses.txt](web/public/third-party-licenses.txt)，随生产静态资源提供。开发工具及间接依赖版本由 `web/package-lock.json` 固定，其各自许可保留在所安装包中。

Microsoft .NET、ASP.NET Core 和 Roslyn 由其官方发布渠道提供；对应包、SDK、运行时保留各自许可。容器基础镜像及 Linux 系统组件另受各自许可证约束。

## Tong.sign

Tong.sign 作为外部 HTTP 签名服务接入，本仓库没有复制其服务端、QQ 原生组件、运行配置或服务端安全状态。客户端中的适配器来源另在 Lagrange 清单中逐文件记录。sign token、QQ 登录态、二维码、聊天日志和实机测试产物均不属于源代码交付。
