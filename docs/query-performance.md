# 消息历史查询优化与实测

> 本文记录版本 2 的历史对照。当前版本 3 仅新增 UID 和媒体查询索引，选择依据和写入成本见[最新实测](performance.md)。

本轮只优化两个已测得的本地数据库查询热点，不宣称整个项目、消息吞吐或内存提升 100 倍。没有修改 QQ 协议、消息身份检查、数据保留策略或 SQLite 持久化等级。

## 实现

- `messages_group_sequence`：仅索引群消息的 `peer`、JSON 中的 `message_seq` 和稳定本地 ID。按群及序号直接查找，同时保持最多检查 17 个候选、重复身份冲突判断和最小 ID 选择规则。
- `messages_observed_user`：仅索引有文本昵称的私聊消息，以发送者 `user_id`、时间及 ID 排序。发送者与会话目标可能不同，因此不能用 `peer` 代替发送者。缺少昵称、非私聊消息、同时间戳及账号隔离的原有语义不变。
- 索引不存消息正文。新增索引由 SQLite 自动随插入、更新和删除维护。
- 消息库版本由 1 升至 2，创建索引和版本更新在同一个 immediate 事务中完成。已有版本 1 不重新执行最新消息回填，也不重建 `messages` 表或改写消息 ID/正文。版本 0 仍执行原初始化和回填，再创建新增索引；失败会回滚，可修复后重试。
- 已完成迁移的数据库直接跳过 DDL。创建索引仍需要扫描已有历史，大历史账号第一次访问消息库时会有一次性开销；本轮没有测量百万条历史的迁移耗时。

## 测量方法

环境：WSL2 Arch Linux、x86_64、Rust 1.97.1、SQLite 3.46.0（rusqlite 自带）、Intel i5-12600KF，WSL 暴露 16 个逻辑 CPU。release 构建，沿用仓库 thin LTO 配置。测试数据位于 Linux 临时目录，源码和产物位于 Windows 挂载盘。

`query_profile` 新建临时消息库，不读取现有账号、不登录 QQ、不调用真实签名服务。生成 20,000 条群消息（同一群）及 20,000 条私聊消息（不同会话），每条含 1 KiB 文本。沿用真实最新消息索引/触发器，页缓存目标 256 KiB，关闭 mmap。

每个查询场景一轮 32 次真实 `messages` API 调用：16 次分散的命中、16 次未命中。先预热一轮，再测量五轮取中位数；每次校验序号、昵称或预期未找到错误。耗时包含路径安全检查和返回值处理，不只测裸 SQL。批量装载单独计时，40,000 条共用一个事务，并非逐消息接收吞吐基准。

## 结果

首次对照的优化前运行时代码基于 `d637326bf2efeb1c162fc4f910649735106fb5ce`，先加入同一基准并完成测试，再修改迁移和索引。随后以同一新二进制移除临时库中的新增索引，做第二组可复现对照。所有原始样本见 [message-queries.json](benchmarks/message-queries.json)。

以下为第二组同一二进制对照；数值是 **32 次查询合计**，不是单请求延迟：

| 场景 | 无新增索引 | 有新增索引 | 中位耗时倍数 |
| --- | ---: | ---: | ---: |
| 按群及消息序号查询 | 873.005 ms | 0.442 ms | 约 1975 倍 |
| 本地已观察到的私聊昵称 | 907.785 ms | 0.411 ms | 约 2209 倍 |

首次源码前后对照分别为 919.128 → 0.453 ms（约 2029 倍）和 932.050 → 0.431 ms（约 2163 倍）。两组均显示原查询按群/消息类型扫描 JSON 并使用临时排序；新增索引后按全部查找键定位，不再使用临时 B-tree。

### 代价和边界

- 该 fixture 的数据库从 59,957,248 B 增至 60,690,432 B，多 733,184 B（约 0.70 MiB，1.22%）。比例会随消息大小、群/私聊比例和昵称覆盖率变化。
- 40,000 条批量装载首次为 450.307 → 540.512 ms，复测为 467.686 → 520.533 ms。两次分别慢约 20% 和 11%；装载每组只测一次，不作为稳定的吞吐退化百分比。这体现维护索引的写入代价，不能只报查询收益。
- 数据已预热；没有测量冷盘、持续写入并发、真实 QQ 账号、在线消息投递或整体 RSS。大历史点查的收益不能外推为整个 Bot 的 100 倍性能。
- 本次没有改动历史分页检查点。其取消/超时续传语义复杂，不能为减少复制而损失已提交消息的稳定 ID 和恢复游标。

## 复现

在 Arch 或其他具备所需 Rust 工具链的 Linux 环境，进入项目目录后运行：

```sh
# Windows 挂载盘上的源码可复用独立 Linux 构建缓存；路径可自行调整。
export CARGO_TARGET_DIR="$PWD/target/wsl-autostart"
cargo run --locked --release -p tong-runtime --example query_profile -- \
  20000 32 --without-lookup-indexes
cargo run --locked --release -p tong-runtime --example query_profile -- \
  20000 32
```

对照开关只删除临时库中的 `messages_group_sequence` 和 `messages_observed_user` 两个索引，保留其他索引和触发器；本文历史样本的 schema_version 为 2，当前代码为 3，该开关不能模拟完整的旧版本。不要把该开关用于生产数据库，它不是服务运行参数。输出 JSON 包含五个样本、索引状态、SQLite 版本、数据库大小、装载时间和执行计划。

## 验证

本轮完成以下检查：

- `cargo fmt --all -- --check`
- `cargo test --locked --workspace -- --test-threads=1`：544 项通过，2 项保持默认忽略（需真实账号授权的只读验收、需完整 FFmpeg 编码器的视频用例）。
- `cargo check --locked --workspace --all-targets --all-features`
- `cargo clippy --locked --workspace --all-targets`：完成，仓库既有告警仍在；不声明 `-D warnings` 全绿。
- `cargo build --locked --release -p tong-server -p tong-client -p tong-media-tool`：默认功能正式构建，不启用 synthetic-peer。
- `python3 scripts/linux-smoke.py target/wsl-autostart/release web/dist`：两个隔离实例的管理 API、鉴权、静态 JS、签名接口和 0600/0700 权限通过，实例随后退出。没有替换或重启现有服务。
- 前端 167 项测试和生产构建通过。本机为 Node 26.12.1，测试需 `NODE_OPTIONS=--no-experimental-webstorage npm test --prefix web`，避免 Node 26 实验性全局 Web Storage 与 jsdom 冲突；项目推荐的 Node 24 配置未改。
- `git diff --check`

新增六项回归位于 `crates/runtime/tests/message_queries.rs`，覆盖迁移/失败回滚、不重做最新消息回填、群身份冲突、排序、索引更新删除和账号隔离。执行计划测试还检查没有排序、没有全表扫描、命中和未命中均少于 100 个 SQLite VM 指令，避免仅凭时间断言造成抖动。
