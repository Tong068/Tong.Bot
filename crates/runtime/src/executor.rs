//! A small default worker pool for this predominantly network-bound service.
use std::time::Duration;

pub fn build() -> std::io::Result<tokio::runtime::Runtime> {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    // Preserve Tokio's documented explicit override for high-throughput hosts.
    if std::env::var_os("TOKIO_WORKER_THREADS").is_none() {
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        builder.worker_threads(cpus.min(4));
    }
    let runtime = builder
        .enable_all()
        .max_blocking_threads(32)
        .thread_keep_alive(Duration::from_secs(5))
        .build()?;
    crate::memory_maintenance::start(runtime.handle());
    Ok(runtime)
}
