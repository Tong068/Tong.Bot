## 历史实现记录

本文保留了分阶段的实现记录；其中初版配色、旧 API 细节、旧构建编号和前期验证结果均为历史记录。当前管理页面构建到 `web/dist`，由 Rust 服务挂载在 `/admin/`，只调用 Tong.Bot `/admin/api`。当前协议与迁移边界以本节接口表、[管理 API](admin-api.md) 和[验证记录](validation.md)为准。

## 初版原创实现边界（历史记录）

2026-12-04，按用户变更后的授权方向：只参考 SnowLuma 的功能和交互需求，独立实现 Tong 管理前端。此次没有复制、移植、改名复用 SnowLuma 的组件实现、样式、图片、图标、字体、资源或依赖配置；没有声称获得其代码的派生或再分发授权。功能参考不是代码来源。

初次参考阅读限定在用户指定的 `packages/webui/src/components/pages/debug-page.tsx`、`logs-page.tsx`、`components/debug/` 和 `lib/api/` 的功能说明、交互标签及行为描述。后续 OneBot 网页配置追加参考见本文末尾。未读取其 CSS 或图像资源作为设计依据。功能摘录：四标签调试、文档“试一下”预填参数、消息段编辑、实时事件暂停/筛选/导出、日志搜索/换行/自动滚动。Tong 的接口、状态和可调用能力均以本仓库真实后端实现为准。

Tong 前端代码、CSS、布局及测试在 `web/` 新建。使用独立的海蓝导航/灰蓝背景/青色强调、原生表单和 dialog；字标是 CSS 与文本 T，图标来自公开发行的 Lucide（ISC/MIT），不使用参考项目素材。此说明记录开发过程，不对第三方许可作法律判断。

## 参考快照与许可

- 参考目录：`F:\备份\SnowLuma-dev`。
- 参考 Git HEAD：`9d95a1dd5134b3b450ef61edcde47c3042c43ef2`。
- 许可：SnowLuma Source-Available Non-Commercial License，Version 1.0，2026-06-19，Copyright (C) 2026 SnowLumaDevs。
- `LICENSE` SHA-256：`af26ab857dd2b1796a548bd132da23c4363476f85255856090187f3560445e08`。
- 许可文本明确为源码可见、非 OSI 开源，含商业使用及衍生项目限制；本次未将该软件内容纳入产物。
- 下列哈希记录本地参考工作树文件；它们不等同于保证工作树与 HEAD 完全一致。只做功能定位的文件也列入检索范围清单，哈希并不表示复制或逐行研究。

