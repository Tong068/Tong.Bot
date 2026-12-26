# 性能优化与实测

## 消息库版本 3 与管理台日志

对照基线为 `33347ce`，在同一台 WSL2 Arch 环境下先添加基准再修改实现。Rust 1.97.1 release（thin LTO）、SQLite 3.46.0、Node 24.22.3。每项预热一次，再取五次耗时中位数。使用合成数据，不登录 QQ，不代表整机吞吐或线上端到端延迟。

| 场景 | 修改前 | 修改后 |
| --- | ---: | ---: |
| 媒体 ID、文件名和摘要交替查找，32 次 | 58.326 ms | 0.426 ms |
| 由 QQ 号反查 UID，32 次 | 11.161 ms | 0.307 ms |
| 2,000 条管理日志快照编码，1 次 | 14.555 ms | 2.986 ms |
| Web 空筛选，100 次 | 113.591 ms | 0.022 ms |
| Web 固定关键词筛选，100 次 | 116.933 ms | 5.778 ms |

**数据库。** 临时库有 2 万条同群消息、2 万条不同会话的私聊消息（各含 1 KiB 文本），另加 2 万条媒体和 2 万条身份。每组查询 16 次命中、16 次未命中。媒体在同一读事务内先查精确 ID，再按文件名或不区分大小写的摘要查找，类型过滤后最多读取两个候选；UID 映射也只需检查两个候选。消息入库复用预编译语句，已有 UID 映射未变化时跳过更新。

**为什么不加群名和群成员索引。** OneBot 仅在账号离线且未要求刷新时才从本地消息推断群资料。对同一个群的 200 个发送者，使用带群名的短消息，在 WSL 的内存文件系统轮换索引组合：`save_sync` 分 50 批写入 5,000 条消息，额外维护两个群索引时中位耗时 119.810 ms，只保留身份和媒体索引时 79.292 ms；逐条 `receive` 300 条分别为 18.087 和 17.937 ms。该对照用于评估索引维护成本，不代表实际磁盘延迟。最终不新增消息表索引，离线查询复用有并发上限的阻塞线程池，避免占用网络线程。查不到成员或群名时仍可能扫描该群的历史。

**迁移及代价。** 从版本 2 升到 3 只为身份和媒体表创建三个索引，不扫描消息表，不回填最新消息，失败时事务回滚。该样本的总库大小从 65,908,736 增至 67,850,240 字节（+2.95%）。4 万条消息的单事务装载从 559.525 变为 576.718 ms；媒体及身份表装载从 52.024 增至 76.855 ms。这两项各计时一次，测的是批量建库，不是日常逐条提交。

**日志。** 快照基准从取得共享日志记录到生成带大小限制的响应体，输入每条带 1 KiB 文本，不包含网络传输。快照和 SSE 复用同一公开结构，保留 `qq_log` 的 `data` 与 `log` 字段。前端用 100 个每次滚动一条、长度 2,000 的窗口，摘要约 1 KiB；空筛选直接返回原数组，固定词 `request_timeout` 匹配一半记录并按对象复用本轮搜索结果。计时不包含 React、DOM 或绘制；更换关键词后需重新检查当前窗口。

在仓库根目录运行当前实现：

```sh
cargo run --locked --release -p tong-runtime --example query_profile -- 20000 32
cargo test --locked --release -p tong-server --lib log_snapshot_profile -- --ignored --nocapture
tmp=$(mktemp -d)
web/node_modules/.bin/esbuild web/benchmarks/log-filter-profile.ts --bundle --platform=node --outfile="$tmp/filter.cjs"
node --expose-gc "$tmp/filter.cjs"
```

## 早期基准：历史分页与实时日志去重

此前 SQLite 群序号和本地昵称索引的实测见[历史查询基准](query-performance.md)。下文为此前的历史分页与 Web 实时日志去重记录，原始样本见 [performance-20261211.json](benchmarks/performance-20261211.json)。

## 历史分页检查点

原分页器每成功索引一条消息，就深拷贝并排序此前全部结果，供超时/失败响应携带已提交消息。N 条大消息因此产生二次方级的累计复制。

