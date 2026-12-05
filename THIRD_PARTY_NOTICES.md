# 来源与第三方声明

本仓库没有为整个项目声明 MIT、GPL 或其他统一许可证；第三方代码和依赖保留各自原声明。

## Rust 协议与外部签名适配

`crates/core`、`crates/runtime`、`crates/server`、`crates/client` 和 `crates/media-tool` 来自迁入并适配的 SnowLuma.sign Rust workspace。已有来源记录中的参考提交为 `12aec8b40d5b14852e0dd1f75c5ec807386b4e1f`，本地后续适配包括 Tong.Bot 管理接口、OneBot 和外部签名生命周期适配；本仓库内容不等同于该提交的未经修改副本。具体功能和协议参考见 [实现与来源记录](docs/tong-api-support.md)。

内置签名算法、签名服务、平台采集和 O3 正文生成器已移除。QQ 登录/传输所需加密及持久化设备格式保持兼容。

当前 crate 和二进制统一使用 `tong-*` 名称，迁入代码的来源、版权和许可声明继续保留；命名调整不改变第三方授权范围。Rust 第三方依赖由根目录 `Cargo.lock` 锁定，其许可证以各发布包声明为准。

Lagrange 曾用于此前后端和部分协议交叉核对，当前源码及构建已经移除该依赖。Rust 中涉及其协议参考的注释和证据记录保留原有归属，不代表项目仍编译或打包 Lagrange。

## SnowLuma 管理网页迁移

Copyright (C) 2026 SnowLumaDevs. 本次按用户要求迁入 SnowLuma WebUI 的主题、基础控件、登录波纹背景，并适配控制台框架。代码位于 `web/src/tong/`，完整原始许可位于 [web/licenses/SnowLuma-LICENSE.txt](web/licenses/SnowLuma-LICENSE.txt)，并随构建发布到 `/admin/licenses/`。业务数据与认证接口使用 Tong.Bot 实现。

原许可为 SnowLuma Source-Available Non-Commercial License v1.0，不是 MIT/OSI 开源许可；此次本地迁移不声称取得额外商业或公开发布授权。源文件哈希和适配范围见 [前端来源记录](docs/frontend-source.md)。

## 网页依赖与系统组件

React / React DOM、TanStack Virtual（MIT）以及 Lucide React（ISC，并保留其 MIT 衍生图标声明）通过锁定的 npm 依赖使用。完整版权和许可文本保存在 [web/public/third-party-licenses.txt](web/public/third-party-licenses.txt)，随生产静态资源提供。开发工具及间接依赖版本由 `web/package-lock.json` 固定，其各自许可保留在所安装包中。

Rust 工具链、容器基础镜像和 Linux 系统组件另受各自许可证约束。

## 私有运行数据

Tong.sign 默认作为必需的外部 HTTP 签名服务接入，适配器位于 `crates/runtime/src/remote/tong.rs`。服务端部署配置、sign token、QQ 登录态、二维码、聊天日志和实机测试产物不属于源代码交付。
