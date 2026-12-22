//! A small O(1) least-recently-used cache with an entry cap and an optional weight budget.
//!
//! Entries live in a slab (`Vec<Option<Node>>`) linked into a doubly linked recency list by
//! index, so `get` and `insert` never allocate once the slab has grown to its cap.

use std::collections::HashMap;
use std::hash::Hash;

const NIL: usize = usize::MAX;

struct Node<K, V> {
    key: K,
    value: V,
    weight: usize,
    prev: usize,
    next: usize,
}

/// Hit/miss counters and occupancy of one cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LruStats {
    /// Lookups that found an entry.
    pub hits: u64,
    /// Lookups that found nothing.
    pub misses: u64,
    /// Entries currently stored.
    pub entries: usize,
    /// Sum of the weights of the stored entries.
    pub weight: usize,
}

/// Least-recently-used map. `max_entries` bounds the number of entries and `max_weight` the
/// sum of the per-entry weights given to [`Lru::insert`].
pub(crate) struct Lru<K, V> {
    map: HashMap<K, usize>,
    slots: Vec<Option<Node<K, V>>>,
    free: Vec<usize>,
    /// Most recently used.
    head: usize,
    /// Least recently used.
    tail: usize,
    max_entries: usize,
    max_weight: usize,
    weight: usize,
    hits: u64,
    misses: u64,
}

impl<K: Hash + Eq + Clone, V> Lru<K, V> {
    /// A cache holding at most `max_entries` entries whose weights sum to at most
    /// `max_weight`. A cap of zero is treated as one.
    pub(crate) fn new(max_entries: usize, max_weight: usize) -> Self {
        Self {
            map: HashMap::new(),
            slots: Vec::new(),
            free: Vec::new(),
            head: NIL,
            tail: NIL,
            max_entries: max_entries.max(1),
            max_weight: max_weight.max(1),
            weight: 0,
            hits: 0,
            misses: 0,
        }
    }