现在分页器把已提交结果放在一个有界查询结果对应的共享向量中；每次检查点只保存共享引用和当前页游标。正常成功时移动向量构造响应；失败或取消时才复制、排序一次，以保留原先的稳定 ID、错误消息顺序和续传游标语义。

基准在 release + thin LTO、Rust 1.97.1、WSL2 Arch、Intel i5-12600KF 上运行。生成 200 条、每条 64 KiB 的群历史消息；消息和输出 fixture 在计时前构造。基准调用真实历史分页扫描器和检查点逻辑，但不连接 QQ、不访问 SQLite、不运行 OneBot 网络层。包装系统分配器统计测量期间请求的 Rust 堆字节数，不代表进程 RSS。

| 指标（200 × 64 KiB） | 修改前 | 修改后 | 变化 |
| --- | ---: | ---: | ---: |
| 中位耗时 | 537.744 ms | 5.145 ms | 约 104.5 倍 |
| 累计分配量 | 5.572 GB | 53.506 MB | 约 104.1 倍减少 |
| 额外峰值请求堆 | 55.927 MB | 0.181 MB | 约 309 倍减少 |
| 分配次数 | 590,291 | 9,153 | 约 64.5 倍减少 |

## Web 实时日志

`LiveStore.flush()` 原先每批输入都为保留的最多 2000 条日志重建去重集合。没有稳定 `eventId` 的历史日志还会逐条 `JSON.stringify`。现在 Store 缓存去重键和有序键队列，只为新日志计算一次键；淘汰时按队头移除，快照重载时重建缓存，流重置时清空。

Node 26.12.1 上，每次单独 flush 一条、已有 2000 条、追加 200 条、摘要 1 KiB，预热一轮后取五轮中位数：

| 日志身份 | 修改前 | 修改后 | JSON 序列化 |
| --- | ---: | ---: | ---: |
| 无稳定 ID（旧兼容格式） | 329.157 ms | 1.786 ms | 400,200 → 200 次 |
| 有 `eventId` | 38.419 ms | 1.681 ms | 0 → 0 次 |

这是纯 Store 基准，不包含 React 渲染、浏览器绘制或 SSE 网络传输。无 ID 兼容路径约 184 倍；有 ID 路径约 22.9 倍，主要省下每次 flush 重扫保留列表的开销。

## 复现与边界

Rust 历史基准不读取真实账号，运行当前实现：

```sh
cargo run --locked --release -p tong-server \
  --features synthetic-peer --example history_profile -- 200 65536
```

Web Store 基准需要先用项目 esbuild 将 `web/benchmarks/stream-profile.ts` bundle 为 Node 可执行的临时 `.mjs`，再用 `node --expose-gc` 运行。脚本本身生成 fixture 并校验缓冲区长度、淘汰数及首末日志。

不同输入尺寸、分页数、账号数、浏览器/Node 版本、存储速度和网络等待会改变整体收益。这里测得的是明确的局部热点，不等于端到端吞吐、p95 延迟或在线 RSS。真实 QQ、签名服务、SQLite fsync、慢订阅者和浏览器渲染不在这两项基准内。

## 验证

- `cargo fmt --all -- --check`：通过。
- `cargo test --locked --workspace -- --test-threads=1`：546 项通过，2 项保持默认忽略。授权真实账号验收仍未运行；另行启用 Arch 中已安装的 FFmpeg 后，视频字节保留测试通过。
- `cargo check --locked --workspace --all-targets --all-features`：通过；包含 `synthetic-peer` 基准目标。
- `cargo clippy --locked --workspace --all-targets`：完成，仍有项目既有风格告警。
- `cargo build --locked --release -p tong-server -p tong-client -p tong-media-tool` 和两个隔离服务实例的 Linux 冒烟测试：通过。
- 前端 168 项测试、TypeScript 类型检查和生产 Vite 构建：通过。Node 26 测试使用 `NODE_OPTIONS=--no-experimental-webstorage`。
- `git diff --check` 和保存的历史分页样本/JSON 一致性检查：通过。
