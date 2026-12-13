# 来源与第三方声明

本仓库没有为整个项目声明 MIT、GPL 或其他统一许可证；第三方代码和依赖保留各自原声明。

## Rust 协议与外部签名适配

`crates/core`、`crates/runtime`、`crates/server`、`crates/client` 和 `crates/media-tool` 来自迁入并适配的 SnowLuma.sign Rust workspace。已有来源记录中的参考提交为 `12aec8b40d5b14852e0dd1f75c5ec807386b4e1f`，本地后续适配包括 Tong.Bot 管理接口、OneBot 和外部签名生命周期适配；本仓库内容不等同于该提交的未经修改副本。具体功能和协议参考见 [实现与来源记录](docs/tong-api-support.md)。

内置签名算法、签名服务、平台采集和 SDK 令牌请求生成器已移除。QQ 登录和传输保留所需加密及持久化设备格式。密码登录短信验证的临时通道封装参考 SnowLuma.sign 的 `security.rs` 和 `signing_lifecycle.rs`，仅处理当前验证请求。设备签名仍由外部 Tong.sign 提供。

当前 crate 和二进制统一使用 `tong-*` 名称，迁入代码的来源、版权和许可声明继续保留；命名调整不改变第三方授权范围。Rust 第三方依赖由根目录 `Cargo.lock` 锁定，其许可证以各发布包声明为准。

Lagrange 曾用于此前后端和部分协议交叉核对，当前源码及构建已经移除该依赖。Rust 中涉及其协议参考的注释和证据记录保留原有归属，不代表项目仍编译或打包 Lagrange。

## SnowLuma 管理网页迁移

Copyright (C) 2026 SnowLumaDevs. 本次按用户要求迁入 SnowLuma WebUI 的主题、基础控件、登录波纹背景，并适配控制台框架。代码位于 `web/src/tong/`，完整原始许可位于 [web/licenses/SnowLuma-LICENSE.txt](web/licenses/SnowLuma-LICENSE.txt)，并随构建发布到 `/admin/licenses/`。业务数据与认证接口使用 Tong.Bot 实现。

原许可为 SnowLuma Source-Available Non-Commercial License v1.0，不是 MIT/OSI 开源许可；此次本地迁移不声称取得额外商业或公开发布授权。源文件哈希和适配范围见 [前端来源记录](docs/frontend-source.md)。

## 网页依赖与系统组件

React / React DOM、TanStack Virtual（MIT）、Lucide React（ISC，并保留其 MIT 衍生图标声明）及 qrcode.react（ISC，内含 Project Nayuki 的 MIT 二维码生成库）通过锁定的 npm 依赖使用。完整版权和许可文本保存在 [web/public/third-party-licenses.txt](web/public/third-party-licenses.txt)，随生产静态资源提供。开发工具及间接依赖版本由 `web/package-lock.json` 固定，其各自许可保留在所安装包中。

Rust 工具链、容器基础镜像和 Linux 系统组件另受各自许可证约束。

## 私有运行数据

Tong.sign 默认作为必需的外部 HTTP 签名服务接入，适配器位于 `crates/runtime/src/remote/tong.rs`。服务端部署配置、sign token、QQ 登录态、二维码、聊天日志和实机测试产物不属于源代码交付。

## Mac 协议参考（2026-12-06）

Mac 固定 profile、命令集合与签名封套校验参考本地 Lagrange.Core 的 Tong Mac 适配；QQ 编码由本仓库 Rust 实现，未新增 Lagrange 运行依赖或复制其客户端程序集。Mac HTTP owner 根据 Tong.sign 当前路由/DTO/实现与文档独立编写。读取时的逐文件哈希及参考仓库 HEAD 见 [Mac 来源记录](docs/mac-profile-sources.json)；HEAD 不替代工作区文件哈希。命令名是协议数据，短/长签名校验仅验证结构，不实现签名算法或绕过安全认证。本说明不重新授予上游或官方客户端资产的权利。

可选的 `scripts/mac-reference` 在私有临时目录编译用户提供的 Lagrange.Core 副本，运行其构造器和合成测试；不进入 Tong.Bot 生产构建或分发。提交的 wire fixture 为合成输入生成的协议字节，包含可公开复现的测试密钥，不是实际账号材料。另只读比较了 LuckyLilliaBot 的协议插件，因其本机 Mac profile 版本不同，没有复用其版本常量。