    /// Look `key` up and mark it most recently used.
    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        let Some(&idx) = self.map.get(key) else {
            self.misses += 1;
            return None;
        };
        self.hits += 1;
        self.touch(idx);
        self.slots[idx].as_ref().map(|n| &n.value)
    }

    /// Insert or replace `key`. Evicts least recently used entries until both caps hold.
    /// An entry heavier than the whole weight budget is not stored.
    pub(crate) fn insert(&mut self, key: K, value: V, weight: usize) {
        if let Some(idx) = self.map.remove(&key) {
            self.remove_slot(idx);
        }
        if weight > self.max_weight {
            return;
        }
        while !self.map.is_empty()
            && (self.map.len() >= self.max_entries || self.weight + weight > self.max_weight)
        {
            self.evict_lru();
        }
        let node = Node {
            key: key.clone(),
            value,
            weight,
            prev: NIL,
            next: self.head,
        };
        let idx = match self.free.pop() {
            Some(i) => {
                self.slots[i] = Some(node);
                i
            }
            None => {
                self.slots.push(Some(node));
                self.slots.len() - 1
            }
        };
        if self.head != NIL
            && let Some(h) = self.slots[self.head].as_mut()
        {
            h.prev = idx;
        }
        self.head = idx;
        if self.tail == NIL {
            self.tail = idx;
        }
        self.weight += weight;
        self.map.insert(key, idx);
    }

    /// Remove everything (counters are kept).
    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.slots.clear();
        self.free.clear();
        self.head = NIL;
        self.tail = NIL;
        self.weight = 0;
    }

    /// Number of stored entries.
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// Counters and occupancy.
    pub(crate) fn stats(&self) -> LruStats {
        LruStats {
            hits: self.hits,
            misses: self.misses,
            entries: self.map.len(),
            weight: self.weight,
        }
    }

    fn evict_lru(&mut self) {
        let idx = self.tail;
        if idx == NIL {
            return;
        }
        if let Some(node) = self.slots[idx].as_ref() {
            let key = node.key.clone();
            self.map.remove(&key);
        }
        self.remove_slot(idx);
    }

    /// Unlink `idx` and free its slot.
    fn remove_slot(&mut self, idx: usize) {
        self.unlink(idx);
        if let Some(node) = self.slots[idx].take() {
            self.weight -= node.weight;
            self.free.push(idx);
        }
    }

    fn unlink(&mut self, idx: usize) {
        let (prev, next) = match self.slots[idx].as_ref() {
            Some(n) => (n.prev, n.next),
            None => return,
        };
        if prev != NIL {
            if let Some(p) = self.slots[prev].as_mut() {
                p.next = next;
            }
        } else {
            self.head = next;
        }
        if next != NIL {
            if let Some(n) = self.slots[next].as_mut() {
                n.prev = prev;
            }
        } else {
            self.tail = prev;
        }
        if let Some(n) = self.slots[idx].as_mut() {
            n.prev = NIL;
            n.next = NIL;
        }
    }

    fn touch(&mut self, idx: usize) {
        if self.head == idx {
            return;
        }
        self.unlink(idx);
        if let Some(n) = self.slots[idx].as_mut() {
            n.next = self.head;
        }
        if self.head != NIL
            && let Some(h) = self.slots[self.head].as_mut()
        {
            h.prev = idx;
        }
        self.head = idx;
        if self.tail == NIL {
            self.tail = idx;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used() {
        let mut lru = Lru::new(2, usize::MAX);
        lru.insert(1, "a", 1);
        lru.insert(2, "b", 1);
        assert_eq!(lru.get(&1), Some(&"a")); // 1 is now most recent
        lru.insert(3, "c", 1); // evicts 2
        assert_eq!(lru.get(&2), None);
        assert_eq!(lru.get(&1), Some(&"a"));
        assert_eq!(lru.get(&3), Some(&"c"));
        assert_eq!(lru.len(), 2);
    }

    #[test]
    fn replace_keeps_single_entry() {
        let mut lru = Lru::new(4, usize::MAX);
        lru.insert("k", 1, 3);
        lru.insert("k", 2, 5);
        assert_eq!(lru.len(), 1);
        assert_eq!(lru.get(&"k"), Some(&2));
        assert_eq!(lru.stats().weight, 5);
    }

    #[test]
    fn weight_budget_evicts() {
        let mut lru = Lru::new(100, 10);
        lru.insert(1, (), 4);
        lru.insert(2, (), 4);
        lru.insert(3, (), 4); // 12 > 10: evicts 1
        assert!(lru.get(&1).is_none());
        assert!(lru.get(&2).is_some());
        assert!(lru.get(&3).is_some());
        assert_eq!(lru.stats().weight, 8);
        lru.insert(4, (), 11); // heavier than the budget: not stored, nothing evicted
        assert!(lru.get(&4).is_none());
        assert_eq!(lru.len(), 2);
    }

    #[test]
    fn stats_and_clear() {
        let mut lru = Lru::new(3, usize::MAX);
        lru.insert(1, 1, 1);
        let _ = lru.get(&1);
        let _ = lru.get(&9);
        let s = lru.stats();
        assert_eq!((s.hits, s.misses, s.entries), (1, 1, 1));
        lru.clear();
        assert_eq!(lru.len(), 0);
        lru.insert(5, 5, 1);
        assert_eq!(lru.get(&5), Some(&5));
    }

    #[test]
    fn long_churn_stays_consistent() {
        let mut lru = Lru::new(64, usize::MAX);
        for i in 0..10_000u32 {
            lru.insert(i, i * 2, 1);
            if i % 3 == 0 {
                let _ = lru.get(&(i / 2));
            }
            assert!(lru.len() <= 64);
        }
        // The most recent 64 keys that were not evicted by touches are retrievable.
        assert_eq!(lru.get(&9_999), Some(&19_998));
        assert_eq!(lru.slots.iter().filter(|s| s.is_some()).count(), lru.len());
    }
}
