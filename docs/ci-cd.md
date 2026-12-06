# 自动构建与发布

流水线位于 [`.github/workflows/ci.yml`](../.github/workflows/ci.yml)，使用 GitHub Actions。只配置产物构建与发布，不需要部署服务器或额外的签名服务密钥。

## 触发方式

| 事件 | 测试与构建 | 发布 |
| --- | --- | --- |
| 推送到 `master` | 前端测试/生产构建、Rust 格式/全工作区测试/全部功能编译检查、Windows/Linux release 构建、原生与容器冒烟检查 | Actions 下载包、GHCR `edge` / `sha-*` 镜像 |
| 向 `master` 提交 PR | 同上，包括 Docker 构建与启动检查 | Actions 下载包，不推送镜像、不创建 Release |
| 推送 `vMAJOR.MINOR.PATCH` 标签 | 同上 | GitHub Release、GHCR 版本镜像与 `latest` |
| 推送 `vMAJOR.MINOR.PATCH-rc.1` 等预发布标签 | 同上 | GitHub 预发布与对应版本镜像，不更新 `latest` |
| Actions → Build and release → Run workflow | 同上 | 在 master 上运行时更新 `edge`，在版本标签上运行时发布该版本；其他分支只构建 |

网页构建成功后供两个原生平台复用；所有原生测试与打包检查成功后才构建并验证容器，容器检查成功后才允许推送镜像和创建 Release。Rust 版本跟随 `rust-toolchain.toml`，Node.js 使用 24，Cargo/npm 均使用仓库锁文件。

Rust 测试使用默认生产功能；合成对端功能会主动禁用正常登录驱动，因此全部功能使用单独的 `cargo check --all-targets --all-features` 验证编译，不对启用该开关的构建运行生产登录测试。

## 下载与运行

普通提交的产物在 Actions 对应运行的 **Artifacts** 中，保留 14 天。版本标签的产物在仓库 **Releases** 中：

- `tong-bot-windows-x86_64.zip`：包含 `tong-server.exe`、`tong-media-tool.exe` 和 `web/dist/`。
- `tong-bot-linux-x86_64.tar.gz`：包含两个 Linux 可执行文件和 `web/dist/`，保留可执行权限。
- `*.sha256` 与 `SHA256SUMS`：SHA-256 校验文件。

解压后进入 `tong-bot-<平台>/` 目录，再启动服务：

```powershell
# Windows PowerShell
.\tong-server.exe
```

```sh
# Linux x86_64，glibc >= 2.36（如 Debian 12+、Ubuntu 24.04+）
./tong-server
```

打开 `http://127.0.0.1:8080/admin/`，创建管理员并配置外部 Tong.sign 服务。程序以当前目录作为数据根目录，保留 `.private/` 即可保留账号与配置。换工作目录启动时，显式传入 `--data-dir` 和 `--ui-dir` 的绝对路径。

Windows 使用 MSVC 构建并静态链接 C 运行库。Linux job 在 Ubuntu 24.04 runner 上使用 Debian Bookworm Rust 容器构建，以兼容 glibc 2.36；运行时需要系统 CA 证书包。`tong-media-tool` 随包提供；需要音视频转换时，另行将 `ffmpeg` / `ffprobe` 安装到 PATH。Docker 镜像已安装这些工具。

## Docker 镜像

镜像支持 `linux/amd64`，地址为 `ghcr.io/tong068/tong.bot`。镜像名称会自动跟随仓库名称并转为小写，fork 后无需修改工作流。

| 标签 | 含义 |
| --- | --- |
| `edge` | master 最近一次成功流水线 |
| `sha-<短提交号>` | 对应源码提交 |
| `v0.1.0` / `0.1.0` | 对应版本标签 |
| `0.1` | 最近一次发布的 0.1 正式版本 |
| `latest` | 最近一次发布的正式版本 |
| `v0.2.0-rc.1` / `0.2.0-rc.1` | 预发布版本 |

首次正式发布前可使用 `edge`：

```sh
docker run -d --name tong-bot --restart unless-stopped \
  -p 127.0.0.1:8080:8080 \
  -p 127.0.0.1:3001:3001 -p 127.0.0.1:3002:3002 \
  --mount type=volume,src=tong-bot-data,dst=/data \
  --read-only --tmpfs /tmp:size=32m,mode=1777 \
  --cap-drop ALL --security-opt no-new-privileges:true \
  ghcr.io/tong068/tong.bot:edge
```

也可以继续使用根目录 `compose.yaml` 从源码构建。数据卷与网页配置方式见[部署指南](deployment.md)。

## 创建版本

在 master 上完成变更后推送版本标签，例如：

```sh
git tag v0.1.0
git push origin v0.1.0
```

正式版本使用 `v主版本.次版本.修订版本`，预发布追加 `-rc.1` / `-beta.1` 等后缀。发布前同步 `Cargo.toml` 中的 workspace 版本及 `Cargo.lock`，使程序 `--version` 与发布标签一致。只更新远端标签不会自动更改源码中的版本号。

发布阶段会先校验两个包的 SHA-256，再通过 GitHub CLI 创建 Release 并生成说明。重跑同一版本时会更新已有 Release 的同名附件。流水线不会修改远端服务器上的运行实例。

## 权限与检查

无需创建额外 Secrets：工作流使用 GitHub 提供的 `GITHUB_TOKEN`，默认只有源码读取权限；Docker job 增加 `packages: write`，Release job 增加 `contents: write`。仓库需启用 Actions，并允许这两个 job 申请写权限。首次发布的 GHCR Package 若需要匿名拉取，在 Package 设置中将可见性设为 Public；私有镜像拉取需要先登录 GHCR。

原生冒烟检查会先解压最终发布包，再复用 `scripts/linux-smoke.py`，用临时数据和本地签名桩验证管理认证、Origin/CSRF、网页资源和 API；Linux 同时检查私有文件权限。容器检查使用临时卷验证非 root、只读文件系统、健康检查和静态资源。测试不会登录真实 QQ，也不需要真实凭据。

本地复现打包（先完成网页和两个二进制的 release 构建）：

```sh
python scripts/package-release.py --platform linux-x86_64 --binary-dir target/release
python scripts/linux-smoke.py artifacts/release/tong-bot-linux-x86_64 artifacts/release/tong-bot-linux-x86_64/web/dist
```

Windows 将平台参数改为 `windows-x86_64`。输出默认位于 `artifacts/release/`；脚本要求对应暂存目录尚不存在，重复打包时可用 `--output-dir` 指定新目录。
