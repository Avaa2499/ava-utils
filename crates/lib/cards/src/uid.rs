/// A fresh unique id for a new component or card.
pub fn new_uid() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    // RandomState is seeded randomly, which keeps ids apart across runs and machines.
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(nanos);
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("{nanos:x}-{:016x}@ava-utils", h.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uids_differ_and_need_no_escaping() {
        let ids: std::collections::HashSet<String> = (0..1000).map(|_| new_uid()).collect();
        assert_eq!(ids.len(), 1000);
        for id in &ids {
            assert!(id.ends_with("@ava-utils"));
            assert_eq!(crate::escape(id), *id);
        }
    }
}
