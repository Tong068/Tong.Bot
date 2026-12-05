# 验证记录

日期：2026-12-05（Asia/Shanghai）。当前后端为仓库根目录的 Rust Cargo workspace。当前签名模式为外部 API。本文下方“目录整理阶段”保留删除内置 sign 前的历史验证；早期其他后端的构建和在线验收不能作为当前 Rust 版本的验收证据。

## 当前：WebUI 初始化、等待反馈与弹窗修复（2026-12-05）

在既有 `master` 上实施，保留工作区已有的 Rust 迁移及前端改动。初始化合并管理员与签名表单，`POST /admin/api/setup` 直接签发会话；允许跳过签名，保存失败只重试签名，网络结果不确定时先读取会话。PBKDF2 改用 `ring`，保留 SHA-256、600,000 轮及旧凭据格式；验证期间释放凭据锁，签发会话前再次确认凭据。签名健康检查采用 15 秒共享缓存、并发合并及配置版本隔离，页面先返回“检测中”。

- `npm test --prefix web -- --reporter=dot`：8 个文件、77 项通过。覆盖一次提交无需登录、重复点击、签名失败重试、主动跳过、丢失响应恢复、并发初始化、字符/字节校验、测试取消和迟到结果、静态配置不轮询、超时与中文错误提示。
- `npm run build --prefix web`：TypeScript 和生产构建通过。登录背景为静态装饰，移除强制 Motion 分块；入口 JS 406.32 kB（gzip 129.33 kB），调试页按需加载。
- `cargo test --locked -p tong-server --quiet`：172 项通过、0 失败，1 项既有实机探针忽略。包含 3 项初始化/签名 HTTP 集成测试；验证旧凭据算法向量、并发初始化、Cookie/CSRF、改密会话撤销、密钥不回显及重启恢复。
- 签名 fixture 验证：阻塞探测期间面板读取正常；密钥错误明确返回 `SIGNING_UNAUTHORIZED`；测试及健康检查在 10 秒上限内结束；新鲜缓存不重复调用，15 秒后合并刷新；更换配置后旧探测不能覆盖新状态。
- `cargo build --locked --release -p tong-server`、修改的 Rust 文件 `rustfmt --check`、`git diff --check`：通过。
- `web/tests/browser-smoke.cjs`：release 后端、临时数据目录和本地合成签名服务通过。完整初始化只请求一次 setup、不请求 login；签名测试/保存、离线建号、六个页面、主题、密钥不回显、刷新、退出及再次登录正常。设置 `TONG_TEST_SKIP_SIGN=1` 的第二轮也通过，覆盖主动跳过后刷新、重登直达面板及补充签名配置。
- `web/tests/browser-layout.cjs`：58 个弹窗检查通过，页面错误 0。覆盖 1440×1000、768×900、390×844、320×568、390×400，普通弹窗中心坐标、视口边界、内部溢出、Tab/Esc/焦点恢复、侧栏悬停不移动正文；六个页面的空数据、读取失败、长名称和地址，以及浅/深主题。普通弹窗使用显式 `margin:auto`，抽屉独立贴边；修复长地址撑宽概览网格。

本机隔离 HTTP 单次测量（毫秒，非统计基准）：

| 操作 | 优化前 debug | 优化后 debug | 优化后 release |
| --- | ---: | ---: | ---: |
| 创建管理员并返回 | 6690 | 1733.9 | 106.6 |
| 管理员登录 | 7414 | 1479.6 | 108.2 |
| 保存签名配置 | 未测量 | 7.9 | 5.5 |
| 测试签名连接（本地 fixture） | 未测量 | 28.3 | 3.2 |
| 读取签名健康状态 | 未测量 | 1.9 | 1.1 |

优化前 setup 只创建管理员，优化后还返回会话，首次设置不再重复执行登录验证。外部真实签名服务耗时不计作前端性能；未采集优化前 release，不能用 debug/release 跨模式比较改进比例。

结果位于忽略的 `artifacts/webui/performance.json`、`artifacts/webui/result.json`、`artifacts/webui/skip-sign/result.json` 和 `artifacts/webui-layout/result.json`，同目录保存截图。浏览器使用本机 Edge 与模拟视口；未连接真实 QQ、未做实体手机验收或生产部署。

复跑浏览器：先构建前后端，设置 `PLAYWRIGHT_MODULE` 为 Playwright 模块路径；`TONG_TEST_BINARY` 可指定 release 可执行文件，未设置时使用 debug。执行 `node web/tests/browser-smoke.cjs` 和 `node web/tests/browser-layout.cjs`；设置 `TONG_TEST_SKIP_SIGN=1` 可复跑跳过签名路径。