| 参考文件 | SHA-256 |
| --- | --- |
| `packages/webui/src/components/pages/debug-page.tsx` | `e52ef085fdc7e0b9a295c0cf390d190e04a2e525e021b0037b5d379be73ac7cb` |
| `packages/webui/src/components/pages/logs-page.tsx` | `96301d061023324d22f6035bc795d1bf2024d760eebc7d8e2bafd9df382ffb6e` |
| `packages/webui/src/components/debug/action-tester.tsx` | `fa2793115b06dd3874f3f623fce4608c7d7dd52d61af63aa6ad1d91378972cd4` |
| `packages/webui/src/components/debug/api-browser.tsx` | `9ff7c0f673eadc100e683c04c53287f8bac526367880ab2b8f892751a4a5aad0` |
| `packages/webui/src/components/debug/file-source.tsx` | `69af42803576cd8ac6c6ae8906755fd4095f31913b10e428ec81242e77d0e9bb` |
| `packages/webui/src/components/debug/live-activity.tsx` | `2ba51c096474d9e8bffc4eae505a337e4032064e4407d9b6ccda14ae89b78a18` |
| `packages/webui/src/components/debug/message-builder.tsx` | `7d927ad0e04ba905cb3407499e503cfe9243a7d590df1ee8cb7ec1c98be1ad27` |
| `packages/webui/src/components/debug/message-composer.tsx` | `e902a312c7508d63e27f2e3504ac2eb3a1bf1aa9af2157d2b9ca3b1a92e1ff61` |
| `packages/webui/src/components/debug/param-field.tsx` | `1f6bf05b8066f05c5570d6ae6796b523b2920b8d356881cdfd9d9f82b47c2ab7` |
| `packages/webui/src/components/debug/segmented.tsx` | `f0a9de797ef92c63095ed583bb0bc36903dc66cba1e6827e4159306021fb9605` |
| `packages/webui/src/components/debug/task-badge.tsx` | `dfa0c683fc3e6790cf701e9a3dc0cb34124c0b3669fa119b8bda7409ee85f080` |
| `packages/webui/src/lib/api/client.ts` | `4abf28e5bdb52641e63b5366f162f81526e01540d371412f5da07050d9d57f52` |
| `packages/webui/src/lib/api/context.tsx` | `3fbecd5a055ccbc1536a9d9d577bd416869e0d7f52cecf9e7a6b51a27717199e` |
| `packages/webui/src/lib/api/index.ts` | `fe5a2db2da6f616bf0f495a433aea863a59dd4e4063339b6fa9dd50e475541c6` |
| `packages/webui/src/lib/api/session-headers.ts` | `c58bdfab3ca84c3f80c20910a5266a4d2b9d7e0d750048b59c760abbfa34e7be` |
| `packages/webui/src/lib/api/sse.ts` | `ef0dfa4d3afeda995b1030513b6932ca87f972bf3e588daa2fcab751d630402a` |
| `packages/webui/src/lib/api/token-store.ts` | `e5d00e5eeef8198fdfaa9f3df3f505bb644ce1e6a8fe94ff04f8dc9519b9a2f3` |
| `packages/webui/src/lib/api/types.ts` | `180e7ff7bd3c2d0c9adec2d51c448a62ffd30a37389abc1fc7c318ab7694bf93` |

## 本地构建与运行

在仓库根目录运行：

```powershell
npm.cmd ci --prefix web
npm.cmd run typecheck --prefix web
npm.cmd test --prefix web
npm.cmd run build --prefix web
```

生产输出到 `web/dist`；入口 `/admin/`，哈希导航，无 Node 生产服务。资源 URL 为 `/admin/assets/...`，由 Rust 服务的静态目录 fallback 提供。构建只清理由 Vite 专用的 `web/dist`；Docker 和 Rust 部署都直接打包该目录。

开发命令 `npm.cmd run dev --prefix web`，默认代理 `http://127.0.0.1:5080`。可设置 `TONG_API_PROXY`；代理保留 Origin，服务端 `AdminOrigin` 必须与开发页面的实际 Origin 一致。生产始终同源。

依赖由 `web/package-lock.json` 锁定。运行时代码第三方许可证随 `web/public/third-party-licenses.txt` 进入 `web/dist`，再由部署打包到静态目录。编译器、测试框架与构建工具只用于开发。

## 实际接口约定与差异

所有 API 均在 `/admin/api`；管理 Cookie Path=/admin。fetch 使用 `credentials:same-origin`、`cache:no-store`。所有修改请求包括登录、上传、导出均加 `X-Tong-Admin:1`；已认证会话再加 `X-CSRF-Token`。CSRF 只在模块内存；localStorage 仅存无敏感信息的主题偏好。密码成功使用后清空，登出卸载会话数据，前端不接收签名密钥。

