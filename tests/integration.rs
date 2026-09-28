// Integration tests driving flashvault's public cache API as a downstream
// consumer would: build a Cache over an injectable Clock, then exercise
// put/get/remove, LRU eviction, TTL expiry, and the live Stats.

use std::rc::Rc;

use flashvault::{Cache, Clock, Stats, TestClock};

// A Clock we can still advance after it has been moved into the Cache.
struct SharedClock(Rc<TestClock>);
impl Clock for SharedClock {
    fn now_millis(&self) -> u64 {
        self.0.now_millis()
    }
}

fn cache_with_clock(cap: usize) -> (Cache<String, SharedClock>, Rc<TestClock>) {
    let clock = Rc::new(TestClock::new(0));
    (Cache::new(cap, SharedClock(clock.clone())), clock)
}

fn simple(cap: usize) -> Cache<String, TestClock> {
    Cache::new(cap, TestClock::new(0))
}

#[test]
fn put_then_get_round_trip() {
    let mut c = simple(4);
    c.put("k".into(), "v".into(), None);
    assert_eq!(c.get("k"), Some("v".to_string()));
    assert_eq!(c.len(), 1);
    assert!(!c.is_empty());
    assert_eq!(c.capacity(), 4);
}

#[test]
fn lru_evicts_the_least_recently_used_and_reports_it() {
    let mut c = simple(2);
    c.put("a".into(), "1".into(), None);
    c.put("b".into(), "2".into(), None);
    c.put("c".into(), "3".into(), None); // evicts a (LRU)

    assert_eq!(c.get("a"), None);
    assert_eq!(c.get("b"), Some("2".to_string()));
    assert_eq!(c.get("c"), Some("3".to_string()));
    assert_eq!(c.len(), 2);
    assert_eq!(c.stats().evictions, 1);
}

#[test]
fn get_refreshes_recency_so_the_touched_key_survives() {
    let mut c = simple(2);
    c.put("a".into(), "1".into(), None);
    c.put("b".into(), "2".into(), None);
    assert_eq!(c.get("a"), Some("1".to_string())); // a now MRU
    c.put("c".into(), "3".into(), None); // evicts b, not a
    assert_eq!(c.get("b"), None);
    assert_eq!(c.get("a"), Some("1".to_string()));
}

#[test]
fn keys_by_recency_lists_most_recent_first() {
    let mut c = simple(3);
    c.put("a".into(), "1".into(), None);
    c.put("b".into(), "2".into(), None);
    c.put("c".into(), "3".into(), None);
    // Touch a so it becomes MRU.
    let _ = c.get("a");
    assert_eq!(c.keys_by_recency(), vec!["a", "c", "b"]);
}

#[test]
fn ttl_expiry_is_exact_at_the_boundary() {
    let (mut c, clock) = cache_with_clock(10);
    c.put("k".into(), "v".into(), Some(1_000)); // expires_at = 1000

    clock.set(999);
    assert_eq!(c.get("k"), Some("v".to_string()), "still live 1ms before expiry");

    clock.set(1_000);
    assert_eq!(c.get("k"), None, "expired exactly at now >= expires_at");
    assert_eq!(c.len(), 0, "expired entry is removed, not merely hidden");

    let s = c.stats();
    assert_eq!(s.expirations, 1);
    // one live hit at 999, one expired miss at 1000
    assert_eq!(s.hits, 1);
    assert_eq!(s.misses, 1);
}

#[test]
fn none_ttl_never_expires() {
    let (mut c, clock) = cache_with_clock(10);
    c.put("k".into(), "v".into(), None);
    clock.advance(u64::MAX / 2);
    assert_eq!(c.get("k"), Some("v".to_string()));
    assert_eq!(c.stats().expirations, 0);
}

#[test]
fn zero_capacity_stores_nothing_and_never_panics() {
    let mut c = simple(0);
    c.put("a".into(), "1".into(), None);
    assert_eq!(c.get("a"), None);
    assert_eq!(c.len(), 0);
    assert!(c.is_empty());
}

#[test]
fn size_never_exceeds_capacity_under_heavy_churn() {
    let mut c = simple(3);
    for i in 0..1_000 {
        c.put(format!("k{i}"), format!("v{i}"), None);
        assert!(c.len() <= c.capacity(), "len must stay within capacity");
    }
    assert_eq!(c.len(), 3);
    // Only the last three inserted keys remain.
    assert_eq!(c.keys_by_recency(), vec!["k999", "k998", "k997"]);
}

#[test]
fn overwrite_updates_value_without_growing_and_refreshes_recency() {
    let mut c = simple(2);
    c.put("a".into(), "1".into(), None);
    c.put("b".into(), "2".into(), None);
    c.put("a".into(), "99".into(), None); // overwrite a -> a becomes MRU
    assert_eq!(c.len(), 2);
    assert_eq!(c.get("a"), Some("99".to_string()));
    c.put("c".into(), "3".into(), None); // should evict b, since a is MRU
    assert_eq!(c.get("b"), None);
    assert_eq!(c.get("a"), Some("99".to_string()));
}

#[test]
fn remove_deletes_regardless_of_ttl_and_reports_presence() {
    let mut c = simple(4);
    c.put("a".into(), "1".into(), Some(1_000_000));
    assert!(c.remove("a"), "removing a present key returns true");
    assert!(!c.remove("a"), "removing an absent key returns false");
    assert_eq!(c.get("a"), None);
}

#[test]
fn clear_empties_the_cache() {
    let mut c = simple(4);
    c.put("a".into(), "1".into(), None);
    c.put("b".into(), "2".into(), None);
    c.clear();
    assert!(c.is_empty());
    assert_eq!(c.len(), 0);
    assert!(c.keys_by_recency().is_empty());
    // Cache is still usable after clearing.
    c.put("z".into(), "9".into(), None);
    assert_eq!(c.get("z"), Some("9".to_string()));
}

#[test]
fn stats_and_hit_rate_reflect_a_known_sequence() {
    let mut c = simple(4);
    c.put("a".into(), "1".into(), None);
    assert_eq!(c.get("a"), Some("1".to_string())); // hit
    assert_eq!(c.get("a"), Some("1".to_string())); // hit
    assert_eq!(c.get("a"), Some("1".to_string())); // hit
    assert_eq!(c.get("miss"), None); // miss

    let s: Stats = c.stats();
    assert_eq!(s.hits, 3);
    assert_eq!(s.misses, 1);
    assert_eq!(s.size, 1);
    assert!((s.hit_rate() - 0.75).abs() < 1e-9);

    // A brand-new cache reports a 0.0 hit rate rather than dividing by zero.
    assert_eq!(simple(1).stats().hit_rate(), 0.0);
}