## Tong.sign 单次签名与任务拉取（2026-12-05）

依据 Tong.sign `docs/sign-request.md`，只读核对 `src/dto.rs`、`src/state.rs`、路由及 Linux 核心生命周期；未修改 Tong.sign。正常签名只调用 `/api/sign/request`，安全/O3 使用 `actions next`，删除上下文 GET、两步 bind 和旧 sec-sign 调用。服务端当前的任务内嵌 `signature` 仍为 `sec_sign/sec_token/sec_extra`，与单次签名的 `sign/token/extra` 分别验证。

严格 fixture 位于 `crates/runtime/tests/support/tong.rs`，只接受明确路由、动作和字段集合；认证、JSON Content-Type、幂等键及禁用 headers 均断言。未知路由、旧调用或不合法顺序直接失败；同键对账要求原始正文逐字节一致。回环 QQ peer 使用合成密文和正文，验证实际 TCP 写出、匹配与收尾，但不证明 QQ 服务端接受。

覆盖范围：QR 获取/轮询/A1、KeyExchange/EasyLogin、SDK 初始化、安全优先于 O3、首次建链与 SecureAccess 刷新、匿名报告、空闲退避、普通签名 callback:null、登录 callback 全部绑定字段、独立代次与重连、跨 socket 回调拒绝、HTTP 已执行但响应丢失、取消中的签名/创建/初始化、同键回执不重复发送、写出后超时/取消、O3 unknown 终态、安全错误真实 SSO code、额度耗尽与 close。对账耗尽测试验证最多三次传输及同设备禁止新建；签名与 QQ 发送的未知状态分开保留。

- `cargo check --locked -p tong-server -p tong-client --all-targets`：通过。
- `cargo test --locked -p tong-runtime -p tong-server -p tong-client`（最终运行加 `--quiet` 仅压缩输出）：231 项通过，0 失败，1 项真实 QQ 探针忽略；runtime 61 项、server 170 项，client 编译及测试目标通过。
- `cargo test --locked -p tong-core`：59 项通过，0 失败；包含新冷连接任务封包、QR/A1 解码及 EasyLogin 密码学合成测试。
- 修改的 Rust 文件逐文件 `rustfmt --check`、`git diff --check` 和修改的 Python 脚本语法检查通过。
- 管理设置、辅助客户端和只读探针复查：继续使用能力接口，无被删除的实例/上下文查询；主服务禁止本地签名的检查补充 `/api/sign/request`。

前端源码本次未修改；网页配置的 HTTP 集成回归包含首次创建管理员、签名测试不落盘、保存/密钥不回显与重启恢复。本次没有运行真实 QQ 登录、收发消息、生产部署或 Docker；验证码/短信/Mac、宿主新增 UI 报告和超时后的迟到回包恢复未扩展。内存对账记录不跨进程恢复。

## 历史：仅保留 Tong.sign

2026-12-05：删除旧 `/v1` 签名传输、运行时分支及网页协议选择；账号登录、辅助客户端和只读探针统一使用 Tong.sign。签名页面仅填写地址与密钥，继续使用原生必填/长度校验及显式测试与保存。

- `cargo test --locked -p tong-runtime -p tong-server -p tong-client`：212 项通过（runtime 42、server 170），1 项授权实机探针默认忽略，0 失败。包含 Tong.sign QR/A1、EasyLogin、账号 SDK、安全回调、O3 与取消契约。
- `cargo check --locked -p tong-server -p tong-client --all-targets`：通过，覆盖辅助客户端最终配置文件调整。
- 新增配置升级回归：已有 Tong.sign 标记和无标记配置均保留；新配置不序列化 protocol；旧签名配置停用且不复用旧密钥；旧协议保存和测试请求均拒绝。
- `npm test --prefix web`：69 项通过；`npm run build --prefix web`：TypeScript 和生产构建通过。
- `node web/tests/browser-smoke.cjs`：Edge 实测通过；签名 fixture 只接受 Tong.sign 能力路径及响应格式，网页已无协议选择。首次设置、登录、签名测试/保存、重载、各页面及手机布局均通过，页面错误 0。截图位于忽略的 `artifacts/webui/`。
- 修改的 Rust 文件逐文件 rustfmt 检查、PowerShell/Python/Node 脚本语法和 `git diff --check` 均通过。