| 功能 | 对接行为 |
| --- | --- |
| session / auth | `GET /session`，含可选 initialized；`POST /auth/login` 和 `/auth/logout`；401 返回登录页，无 mutation 自动重试 |
| instances | 直接数组 InstanceStatus camelCase；创建、修改、start/stop/logout、图片二维码；每 5 秒可见页面刷新 |
| 设备 | Rust 后端当前只创建 Linux profile；仅未绑定且离线实例允许编辑设备名，限 ASCII 字母、数字、下划线和短横线；后端负责最终校验 |
| QR | 带会话 GET 图片 blob，每 5 秒更新；实例 online 后停止获取，组件退出 revoke object URL |
| nodes | OneBotNodeStatus 数组：id/transport/instanceId/state/updatedAt/error/sent/failures/lost；独立于 QQ 状态；全局 http_api/forward_ws 的 listening 标记可用，区分监听入口与已连接节点 |
| sign/status | configured/healthy/error/hostOs?/hostArch?/profiles；服务端约 10 秒缓存，无账号也显示独立健康；与账号 tokenReady 区分 |
| catalog | 直接 ActionDescriptor 数组；真实 example 是 `{action,params}`，预填取 params；文档不列出自造接口 |
| debug/call | `{instanceId,action,params}`；展示 OneBot status/retcode/data 和耗时；写操作显式确认后执行；未知发送结果不自动重试 |
| debug/upload | multipart file，仅 PNG/JPEG/GIF/WEBP、最大 512 KiB；返回 file/size/mediaType；仅填入 image.data.file，不触发 QQ 发送 |
| 消息构建 | 文本、at、face、image、reply 消息段；可增加、移除和上移；目标 ID 使用十进制字符串避免 JS int64 精度丢失；具体运行时能力仍可能返回 unsupported |
| export | POST password/stopSource，迁移密码至少 8 个 Unicode 字符；直接下载加密 blob；始终停止并暂停源实例 |
| migration/preview | multipart file/password；展示 masked account、profile、deviceName、conditions[]；不展示票据 |
| migration/import | 只提交 previewId 并创建新实例；QQ 账号或设备身份重复时拒绝导入；不覆盖已有实例 |
| logs | GET QqLog[]；服务端当前快照最多 512 条；前端最多 2000 条；筛选账号/方向/类型/内容，方向 system/in/out 与类型 lifecycle/message 使用中文显示、保留原值筛选；暂停/自动滚动/换行/复制/详情/JSONL 导出 |
| events | diagnostics SSE，data 为 sequence/time/kind/instanceId/data；qq_log 镜像进入日志；api_call/onebot 等进入事件视图 |

## 有界流与渲染安全

