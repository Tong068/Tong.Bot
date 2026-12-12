# Release 构建缓存优化与实测

目标命令保持不变：

```sh
cargo build --locked --release -p tong-server -p tong-media-tool
```

**本次没有达到整体 100 倍加速。** 不把缓存首次填充与无改动复建混算，也不通过降低发布优化、忽略源码变化或改锁文件来凑倍数。

## 修改

- `.cargo/config.toml` 将中间产物放到 `{cargo-cache-home}/tong-bot-build/{workspace-path-hash}`。Cargo 1.97.1 已验证支持该稳定配置，workspace hash 隔离不同仓库。
- 本机源码在 WSL 的 `/mnt/d`，Cargo home 在 Linux ext4。fingerprint、生成源码和对象文件不再写到 Windows 挂载盘；最终二进制仍位于 `target/release`，打包路径不变。
- 原目录日志出现整秒参考时间戳与带亚秒精度的生成文件时间戳比较，导致 `silk-codec/web_atoms/encoding_rs` 等未改动依赖额外重编译。迁移中间目录避免这个问题，并减少挂载盘上的缓存检查。
- 未修改 Cargo.toml 的 release profile、Rust flags、依赖或业务代码。ThinLTO 和 strip 保留。
- GitHub native job 显式设置 `CARGO_BUILD_BUILD_DIR=target`：原生 runner 不需要绕开挂载盘，继续使用现有 rust-cache 与打包目录。本轮未运行远程 CI，也未修改 Docker 构建。

## 结果

WSL/Linux、x86_64、Rust 1.97.1、16 个逻辑 CPU。每组稳定复建先预热一次，再各运行五次，全部测量样本均未重编译。墙钟时间含 cargo 子进程启动，不含 wsl.exe 启动。原目录组通过 `--config` 恢复旧 build-dir，其余构建参数一致。

| 场景 | 原目录 | 原生中间缓存 | 加速 |
| --- | ---: | ---: | ---: |
| 预热后的无改动复建（五次中位数） | 5.484 s | 1.922 s | **2.85 倍** |
| 中间缓存首次填充（各一次，带 --timings） | 123.863 s | 103.001 s | **1.20 倍** |

初步测量曾出现 57.75 s 的无改动额外重编译，随后命中为 3.24/2.97 s；原生缓存另一次五样本中位数为 0.99 s。环境与挂载盘延迟有波动，正式结论使用上述等量样本，不挑最快结果。

首次填充不是冷机器测试：保留了 registry 和 OS 文件缓存。真实源码改动后的重编译加速未测量；优化、代码生成和链接仍需实际执行，不能承诺每次首次构建都秒级完成。

完整样本、测量方法和 SHA-256 见 [基准数据](benchmarks/release-build-cache.json)。两份 release 二进制迁移前后的大小与 SHA-256 **完全相同**，本次加速不以改变发布产物为代价。

## 验证与使用

- 指定 release 构建成功，最终产物目录保持不变。
- `tong-server --help` 成功；tong-media-tool 的真实 encode/decode 通过，962 B PCM 输入解码为预期 1920 B。媒体工具不提供 --help。
- 隔离 crate 验证首次编译、无改动 cache hit、源码 v1→v2 必须重编译，以及重编译后再次命中。未改动生产源码，只清理该临时 fixture 的缓存。
- TOML 解析及 CI 环境覆盖的本地等效验证通过。未部署、未连接真实 QQ，未删除原来的 target 或修改全局 Cargo 配置。

复现旧目录与新目录：

```sh
# 旧布局对照，不要与正常构建并发运行。
cargo --config 'build.build-dir="{workspace-root}/target"' build --locked --release -p tong-server -p tong-media-tool
# 正常构建自动使用原生中间缓存。
cargo build --locked --release -p tong-server -p tong-media-tool
# 独立缓存正确性测试，临时目录放在会话 scratch 或自行指定的临时根目录。
python3 scripts/verify-build-cache.py --scratch-dir /path/to/scratch
```

如果 CARGO_HOME 也放在 Windows 挂载盘，可将 CARGO_BUILD_BUILD_DIR 指向 Linux 原生目录并保留 workspace hash。不要日常执行 cargo clean，它会丢弃缓存。更换工具链、目标或 features 引起重编译是正确行为，不应绕过。

最后单次正常构建的 Cargo 报告耗时为 3.25 s（无重编译），再次显示 WSL/挂载盘延迟波动。上表是该轮等量对照实测结果，不保证每一次调用都有相同倍数。