已保存的旧签名 `sign.json` 保留原文件但不加载，管理员需通过网页保存 Tong.sign 地址与密钥。辅助客户端旧 `connection.json` 不再加载，改用 `tong-connection.json`。生产运行时不存在旧签名调用或降级分支。本轮未连接真实 QQ 或部署生产服务。

## WebUI 迁移与首次设置（此前阶段）

2026-12-05：迁入并适配 SnowLuma WebUI 主题、基础控件和控制台框架；新增网页初始化管理员、修改密码、签名配置持久化及测试连接。无管理员/签名环境变量时可直接启动管理台，未配置签名时 `/readyz` 返回 503。

- `npm run build --prefix web`：TypeScript 和 Vite 生产构建通过，调试与动效独立分块。
- `npm test --prefix web`：8 个文件、69 项测试通过。
- `cargo test --locked -p tong-core -p tong-runtime -p tong-server`：core/runtime、server 单元及 account_transfer/http/onebot 目标通过；在旧 roles 启动断言处中止。该断言已按零配置启动契约更新，随后单独补跑 roles（3 项）、setup（1 项）、tong_sign（2 项）及三个 crate 的 doc-tests 全部通过。既有授权实机探针仍忽略。
- `setup.rs` 使用真实隔离 HTTP 验证并发初始化只允许一次、弱密码拒绝、Origin/CSRF、未认证访问拒绝、签名测试不落盘、密钥不回显、版本冲突、换地址不复用密钥、重启恢复以及改密撤销会话。
- `roles.rs` 启动实际服务进程，验证未设置和空字符串旧配置都可进入首次设置；无签名配置 readiness 返回 503。
- `web/tests/browser-smoke.cjs` 使用本机 Edge 无头浏览器、随机临时数据目录及合成签名能力服务，验证首次创建/登录、签名测试与保存、离线建号、六个页面、深色模式、390px 手机布局、移动导航和退出。截图和结果保存在忽略的 `artifacts/webui/`；不连接真实 QQ。
- PowerShell 启动脚本语法检查通过；SnowLuma 原许可与新增运行时依赖声明随静态构建提供。

浏览器脚本需要安装 Playwright；可设置 `PLAYWRIGHT_MODULE` 指向已有模块，`PLAYWRIGHT_CHANNEL` 默认为 `msedge`，后端默认 `target/debug/tong-server`。构建好前后端后执行 `node web/tests/browser-smoke.cjs`。

本轮未执行真实 QQ 扫码/收发消息、Docker 构建或生产部署。以下保留此前阶段记录。

## 历史：仅外部签名 API

删除了本地签名服务、算法、状态机、平台采集和 O3 正文生成器；主入口必需外部地址和凭据，默认 `tong-v1`。外部 API 失败没有本地回退。

| 检查 | 结果 |
| --- | --- |
| Rust core/runtime/server/client | 各测试目标合计 266 项通过、1 项实机探针忽略；包含 QQ 登录/传输、账号/迁移、OneBot、外部 API 契约和配置拒绝 |
| 签名服务移除 | 本地 `/v1/contexts*` 与 `/api/sign/*` 全方法 404；缺少/非法配置在创建数据目录前失败；远端断开时 `/readyz` 返回 503 |
| Tong.sign 能力适配 | 真实 `profiles` 契约、完整生命周期检查、协议路径和设备模板回归通过 |
| 发布构建 | `cargo build --locked --release -p tong-server` 通过 |
| 发布版隔离 HTTP | 两个 Rust 进程连接独立合成 HTTP 能力 API，实例创建/编辑、共享 OneBot 调试、管理认证、Origin/CSRF、catalog、静态 JS、已移除路由均通过；无 Windows CRUD 跳过，测试子进程已退出 |
| 文档与脚本 | Rust doc-tests、PowerShell/Python/shell 语法、目标 Rust 文件格式和 diff 检查通过 |

全套测试首次在旧测试错误响应断言处停止；修正测试以符合既有管理 API 后，补跑 HTTP/OneBot/roles/Tong.sign 剩余测试目标全部通过。汇总仅计入每个成功目标一次。日志位于忽略的 `.private/external-sign-tests.log`、`external-sign-api-tests.log`、`external-sign-build.log`、`external-sign-smoke.log`、`external-sign-doc-tests.log`。

发布版测试使用 `scripts/sign-api-fixture.py`，只返回合成能力数据，POST 签名请求明确拒绝。它不属于生产签名实现。可在 Windows/Linux 运行：

