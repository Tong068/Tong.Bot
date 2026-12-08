//! Return free allocator pages after traffic bursts, outside network workers.
pub(crate) fn start(handle: &tokio::runtime::Handle) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    handle.spawn(async {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            let _ = tokio::task::spawn_blocking(|| {
                // SAFETY: glibc's thread-safe allocator operation releases only
                // unused pages; live Rust/SQLite allocations are not moved.
                unsafe {
                    libc::malloc_trim(128 * 1024);
                }
            })
            .await;
        }
    });
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    let _ = handle;
}
