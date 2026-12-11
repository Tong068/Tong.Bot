//! cargo run --locked --release -p tong-server --features synthetic-peer --example history_profile
//! Measures the real paging engine, not QQ/SQLite or whole-process RSS.
use serde_json::json;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Instant,
};
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);
struct Meter;
fn allocated(size: usize) {
    PEAK.fetch_max(LIVE.fetch_add(size, Relaxed) + size, Relaxed);
    TOTAL.fetch_add(size, Relaxed);
    COUNT.fetch_add(1, Relaxed);
}
// SAFETY: unchanged pointer/layout operations delegate to System. Accounting
// only uses allocation-free atomics and never reads or modifies the allocation.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            allocated(layout.size());
        }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Relaxed);
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let ptr = unsafe { System.realloc(ptr, layout, size) };
        if !ptr.is_null() {
            LIVE.fetch_sub(layout.size(), Relaxed);
            allocated(size);
        }
        ptr
    }
}
#[global_allocator]
static ALLOCATOR: Meter = Meter;
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let count: u32 = args.first().map_or(200, |s| s.parse().unwrap());
    let bytes: usize = args.get(1).map_or(65536, |s| s.parse().unwrap());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    drop(
        runtime
            .block_on(tong_server::synthetic_history_profile(count, bytes))
            .unwrap(),
    );
    let mut samples = Vec::with_capacity(5);
    for _ in 0..5 {
        let action = tong_server::synthetic_history_profile(count, bytes);
        let baseline = LIVE.load(Relaxed);
        PEAK.store(baseline, Relaxed);
        TOTAL.store(0, Relaxed);
        COUNT.store(0, Relaxed);
        let start = Instant::now();
        let result = runtime.block_on(action).unwrap();
        let elapsed = start.elapsed().as_micros() as u64;
        let allocated = TOTAL.load(Relaxed);
        let allocations = COUNT.load(Relaxed);
        let peak = PEAK.load(Relaxed).saturating_sub(baseline);
        let rows = result["messages"].as_array().unwrap();
        assert_eq!(rows.len(), count as usize);
        for (n, row) in rows.iter().enumerate() {
            assert_eq!(row["message_id"], n + 1);
            assert_eq!(row["message_seq"], n + 1);
            assert_eq!(row["raw_message"].as_str().unwrap(), "x".repeat(bytes));
            assert_eq!(row["message"][0]["data"]["text"], row["raw_message"]);
        }
        assert_eq!(result["partial"], false);
        assert!(result["next_cursor"].is_null());
        samples.push(json!({"elapsed_us":elapsed,"allocated_bytes":allocated,"allocations":allocations,"additional_peak_bytes":peak}));
        drop(result);
    }
    let mut elapsed: Vec<_> = samples
        .iter()
        .map(|v| v["elapsed_us"].as_u64().unwrap())
        .collect();
    let mut allocated: Vec<_> = samples
        .iter()
        .map(|v| v["allocated_bytes"].as_u64().unwrap())
        .collect();
    elapsed.sort_unstable();
    allocated.sort_unstable();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"messages":count,"text_bytes":bytes,
        "warmup_rounds":1,"measured_rounds":5,"median_elapsed_us":elapsed[2],
        "median_allocated_bytes":allocated[2],"samples":samples}))
        .unwrap()
    );
}