```powershell
python scripts/linux-smoke.py target/release web/dist
```

本轮没有真实 QQ 登录/消息、生产部署或 O3 完整契约验收。固定健康报告策略在外部 Tong.sign 中；当时 Bot 的登录前 pump、unknown/错误回执存在缺口；现行实现详见 [协议说明](protocol.md#o3-生成与转发边界)。前端代码本轮未变，沿用下方前一阶段构建产物；Docker 和可选音频工具限制仍见历史记录。

## 目录整理阶段（删除内置 sign 前）

- 后端源码统一到 `crates/`；`Cargo.toml`、`Cargo.lock` 和 `rust-toolchain.toml` 位于仓库根目录。
- 默认 Cargo 成员为 `tong-server`，构建输出位于 `target/`；React 前端继续使用 `web/dist/`。
- 启动脚本和 Docker 使用根目录 workspace；Docker 编译上下文包含 `docs/onebot-actions.json` 与 `docs/onebot-local-extensions.json`。
- 修复内嵌签名服务随机端口注册：客户端连接监听器实际分配的地址，避免使用端口 `0`；隔离 HTTP 检查加入签名服务健康断言。
- 隔离启动脚本正确移除并恢复环境变量、等待进程健康后返回；HTTP 检查正确处理 HEAD 空响应，并单独记录 Windows 原生 profile 限制。

## 目录整理阶段检查（历史）

| 检查 | 结果 |
| --- | --- |
| Rust core/runtime/server/client | `cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client`：303 项通过，0 失败，1 项授权实机探针默认忽略 |
| Rust Release 构建 | `cargo build --locked --release -p tong-server` 及默认 `cargo build --locked --release` 均通过 |
| 前端测试 | `npm test --prefix web`：7 个文件、63 项通过 |
| 前端构建 | `npm run build --prefix web`：TypeScript 与 Vite 生产构建通过 |
| workspace 元数据 | 根路径、5 个 crate、默认服务成员及 `target/` 输出目录正确 |
| 隔离 Windows 发布进程 | 两实例启动、健康、生产 JS 静态资源、管理登录/登出、内嵌签名连通性、Origin/CSRF、catalog、旧 `/api` 全方法 404 均通过；测试进程已停止 |
| 脚本与改动检查 | PowerShell/Python 语法、Linux 启动脚本 shell 语法、服务入口 rustfmt、`git diff --check` 通过 |
| 可选音频工具 | `cargo test --workspace --locked` 在 `silk-codec` 的 bindgen 阶段因本机缺少 `libclang` 失败；默认服务不依赖该工具，主后端测试与构建单独运行 |
| Docker | 本机无 Docker CLI，未执行镜像构建或 Compose 启动 |

主后端测试使用合成协议数据、临时账号目录和回环 HTTP/SSO；本轮不执行真实 QQ 登录、消息或上线部署。各业务能力此前的实机/合成证据继续见 [OneBot 记录](ONEBOT11.md) 和 [支持矩阵](tong-api-support.md)。

历史版本 Windows 发布进程使用内嵌 signer 时，创建 Linux QQ 账号返回 `503 SIGN_PROFILE_UNAVAILABLE`，因为该宿主没有 Linux 设备模板来源。检查脚本在 Windows 上验证这一精确拒绝并标记账号 CRUD/调试分发为跳过，不将其计为成功；Linux 检查仍要求创建成功。相关业务行为在 Rust 合成集成测试中覆盖。HTTP 签名连通性不等同于当前宿主可提供完整 QQ 登录签名生命周期。

## 复现命令

在仓库根目录运行：

```powershell
cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client
cargo build --locked --release -p tong-server
npm test --prefix web
npm run build --prefix web
```

可选 `tong-media-tool` 使用 `silk-codec` 原生构建，需要 C 编译环境和 libclang；安装相应工具并设置 `LIBCLANG_PATH` 后可运行 `cargo test --workspace --locked`。

Windows 隔离 HTTP 检查会启动两个无 QQ 票据的临时部署及一个独立 Python 能力 API fixture；fixture 不生成签名，拒绝所有签名 POST。脚本拒绝覆盖已存在的测试进程清单；测试凭据只保存在 Git 忽略的私有目录，并通过进程环境传给检查程序。

```powershell
pwsh -File scripts/start-test-deployments.ps1
try {
    $state = Get-Content -LiteralPath .private/test-deployments.json -Raw | ConvertFrom-Json
    $env:TONG_TEST_USERNAME = $state.username
    $env:TONG_TEST_PASSWORD = $state.password
    python scripts/http-checks.py
    if ($LASTEXITCODE -ne 0) { throw 'HTTP checks failed.' }
} finally {
    Remove-Item Env:TONG_TEST_USERNAME,Env:TONG_TEST_PASSWORD -ErrorAction SilentlyContinue
    pwsh -File scripts/stop-test-deployments.ps1
}
```

Linux 部署可使用 `scripts/linux-startup-check.sh <发布目录>` 检查静态页面、健康、鉴权与权限，或运行 `python3 scripts/linux-smoke.py <发布目录>` 检查两个隔离进程。发布目录需要 `tong-server` 和 `wwwroot/`。

## SnowLuma 调试台移植验证（2026-12-05）

用户要求直接沿用 SnowLuma 的操作逻辑。调试页改用其测试台、消息构建、实时活动、API 浏览器及相关控件，接入 Tong.Bot 的真实管理接口；来源和改动边界见 [前端来源](frontend-source.md)。

| 检查 | 本轮结果 |
| --- | --- |
| 前端回归 | `npm test --prefix web -- --maxWorkers=2`：9 个文件、82 项通过。包含文档试用、草稿/历史、JSON 与消息段恢复、账号切换、选择器再次展开、上传分片/完成/取消/失败、未知或部分接受回执及 SSE 暂停/恢复 |
| 类型与构建 | `npm run build --prefix web` 通过；调试页独立懒加载包 228.42 kB（gzip 72.41 kB） |
| Rust 回归 | `cargo test --locked -p tong-runtime -p tong-server` 全部通过，1 项既有测试忽略。新增测试验证跨账号事件合并、队列溢出计数、登出断开、未认证拒绝及真实 NDJSON 流的 CSRF 边界 |
| 调试台浏览器 | `node web/tests/browser-debug.cjs`：Edge 无头浏览器，1440/768/390/320 宽度四页无横向溢出；API 搜索/说明/示例、消息段、事件/调用、暂停恢复、深色主题、Home/End 均通过。1440×1000 和 320×400 确认弹窗中心、边界、焦点及 Esc 取消不调用接口有实际断言 |
| 全站弹窗回归 | `node web/tests/browser-layout.cjs`：5 个视口、58 项弹窗检查通过，覆盖初始化及六个页面的正常、空、失败、长文本状态 |
| 真实管理接口 smoke | `node web/tests/browser-smoke.cjs`：临时数据目录与本地签名能力 fixture，初始化→面板、页面导航、签名保存/检测、主题、手机导航、退出/登录通过 |
| 改动检查 | 前端和文档 `git diff --check` 通过；新增 Rust 模块经 rustfmt；仍在 master，没有创建分支或提交 |

调试台截图和断言结果在忽略目录 `artifacts/debug-workbench/`；全站截图在 `artifacts/webui-layout/`，真实管理接口 smoke 截图在 `artifacts/webui/`。运行浏览器脚本需 Playwright 与 Edge，可用 `PLAYWRIGHT_MODULE` 指向已有 Playwright 模块。

调试台浏览器中的 QQ 账号、事件、调用、上传均使用本地 fixture，未给真实 QQ 联系人发消息。Rust 流式测试通过真实分发器的 `test_download_stream`；这不等同于真实 QQ 媒体发送或登录验收。全站 smoke 使用当前 debug 二进制，初始化时间会受同时运行的浏览器及测试影响，不作为本轮性能对比依据。

## SnowLuma 侧栏与主题续接验收（2026-12-05）

完成上一段会话中断时的侧栏、明暗主题及外观设置移植验收。工作仍在现有 `master`，保留工作区原有修改，没有创建分支或提交。来源及适配边界见[前端来源](frontend-source.md#snowluma-侧栏与主题移植2026-12-05)。

| Before | After | Why |
| --- | --- | --- |
| 手机导航在非减少动态效果模式下，键盘打开仍播放滑入动画；Esc 和键盘关闭还等待 220ms | 键盘开关与 Esc 立即执行，鼠标和触屏保留滑动效果 | 避免键盘操作等待动画；保留焦点恢复和跳转后的标题焦点 |
| 导航验收只确认隐藏项和刷新恢复 | 同时断言包含隐藏项的完整顺序、重新进入编辑时的顺序，以及刷新后的可见顺序 | 防止排序未持久化却被隐藏项掩盖 |

| 检查 | 本轮结果 |
| --- | --- |
| 前端回归 | `npm test --prefix web -- --maxWorkers=2`：10 个文件、89 项通过 |
| 类型与生产构建 | `npm run build --prefix web` 通过；入口 JS 547.72 kB（gzip 175.96 kB），调试页 JS 104.38 kB（gzip 32.41 kB）。Vite 仍提示入口超过 500 kB，未调整告警阈值 |
| 侧栏与主题专项 | `node web/tests/browser-shell.cjs` 通过：64/248px 侧栏、悬停覆盖、固定偏好、键盘导航、排序／隐藏／恢复、浅深系统三态、系统变化、跨标签页同步、主脚本加载前恢复主题、圆形过渡及键盘回退 |
| 手机和触屏 | 专项覆盖 768/390/320px 宽度、390×400 短屏，以及 1024×768 宽屏触摸模拟；抽屉边界、焦点、Esc、遮罩关闭和键盘直接响应通过 |
| 全站布局与弹窗 | `node web/tests/browser-layout.cjs`：5 种视口、58 项弹窗检查通过；六页面正常、空、失败、长文本与浅深主题无横向溢出 |
| 调试台回归 | `node web/tests/browser-debug.cjs` 通过，覆盖四种宽度下的文档、测试台、消息构建、实时活动与确认弹窗 |
| 真实管理接口 smoke | `node web/tests/browser-smoke.cjs` 通过；另设 `TONG_TEST_SKIP_SIGN=1` 执行跳过签名、刷新、重新登录、后补配置分支，也通过 |
| 来源与格式 | `provenance.json` 的 37 项来源 SHA-256 均与参考目录一致；前端及本轮文档 `git diff --check` 通过 |

侧栏与主题截图和断言结果在 `artifacts/sidebar-theme/`；全站弹窗在 `artifacts/webui-layout/`；管理接口 smoke 在 `artifacts/webui/` 及其 `skip-sign/` 子目录。运行浏览器脚本需 Playwright 与 Edge，可通过 `PLAYWRIGHT_MODULE` 指向已安装的模块。

专项和全站 UI 使用本地模拟接口；管理接口 smoke 使用已有 debug 二进制、临时数据与本地签名能力 fixture。此次仅修改前端和文档，未重新运行 Rust 测试，也未验收真实 QQ 登录或消息发送。手机检查是浏览器视口与触摸模拟，不等同于实体手机测试；本轮并行运行下的初始化耗时不作为性能对比数据。

## Tong 命名统一（2026-12-06）

项目自身的 Rust 包、模块引用、可执行文件、启动脚本、环境变量、OneBot 返回标识及前端组件目录统一为 Tong 命名。前端目录为 `web/src/tong/`，CSS 前缀为 `tong-`，支持矩阵文件为 `docs/tong-api-support.md`。账号设备、会话与迁移格式分别为 `Tong/account-device/v2`、`Tong/session/v1` 和 `Tong/account-transfer/v1`；迁移附件改为 `.tongaccount`，加密 AAD 同步使用新格式名。按用户说明，项目尚未投产，不增加旧名称、旧格式或旧迁移文件的兼容处理。

来源、版权和许可声明继续保留原名称；两份原始许可证及 `web/src/tong/provenance.json` 与改名前逐字节相同。Cargo 锁文件仅更改本项目包名及对应引用，第三方依赖版本未变。

| 检查 | 本轮结果 |
| --- | --- |
| Rust 回归 | `cargo test --locked -p tong-core -p tong-runtime -p tong-server -p tong-client` 通过；真实账号只读探针仍按原设置忽略 |
| 全工作区与全部功能 | `cargo check --locked --workspace --all-targets --all-features` 通过，包含 `tong-media-tool`。检查进程通过 `LIBCLANG_PATH` 使用项目外临时解包的 libclang 18.1.1，未新增项目依赖 |
| 前端回归 | `npm test --prefix web`：11 个文件、97 项通过 |
| 类型与生产构建 | `npm run build --prefix web` 通过；Vite 仍提示入口包超过 500 kB |
| 浏览器验收 | `node web/tests/browser-shell.cjs` 和 `node web/tests/browser-smoke.cjs` 通过，覆盖主题、导航、首次设置及本地签名能力 fixture |
| 脚本与差异 | 三份 PowerShell 启停脚本语法检查及 `git diff --check` 通过；旧包名、模块名、前端目录引用、环境变量、CSS 前缀及迁移扩展名在源码中均已清除 |

本轮沿用 `master`，未部署服务；浏览器 smoke 使用临时数据和回环签名对端，没有连接真实 QQ。
