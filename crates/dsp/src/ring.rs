// SPDX-License-Identifier: Apache-2.0
//! A queue with one writer and one reader, without locks.

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Puts the counters of the writer and of the reader on separate cache lines.
#[repr(align(128))]
struct Padded(AtomicUsize);

struct Shared<T> {
    buf: Box<[UnsafeCell<MaybeUninit<T>>]>,
    mask: usize,
    head: Padded, // how much has been read in total
    tail: Padded, // how much has been written in total
}

// SAFETY: cells in [head, tail) belong to the reader, the rest to the writer.
// Ownership passes through Release/Acquire on the counters.
unsafe impl<T: Send> Send for Shared<T> {}
unsafe impl<T: Send> Sync for Shared<T> {}

impl<T> Drop for Shared<T> {
    fn drop(&mut self) {
        let mut head = *self.head.0.get_mut();
        let tail = *self.tail.0.get_mut();
        while head != tail {
            // SAFETY: both sides are already dropped, cells [head, tail) are filled.
            unsafe { (*self.buf[head & self.mask].get()).assume_init_drop() };
            head = head.wrapping_add(1);
        }
    }
}

pub struct Producer<T> {
    shared: Arc<Shared<T>>,
    tail: usize,
    head_cache: usize,
}

pub struct Consumer<T> {
    shared: Arc<Shared<T>>,
    head: usize,
    tail_cache: usize,
}

/// Creates a queue. The capacity is rounded up to a power of two.
pub fn ring<T>(capacity: usize) -> (Producer<T>, Consumer<T>) {
    let cap = capacity.max(2).next_power_of_two();
    let shared = Arc::new(Shared {
        buf: (0..cap).map(|_| UnsafeCell::new(MaybeUninit::uninit())).collect(),
        mask: cap - 1,
        head: Padded(AtomicUsize::new(0)),
        tail: Padded(AtomicUsize::new(0)),
    });
    (Producer { shared: shared.clone(), tail: 0, head_cache: 0 }, Consumer { shared, head: 0, tail_cache: 0 })
}

impl<T> Producer<T> {
    pub fn capacity(&self) -> usize {
        self.shared.mask + 1
    }

    /// How many items can be written right now.
    pub fn free(&mut self) -> usize {
        self.head_cache = self.shared.head.0.load(Ordering::Acquire);
        self.capacity() - self.tail.wrapping_sub(self.head_cache)
    }

    /// Gives the item back if there is no room.
    pub fn push(&mut self, value: T) -> Result<(), T> {
        if self.tail.wrapping_sub(self.head_cache) == self.capacity() && self.free() == 0 {
            return Err(value);
        }
        // SAFETY: there is room, so the cell at tail belongs to the writer.
        unsafe { (*self.shared.buf[self.tail & self.shared.mask].get()).write(value) };
        self.tail = self.tail.wrapping_add(1);
        self.shared.tail.0.store(self.tail, Ordering::Release);
        Ok(())
    }

    /// Is the reader still alive?
    pub fn is_connected(&self) -> bool {
        Arc::strong_count(&self.shared) > 1
    }
}

impl<T: Copy> Producer<T> {
    /// Writes as much as fits, returns the number written.
    pub fn push_slice(&mut self, data: &[T]) -> usize {
        let mut free = self.capacity() - self.tail.wrapping_sub(self.head_cache);
        if free < data.len() {
            free = self.free();
        }
        let n = free.min(data.len());
        for (i, &v) in data[..n].iter().enumerate() {
            let at = self.tail.wrapping_add(i) & self.shared.mask;
            // SAFETY: n is not more than the free room.
            unsafe { (*self.shared.buf[at].get()).write(v) };
        }
        self.tail = self.tail.wrapping_add(n);
        self.shared.tail.0.store(self.tail, Ordering::Release);
        n
    }
}

impl<T> Consumer<T> {
    pub fn capacity(&self) -> usize {
        self.shared.mask + 1
    }

    /// How many items are ready to be read.
    pub fn len(&mut self) -> usize {
        self.tail_cache = self.shared.tail.0.load(Ordering::Acquire);
        self.tail_cache.wrapping_sub(self.head)
    }

    pub fn is_empty(&mut self) -> bool {
        self.len() == 0
    }

    pub fn pop(&mut self) -> Option<T> {
        if self.tail_cache == self.head && self.is_empty() {
            return None;
        }
        // SAFETY: the cell at head is filled and belongs to the reader.
        let v = unsafe { (*self.shared.buf[self.head & self.shared.mask].get()).assume_init_read() };
        self.head = self.head.wrapping_add(1);
        self.shared.head.0.store(self.head, Ordering::Release);
        Some(v)
    }

    /// Is the writer still alive?
    pub fn is_connected(&self) -> bool {
        Arc::strong_count(&self.shared) > 1
    }
}

impl<T: Copy> Consumer<T> {
    /// Reads what there is, returns the number read.
    pub fn pop_slice(&mut self, out: &mut [T]) -> usize {
        let mut ready = self.tail_cache.wrapping_sub(self.head);
        if ready < out.len() {
            ready = self.len();
        }
        let n = ready.min(out.len());
        for (i, o) in out[..n].iter_mut().enumerate() {
            let at = self.head.wrapping_add(i) & self.shared.mask;
            // SAFETY: n is not more than the number of ready items.
            *o = unsafe { (*self.shared.buf[at].get()).assume_init_read() };
        }
        self.head = self.head.wrapping_add(n);
        self.shared.head.0.store(self.head, Ordering::Release);
        n
    }

    /// Throws away up to `n` items.
    pub fn skip(&mut self, n: usize) -> usize {
        let n = n.min(self.len());
        self.head = self.head.wrapping_add(n);
        self.shared.head.0.store(self.head, Ordering::Release);
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_wrap_around() {
        let (mut tx, mut rx) = ring::<u32>(8);
        let mut next = 0u32;
        let mut expect = 0u32;
        for step in 0..200 {
            let data: Vec<u32> = (0..(step % 7)).map(|i| next + i).collect();
            next += tx.push_slice(&data) as u32;
            let mut out = [0u32; 5];
            let n = rx.pop_slice(&mut out);
            for v in &out[..n] {
                assert_eq!(*v, expect);
                expect += 1;
            }
        }
        assert!(expect > 100);
    }

    #[test]
    fn full_ring_returns_value_and_drop_frees_rest() {
        let item = Arc::new(());
        let (mut tx, mut rx) = ring::<Arc<()>>(4);
        for _ in 0..4 {
            tx.push(item.clone()).unwrap();
        }
        assert!(tx.push(item.clone()).is_err());
        drop(rx.pop());
        assert_eq!(Arc::strong_count(&item), 4);
        drop((tx, rx));
        assert_eq!(Arc::strong_count(&item), 1);
    }

    #[test]
    fn threads_keep_order() {
        let (mut tx, mut rx) = ring::<usize>(256);
        const N: usize = 200_000;
        let writer = std::thread::spawn(move || {
            let mut i = 0;
            while i < N {
                match tx.push(i) {
                    Ok(()) => i += 1,
                    Err(_) => std::thread::yield_now(),
                }
            }
        });
        let mut i = 0;
        while i < N {
            match rx.pop() {
                Some(v) => {
                    assert_eq!(v, i);
                    i += 1;
                }
                None => std::thread::yield_now(),
            }
        }
        writer.join().unwrap();
    }
}
