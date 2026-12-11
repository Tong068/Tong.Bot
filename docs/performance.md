# 性能优化与实测

本轮检查了 Rust OneBot 历史分页与 Web 实时日志两个随消息数放大的路径。只在其对应的合成基准中观察到接近或超过 100 倍的收益；这不是整个 Bot、线上 QQ 收发或任意负载下的统一保证。此前 SQLite 群序号和本地昵称索引的实测见[历史查询基准](query-performance.md)。原始样本见 [performance-20261211.json](benchmarks/performance-20261211.json)。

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
