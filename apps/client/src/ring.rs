//! Fixed-capacity ring buffer: pushing past capacity overwrites the oldest item.

#[derive(Clone, Debug)]
pub struct RingBuffer<T> {
    items: Vec<T>,
    cap: usize,
    /// Index the next push writes to (once full).
    head: usize,
}

impl<T> RingBuffer<T> {
    /// A capacity of 0 is raised to 1.
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            items: Vec::with_capacity(cap),
            cap,
            head: 0,
        }
    }

    #[cfg(test)]
    pub fn capacity(&self) -> usize {
        self.cap
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.head = 0;
    }

    /// Append, returning the evicted oldest item when full.
    pub fn push(&mut self, v: T) -> Option<T> {
        if self.items.len() < self.cap {
            self.items.push(v);
            None
        } else {
            let old = std::mem::replace(&mut self.items[self.head], v);
            self.head = (self.head + 1) % self.cap;
            Some(old)
        }
    }

    /// Most recently pushed item.
    pub fn newest(&self) -> Option<&T> {
        self.iter_newest().next()
    }

    /// Oldest to newest.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> + '_ {
        let (a, b) = self.items.split_at(self.head.min(self.items.len()));
        b.iter().chain(a.iter())
    }

    /// Newest to oldest.
    pub fn iter_newest(&self) -> impl Iterator<Item = &T> + '_ {
        self.iter().rev()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c01_ring_fills_then_overwrites_oldest() {
        let mut r = RingBuffer::new(3);
        assert!(r.is_empty());
        assert_eq!(r.push(1), None);
        assert_eq!(r.push(2), None);
        assert_eq!(r.push(3), None);
        assert_eq!(r.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(r.push(4), Some(1));
        assert_eq!(r.push(5), Some(2));
        assert_eq!(r.len(), 3);
        assert_eq!(r.iter().copied().collect::<Vec<_>>(), [3, 4, 5]);
        assert_eq!(r.iter_newest().copied().collect::<Vec<_>>(), [5, 4, 3]);
        assert_eq!(r.newest(), Some(&5));
    }

    #[test]
    fn c01_ring_wraps_many_times_and_clears() {
        let mut r = RingBuffer::new(4);
        for i in 0..1003 {
            r.push(i);
        }
        assert_eq!(
            r.iter().copied().collect::<Vec<_>>(),
            [999, 1000, 1001, 1002]
        );
        r.clear();
        assert!(r.is_empty());
        assert_eq!(r.newest(), None);
        r.push(7);
        assert_eq!(r.iter().copied().collect::<Vec<_>>(), [7]);
    }

    #[test]
    fn c01_ring_zero_capacity_is_one() {
        let mut r = RingBuffer::new(0);
        assert_eq!(r.capacity(), 1);
        r.push('a');
        assert_eq!(r.push('b'), Some('a'));
        assert_eq!(r.newest(), Some(&'b'));
    }
}
