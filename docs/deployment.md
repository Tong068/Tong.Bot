# Linux x64 与 Docker

生产网页由 ASP.NET Core 提供；部署时不启动 Vite 或前端 Node 服务。构建需要联网获取 NuGet/NPM 依赖，运行仅需要 ASP.NET Core 10 与独立 Tong.sign。

## Docker Compose

将 `.env.example` 复制为私有 `.env`，填写独立管理员、sign 和 OneBot 凭据；不要提交。首次管理员密码至少 12 个字符，OneBot token 至少 16 字符。先部署支持目标 profile 的 Tong.sign，客户端 sign URL 以 `/api/` 结尾。

```sh
chmod 600 .env
docker compose build
docker compose up -d
```

Compose 仅绑定宿主 loopback。远程访问使用自有 HTTPS 反向代理，将 `TONG_BOT_ADMIN_ORIGIN` 设置为完整公网 Origin，不带路径和末尾斜杠。代理支持 WebSocket 升级及 SSE 禁缓存；不要记录 Cookie、Authorization、查询 access_token 或请求正文。不信任未经明确配置的转发头。

OneBot 新连接在网页配置，无需设置全局 `TONG_BOT_ONEBOT_TOKEN`。Compose 另预映射 3001/3002；容器内新增监听节点应使用 `0.0.0.0` 及对应端口。其他端口须显式增加宿主映射，反向 WS / HTTP 上报不需要入站映射。详见 [网页配置说明](onebot-web-config.md)。

镜像以非 root .NET app 用户运行，只读根文件系统；实例、管理员哈希在 `/data` 持久卷。确保卷归属于容器 app 用户（.NET 镜像 `APP_UID`），必要时由管理员在首次启动前设定卷权限。不要将真实参考项目配置、账号或 session 挂进容器。

Dockerfile 使用已核对存在的 `sdk:10.0-noble` 和 `aspnet:10.0-noble`，预建归属 app 用户的 0700 `/data`，让新命名卷继承可写权限；既有卷仍由管理员确认归属。.NET 10 的 Linux 基础发行版标签见 [官方选择指南](https://github.com/dotnet/dotnet-docker/blob/main/samples/selecting-tags.md)。本机没有 Docker 引擎，镜像构建/Compose 运行尚未实测。

## 直接发布

```sh
npm ci --prefix web --ignore-scripts
npm run build --prefix web
dotnet publish src/Tong.Bot/Tong.Bot.csproj -c Release -r linux-x64 --self-contained false -p:IsAotCompatible=false -o artifacts/linux-x64
```

在发布目录设置私有环境后运行 `dotnet Tong.Bot.dll`。默认管理 Origin 为 `http://127.0.0.1:8080`，监听由 `ASPNETCORE_URLS` 控制。默认数据目录是当前工作目录下的 `data`；生产建议设置 `TONG_BOT_DATA` 为专用绝对目录。

也可将 `--self-contained false` 改为 `--self-contained true`，在 Linux 运行 `./Tong.Bot`；这种包自带 .NET 运行时，仍要求系统的 glibc、OpenSSL、ICU 等原生依赖。本次已生成 `artifacts/linux-x64` 自包含包并在 Debian WSL 启动，验证静态网页、鉴权和 0700/0600 权限。WSL 的缺失 ICU 通过校验 SHA-256 的 Debian 包在忽略的私有目录隔离提供，没有改动参考仓库。

Linux 启动检查：`sh scripts/linux-startup-check.sh artifacts/linux-x64`。有 Python 3 的 Linux 主机还可运行 `python3 scripts/linux-smoke.py artifacts/linux-x64` 做两独立进程的 HTTP 迁移检查；本次 WSL 缺 Python，完整跨目录 HTTP 检查实际在 Windows 的两独立部署执行。

## 配置与备份

| 环境变量 | 用途 |
| --- | --- |
| `TONG_BOT_DATA` | 私有实例与管理员目录 |
| `TONG_BOT_ADMIN_USERNAME` / `TONG_BOT_ADMIN_PASSWORD` | 仅首次初始化，随后可从启动环境移除 |
| `TONG_BOT_ADMIN_ORIGIN` | CSRF 精确 Origin；非 loopback 必须 HTTPS |
| `TONG_BOT_SIGN_URL` | sign API 根地址 |
| `TONG_BOT_SIGN_TOKEN` 或 `TONG_BOT_SIGN_TOKEN_FILE` | 固定 sign Bearer，仅后端读取 |
| `TONG_BOT_ONEBOT_TOKEN` | 独立 OneBot 接口 token |
| `TONG_BOT_ONEBOT_INSTANCE` | 根 OneBot 节点绑定账号实例 ID |
| `TONG_BOT_REVERSE_WS_URL` | 可选反向 WebSocket 节点 |
| `TONG_BOT_HTTP_EVENT_URL` / `TONG_BOT_HTTP_EVENT_SECRET` | 可选事件上报及 HMAC secret |

备份前停止客户端实例/进程，备份私有数据目录，使用操作系统加密备份工具。目录中的 QQ 票据是敏感材料，Unix 目录 0700、文件 0600；Windows 使用当前运行用户 ACL。管理会话不备份。跨机器迁移优先使用管理台的密码加密导出/预览/导入，保留设备身份；不要编辑 JSON 拼接账号。

Mac sign 侧设备 GUID 和安全缓存属于 sign 服务，其备份遵循 Tong.sign 自身说明；客户端导出不含 sign 安全 token。更换 sign 部署前必须确认设备存储兼容，不能声称只导入客户端票据就能迁走 sign 安全身份。

QQ 日志默认仅保留有限内存窗口，不无限归档。服务诊断写标准错误，只含固定码、异常类型和关联编号；进程管理工具如需保留，应配置大小与期限轮转。
