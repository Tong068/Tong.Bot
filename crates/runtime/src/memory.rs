use serde::Serialize;
use serde_json::Value;
use std::{io, mem::size_of};

/// Count JSON output without allocating an output buffer; stop at the limit.
pub(crate) fn json_fits(value: &impl Serialize, limit: usize) -> bool {
    struct Budget(usize);
    impl io::Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or_else(|| io::Error::other("JSON size limit"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Budget(limit), value).is_ok()
}

/// Conservative retained-size estimate including collection capacity and map
/// node overhead. Used for eviction, not reported as allocator/RSS statistics.
pub(crate) fn json_heap(value: &Value) -> usize {
    match value {
        Value::String(s) => s.capacity(),
        Value::Array(a) => {
            a.capacity() * size_of::<Value>() + a.iter().map(json_heap).sum::<usize>()
        }
        Value::Object(m) => json_map_heap(m),
        _ => 0,
    }
}
pub(crate) fn json_map_heap(map: &serde_json::Map<String, Value>) -> usize {
    // serde_json uses BTreeMap here: a sparsely populated root still allocates
    // a full node. Include node slack rather than charging only live entries.
    let nodes = map.len().div_ceil(5);
    nodes * (11 * size_of::<(String, Value)>() + 16 * size_of::<usize>())
        + map
            .iter()
            .map(|(key, value)| key.capacity() + json_heap(value))
            .sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn json_budget_counts_escaping_unicode_and_exact_boundary() {
        let value = serde_json::json!({"text":"中文\n\"\\\u{0000}"});
        let size = serde_json::to_vec(&value).unwrap().len();
        assert!(json_fits(&value, size));
        assert!(!json_fits(&value, size - 1));
        assert!(!json_fits(&value, 0));
    }
}
