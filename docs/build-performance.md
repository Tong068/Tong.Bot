# Release 构建缓存优化

```sh
# 原地更新同一个构建目录，默认使用一个 Cargo 任务。
git pull --ff-only && node scripts/build-production.mjs
# 如果生产服务仍有足够资源，可先试两个任务。二选一即可。
git pull --ff-only && CARGO_BUILD_JOBS=2 node scripts/build-production.mjs
```

- 网页和 Rust 顺序构建，避免两者同时占用内存。首次运行、Node 版本或依赖清单变化等情况下，脚本执行 `npm ci --ignore-scripts --include=dev`，需要可用的 npm 缓存或网络。请使用独立的构建目录，不要在同一个目录并发发布。
- 网页缓存记录在 `web/node_modules/.cache/tong-production/`，不会发布到静态目录。校验 `web/` 下的文件名及内容（排除依赖、构建输出、覆盖率和测试结果目录）、脚本、`VITE_*`、`NODE_ENV` 和 `web/dist` 全部产物。仅修改后端时可跳过 TypeScript 和 Vite；网页改动或产物损坏时重新运行 `npm run build --prefix web`，仍检查类型、生成 `.br` 和 `.gz`。如需强制重打网页，删除 `web/node_modules/.cache/tong-production/web` 这一标记即可。
- 两个 Rust 包始终由 `cargo build --locked --release` 校验，保留 ThinLTO、strip 和原输出路径。保持构建用户、仓库路径、`CARGO_HOME` 及工具链稳定；不要在每次拉取后清理缓存。提高 `CARGO_BUILD_JOBS` 会占用更多 CPU 和内存，应以服务器空闲资源和容器限额为准；资源紧张时保留 `1`。

## 既有 Cargo 中间缓存基准

下文为独立的缓存目录对比，目标命令保持不变：

```sh
cargo build --locked --release -p tong-server -p tong-media-tool
```

### 验证与使用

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