遵循 [SSE 标准](https://html.spec.whatwg.org/multipage/server-sent-events.html)，使用原生 EventSource；客户端断线时主动关闭并以最新 `after` 游标退避重连（1–15 秒），会话无效则停止。诊断事件缓冲 800 条、QQ 日志 2000 条、待合并队列达到 100 即刷新；数据帧超过 256 KiB 被跳过并提示。序号缺口、服务端丢失及本地淘汰量均可见。

`kind:dropped` 的控制帧 sequence=0 在游标去重前处理，data.count 累计计数；`kind:stream_reset` 清理旧缓冲、游标置 0、重连并重新加载快照，保留历史不连续横幅。快照与 SSE 重叠的日志做内容键去重；QqLog 目前没有唯一日志 ID，严格相同的记录可能被视作重叠，未来有 ID 时应改用 ID。

实时事件“清空视图”仅记录浏览器内当前 epoch/sequence 截止位置，隐藏之前事件，不清共享缓冲或后端；后续新事件继续显示。暂停时清空覆盖点击时已接收的最新序号，恢复后不会重新显示旧事件。stream_reset 增加本地 epoch，低序号的新事件不会被旧截止位置过滤。

暂停冻结当前视图，后台仍保持有界接收；恢复读取最新缓存，并非承诺全历史保存。日志使用 TanStack Virtual 动态测量，换行重新测量；用户向上滚动会取消自动跟随。导出只包含当前筛选结果，不暗示完整日志归档。消息、异常、JSON 全部通过 React 文本节点显示，没有 innerHTML/dangerouslySetInnerHTML。没有外部字体/CDN/遥测请求。

## Modern Web Guidance

使用本地 `modern-web-guidance` 技能，先 search “accessible modal dialog”和“dark mode theme”，再 retrieve `dialog,dark-mode,accessibility`；按本任务本地工作流应用 Sites 和 frontend-design。

- `dialog`：原生 dialog.showModal()，可见关闭按钮和 Esc，未另造焦点陷阱；为 dialog:modal 和 ::backdrop 加 overscroll 行为。确切规则：“DON'T open it with show() or the open attribute.”；“DON'T set display on dialog unconditionally.”（原指南含 Markdown code 标记）。
- `dark-mode`：head 声明 color-scheme，root 应用 light dark，显式主题覆盖与 prefers-color-scheme CSS 跟随系统；原生控件一起切换。确切原文：“MANDATORY: Apply the `color-scheme` property to the `html` element or the `:root` pseudo-class.”
- `accessibility`：显式 label/id、原生按钮、跳过导航、四 tabs 方向键/Home/End、状态/错误反馈、粗指针 44px 目标和减少动态效果。确切原文：“**Connect Labels Programmatically:** Use `<label for="id">` linked to `<input id="id">`.”

## 验证与集成边界

前端使用 Vitest + Testing Library 验证会话请求头、上传 multipart、发送显式确认、试一下预填、四 tab 键盘与草稿保持、重复迁移导入拒绝、无实例签名状态、设备锁定、恶意 HTML 纯文本呈现、日志组合筛选、SSE 丢失/重置/重连/有界缓存/快照重叠等行为。

前期验证记录（2026-12-04）：`npm run typecheck`、当时的前端测试和 `npm run build` 通过；当时的包体与浏览器检查数据不代表当前产物。真实 QQ 消息发送、扫码登录及真实登录态迁移属于单独验收，记录见[验证记录](validation.md)。

本次集成修复验证：事件视图清空后新事件可见、暂停时旧事件不回流、stream_reset 后低序号可见、中文日志筛选保留协议值、全局 HTTP listening 可用。2026-12-04 最后生产入口引用 `assets/index-DZ9g5aGT.js`，CSS 为 `assets/index-C3fzJezb.css`；本轮未重复浏览器检查。

## OneBot 网页配置追加（2026-12-04，历史记录）

按用户“参考前端重新写、网页自由配置”的要求，功能参考扩展到以下文件；同一 HEAD、同一受限许可证，参考文件相对 HEAD 没有本地修改。未复制源码、CSS 或资源，未修改参考目录。

| 功能参考文件 | SHA-256 |
| --- | --- |
| `packages/webui/src/components/config/node-summary-card.tsx` | `4f4d1df31e2e923620263a283f6f7d3d96d2af30ff9736fd74c63d87d28b979a` |
| `packages/webui/src/components/config/node-edit-dialog.tsx` | `19332e85fd604246480757be3b760cb840f5df309c3ea67edb31ed97e46019a4` |

原创 `Connections.tsx`、`connectionModel.ts` 实现四种连接分类、账号筛选、状态卡片、新增/编辑弹窗、启停、删除确认、地址复制、凭据生成与保留/更换、409 冲突提示。旧环境变量节点独立只读显示。前端仅调用 `/admin/api/onebot/connections`；修改共用管理员 Cookie/CSRF，不存储或回显已保存凭据。

本轮复用原生 `dialog.showModal()` 与显式标签表单，按已查阅 Modern Web Guidance 的 `dialog` 和 `accessibility` 规则实现新编辑器；例如“DON'T open it with show() or the open attribute.”及“Connect Labels Programmatically”。四分类支持方向键/Home/End，手机两列标签、单列字段、弹窗内部滚动。消息数组格式固定，不展示未实现选项。

追加后验证：34/34 前端测试、TypeScript 和 Vite 生产构建通过。生产 JS `index-jJp37dmv.js` 352.80 kB（gzip 111.03 kB），CSS `index-BLNPQTe3.css` 23.39 kB（gzip 5.79 kB）。真实 Chrome 桌面及 390×844 手机视口完成新增停用节点、修改超时并保留 token、取消编辑、删除确认取消、正向 WS 启停；无页面横向溢出。实机连接和重启验证见 `validation.md`。

## 紧凑界面重构（2026-12-04 历史记录）

本轮按用户确认的方向，进一步参考 SnowLuma 的窄侧栏、账号筛选、分栏布局及淡紫色明暗主题，参考范围扩展到布局与 CSS 的视觉组织。上文“未读取 CSS”、海蓝配色和只读环境变量节点是前期记录。本轮独立编写 Tong 的 React/CSS，没有复制参考项目组件或静态素材，也未修改参考目录。

- 默认首页为运行概览：在线账号、可用/启用连接、签名服务、事件流，辅以账号/连接摘要、最近 10 条日志及异常。跳转账号、连接与日志时可携带账号筛选；保留旧 `#connections` 页面别名。
- 桌面采用 64px 导航栏，可展开为 216px；手机为原生 dialog 左侧抽屉。淡紫色强调搭配中性背景，支持浅色、深色及跟随系统；localStorage 仅保存主题和侧栏偏好。
- 账号页改为语义表格，窄容器堆叠；设备细节折叠。连接页采用账号选择、全部/四种类型标签、搜索/状态筛选和紧凑行，保留独立启停、编辑、删除确认、地址复制、凭据保留/轮换和 revision 冲突处理。
- 调试页保留四标签草稿与发送确认。文档目录/内容并排，消息编辑/请求预览/响应并排；日志为桌面列式、手机堆叠式虚拟列表。
- `workspaceData.ts` 统一持有账号、连接与签名数据；可见时每 5 秒刷新，同一资源不会重叠请求，编辑时暂停连接轮询，版本失效防止旧读取覆盖保存结果。失败保留上次数据，初次失败显示未知数量和重试提示。
- 原生 dialog 保留浏览器焦点管理，并在 React 卸载后把焦点恢复到仍存在的触发按钮；不另造焦点陷阱。

OneBot 只读取持久化网页节点。前端不再合并全局无所属账号的节点；后端移除旧环境配置、管理端口 OneBot 路由与默认传输服务。原有节点 JSON 格式及 API 契约保持兼容，迁移影响见 [OneBot 网页配置说明](onebot-web-config.md)。

本轮 Modern Web Guidance 查询并应用 `responsive-table`、`css-layout`、`accessibility`：

- 表格放入带名称、`tabindex="0"` 的滚动区域；确切原文：“Add a `tabindex="0"` attribute to the container”。
- 网格和弹性布局允许子项收缩，长地址/JSON 在各自区域换行或滚动；确切原文：“Set `min-inline-size: 0` (or `min-width: 0`) on flex items”。
- 保留原生模态行为、显式标签、键盘标签切换和粗指针目标；确切原文：“Don't implement focus traps for native modal dialogs”。

验证：6 个测试文件、44/44 前端测试通过，TypeScript 与 Vite 构建通过。最终 JS `index-gk5up5gb.js` 359.34 kB（gzip 112.75 kB），CSS `index-BvwJz_RZ.css` 28.91 kB（gzip 6.54 kB）。1440×900 下账号页完整显示 8 行、连接页完整显示 7 行。另检查 1920×1080、768×1024、390×844、深色/浅色、空数据、读取失败、长文本、模态编辑及焦点恢复，具体边界见 [验证记录](validation.md)。

可复现布局预览：构建后运行 `node web/tests/preview-server.mjs`，访问 `http://127.0.0.1:18742/admin/`。此进程只提供模拟 API，不连接 QQ、不保存业务数据；可通过 `/__fixtures/scenario?value=normal|empty|error|account-error` 切换场景后刷新页面。生产程序不包含此服务。截图保存在忽略目录 `.private/frontend-preview/`。

## SnowLuma 调试台直接移植（2026-12-05）

按用户要求，从 `F:/备份/SnowLuma-dev/packages/webui/src` 直接移植测试台、消息构建、实时活动和 API 浏览器及其依赖组件到 `web/src/tong/`。本节取代前文调试页的独立重写说明；原目录未修改。来源文件与 SHA-256 记录在 `web/src/tong/provenance.json`，许可证保留于 `web/licenses/SnowLuma-LICENSE.txt`。

保留原版四标签、可搜索选择器、联系人与群成员选择、参数说明/枚举/默认值、消息段及嵌套转发、拖动和按钮排序、JSON 树复制、历史预填、实时活动筛选/暂停/导出、流式调用与上传任务进度。API 文档取自 Tong.Bot 的 `/admin/api/catalog`，展示实际支持的接口与本地契约，不复制另一后端的能力声明。示例、返回结构和部分执行/结果未知提示一并保留。

适配层位于 `tong/lib/api.tsx`：以实例 UUID 调用管理接口，继续使用管理 Cookie 和 CSRF；账号标签显示名称及 QQ。实时活动接入独立的 OneBot SSE，流式调用接入 NDJSON，上传使用现有账号隔离的分片协议。业务后端仍为 Tong.Bot。测试台、消息构建和活动面板在标签切换时保持挂载，以保留草稿及任务；离开调试页会取消上传/流式等待并断开活动订阅。

额外修复：表单与 JSON 切换保存内容，大整数 ID 保持字符串，不能无损还原的消息段留在原文编辑；切换账号清空发送目标，已删除账号的历史记录不能隐式绑定另一账号；选择器下一次点击不被上次选择吞掉；局部 CSS 消除 Tong 全局按钮/输入框规则对原版组件的干扰。

遵循项目 `emil-design-eng` 的交互细节原则，并查询、应用 Modern Web Guidance 的 `tabs` 指南。原文：“Keep tabs on a single row. DO NOT wrap them onto multiple rows”；“MANDATORY: Do not indicate the selected tab with color alone”。保留原版单行横向滚动、选中下划线及方向键/Home/End导航，支持减少动态效果与强制颜色。

联系人头像与系统表情预览沿用原版 QQ 图片端点（`qlogo.cn`、`gtimg.cn`）；没有新增字体 CDN 或 JavaScript CDN。此前“没有外部请求”的历史说明不包含本次直接移植的图片加载。

## SnowLuma 侧栏与主题移植（2026-12-05）

按用户要求继续移植原版侧栏、顶部栏及“跟随系统／浅色／深色”切换逻辑，接入 Tong.Bot 的六个页面。参考来源包括 `components/layout/sidebar.tsx`、`main-layout.tsx`、`top-bar.tsx`、`components/theme-toggle.tsx`、`contexts/ThemeContext.tsx`、`LayoutContext.tsx` 和 `hooks/use-media-query.ts`；来源清单共 37 项，SHA-256 与原目录一致。主题与侧栏的直接移植取代上文历史记录中的独立布局实现。

- 桌面保留原版 64/248px 收起和展开宽度、选中高亮与底部固定按钮。悬停展开覆盖正文，固定展开才预留空间；键盘聚焦导航时立即展开，跳转后聚焦目标页面标题。
- 保留导航排序、显示／隐藏与恢复默认；排序也支持上下方向键。概览和系统设置始终可达。主题、固定状态与导航偏好保存在当前浏览器并同步其他标签页，兼容原有 `tong.theme` 和 `tong.sidebar`。
- 手机以及宽屏触屏设备使用单独的原生模态 `dialog`，保留左侧抽屉、遮罩、关闭按钮、Esc 和焦点恢复。普通业务弹窗继续居中。键盘打开、关闭及 Esc 不等待滑动动画；鼠标和触屏保留滑动效果，减少动态效果设置可关闭运动。
- 主题使用原版三按钮与点击位置圆形过渡。首次绘制前恢复主题，系统模式响应操作系统变化，手动主题保持独立；返回系统模式删除手动覆盖。原生表单控件和滚动条同步 `color-scheme`。键盘、减少动态效果或不支持 View Transitions 的浏览器直接切换，连续快速切换不会让旧回调覆盖新选择。

桌面布局和顶部栏经过适配，导航使用项目现有 hash 路由；手机抽屉使用浏览器原生模态能力，未引入原版路由和 Sheet 依赖。对应代码在 `web/src/appearance.tsx`、`web/src/tong/components/layout/`、`web/src/tong/components/theme-toggle.tsx` 和 `web/src/tong/contexts/NavigationContext.tsx`。

继续按项目 `emil-design-eng` 检查键盘响应、运动偏好及焦点；查阅 Modern Web Guidance 的 `dark-mode-toggle`、`dark-mode`、`navigation-drawer`，验证已移植的主题覆盖、首屏恢复与原生模态行为。此次补充修正键盘抽屉，不另增滑动手势。测试范围及截图见[验证记录](validation.md)。
