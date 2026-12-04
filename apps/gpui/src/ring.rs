//! Fixed-capacity ring buffer: pushing past capacity overwrites the oldest item.

#[derive(Clone, Debug)]
pub struct RingBuffer<T> {
    items: Vec<T>,
    cap: usize,
    /// Index of the oldest item once the buffer is full.
    head: usize,
}

impl<T> RingBuffer<T> {
    /// A capacity of 0 is raised to 1.
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            items: Vec::with_capacity(cap.min(4096)),
            cap,
            head: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.cap
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.items.len() == self.cap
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

    /// Oldest to newest.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> {
        let (a, b) = self.items.split_at(self.head);
        b.iter().chain(a.iter())
    }

    /// Newest to oldest.
    pub fn iter_newest(&self) -> impl Iterator<Item = &T> {
        self.iter().rev()
    }

    pub fn newest(&self) -> Option<&T> {
        if self.items.is_empty() {
            None
        } else if self.items.len() < self.cap {
            self.items.last()
        } else {
            Some(&self.items[(self.head + self.cap - 1) % self.cap])
        }
    }

    /// Change capacity, keeping the newest items.
    pub fn resize(&mut self, cap: usize) {
        let cap = cap.max(1);
        if cap == self.cap {
            return;
        }
        let mut items: Vec<T> = Vec::with_capacity(cap.min(4096));
        let (a, b) = {
            let mut v = std::mem::take(&mut self.items);
            let tail = v.split_off(self.head);
            (v, tail)
        };
        items.extend(b);
        items.extend(a);
        let skip = items.len().saturating_sub(cap);
        self.items = items.into_iter().skip(skip).collect();
        self.cap = cap;
        self.head = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g01_ring_overwrites_oldest() {
        let mut r = RingBuffer::new(3);
        assert!(r.is_empty() && r.newest().is_none());
        for i in 0..3 {
            assert_eq!(r.push(i), None);
        }
        assert!(r.is_full());
        assert_eq!(r.push(3), Some(0));
        assert_eq!(r.push(4), Some(1));
        assert_eq!(r.iter().copied().collect::<Vec<_>>(), vec![2, 3, 4]);
        assert_eq!(r.iter_newest().copied().collect::<Vec<_>>(), vec![4, 3, 2]);
        assert_eq!(r.newest(), Some(&4));
        assert_eq!(r.len(), 3);
    }

    #[test]
    fn g01_ring_zero_cap_and_clear() {
        let mut r = RingBuffer::new(0);
        assert_eq!(r.capacity(), 1);
        r.push(7);
        assert_eq!(r.push(8), Some(7));
        r.clear();
        assert!(r.is_empty());
        r.push(9);
        assert_eq!(r.newest(), Some(&9));
    }

    #[test]
    fn g01_ring_resize_keeps_newest() {
        let mut r = RingBuffer::new(4);
        for i in 0..6 {
            r.push(i);
        }
        r.resize(2);
        assert_eq!(r.iter().copied().collect::<Vec<_>>(), vec![4, 5]);
        r.resize(5);
        r.push(6);
        assert_eq!(r.iter().copied().collect::<Vec<_>>(), vec![4, 5, 6]);
        assert_eq!(r.newest(), Some(&6));
    }
}
