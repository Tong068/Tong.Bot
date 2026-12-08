//! Deterministic Rust heap measurements; excludes allocator/OS and SQLite C heaps.
//! cargo run --locked -p tong-runtime --example memory_profile
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
use tong_runtime::{
    Events,
    core::{
        codec::{bytes as b, uint as u},
        contacts, message,
    },
};

struct Meter;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);
fn allocated(size: usize) {
    let live = LIVE.fetch_add(size, Relaxed) + size;
    PEAK.fetch_max(live, Relaxed);
    TOTAL.fetch_add(size, Relaxed);
    COUNT.fetch_add(1, Relaxed);
}
// SAFETY: each operation delegates the same pointer/layout to System and only
// updates allocation-free atomics after a successful allocation.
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
        let next = unsafe { System.realloc(ptr, layout, size) };
        if !next.is_null() {
            LIVE.fetch_sub(layout.size(), Relaxed);
            allocated(size);
        }
        next
    }
}
#[global_allocator]
static ALLOCATOR: Meter = Meter;

fn measure<T>(name: &str, work: impl FnOnce() -> T) {
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    TOTAL.store(0, Relaxed);
    COUNT.store(0, Relaxed);
    let result = black_box(work());
    let peak = PEAK.load(Relaxed) - before;
    let retained = LIVE.load(Relaxed).saturating_sub(before);
    let total = TOTAL.load(Relaxed);
    let count = COUNT.load(Relaxed);
    println!("{name}: peak={peak} retained={retained} allocated={total} allocations={count}");
    drop(result);
}

fn main() {
    println!("Rust requested heap bytes; inputs built outside measurement; single thread");
    let large = vec![b'x'; 4 * 1024 * 1024];
    measure("encode_blob_4MiB", || b(1, black_box(&large)));
    let mut rows = u(1, 123);
    for id in 1..=300 {
        rows.extend(b(
            2,
            [
                b(1, [u(4, id), b(2, "u_fixture")].concat()),
                b(10, "n".repeat(256)),
                b(11, b(2, "c".repeat(256))),
                b(17, "t".repeat(256)),
                u(107, 0),
            ]
            .concat(),
        ));
    }
    let page = [u(1, 0xfe7), u(2, 3), b(4, rows)].concat();
    measure("decode_members_300", || {
        contacts::members_page(black_box(&page), 123).unwrap()
    });
    let raw = [
        b(1, [u(1, 23456789), u(5, 12345678)].concat()),
        b(2, [u(1, 166), u(4, 1), u(5, 1), u(6, 100)].concat()),
        b(3, b(1, b(2, b(1, b(1, "x".repeat(65536)))))),
    ]
    .concat();
    measure("decode_text_64KiB", || {
        message::decode(black_box(&raw)).unwrap()
    });
    let events = Events::new();
    // Warm UUID/platform initialization before measuring event paths.
    events.publish("account-metrics", serde_json::json!({}));
    let event = serde_json::json!({"post_type":"message","message":[{"type":"text","data":{"text":"x".repeat(262144)}}]});
    measure("onebot_no_subscribers_256KiB", || {
        events.publish_onebot("123", black_box(event))
    });
    let rejected = serde_json::json!({"text":"x".repeat(65536)});
    measure("reject_event_64KiB", || {
        events.publish("message", black_box(rejected))
    });
}
