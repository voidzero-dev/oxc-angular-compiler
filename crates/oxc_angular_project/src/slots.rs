//! A table that threads can add to while others read it.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{OnceLock, PoisonError, RwLock};

use rustc_hash::FxHashMap;

/// How many slots the first segment has. Each other one has twice as many as the one before.
const FIRST: u32 = 64;
/// Enough segments for all indices of 32 bits.
const SEGMENTS: usize = 27;

/// A slot for each number, made when it is first asked for, that never moves.
///
/// The slots are in segments, which are allocated once. So a slot can be borrowed for as long as
/// the table, and finding one takes no lock: it is two additions and the load of a pointer. This
/// is what a `RwLock<Vec<Arc<T>>>` would otherwise be needed for, with a counter that all threads
/// write to for every read.
#[derive(Debug)]
pub struct Slots<T> {
    segments: [OnceLock<Box<[T]>>; SEGMENTS],
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self { segments: [const { OnceLock::new() }; SEGMENTS] }
    }
}

/// The segment of a slot, and its place there.
fn place(index: u32) -> (usize, usize) {
    // The segments start at 0, 64, 192, 448, ...: each at `FIRST * 2^n - FIRST`.
    let at = u64::from(index) + u64::from(FIRST);
    let segment = at.ilog2() - FIRST.ilog2();
    let place = at - (u64::from(FIRST) << segment);
    (segment as usize, usize::try_from(place).expect("a segment has at most 2^32 slots"))
}

impl<T: Default> Slots<T> {
    /// The slot of a number.
    ///
    /// # Panics
    /// If a segment has more slots than an address has bits for, on a machine of 16 bits.
    pub fn get(&self, index: u32) -> &T {
        let (segment, place) = place(index);
        let slots = self.segments[segment].get_or_init(|| {
            std::iter::repeat_with(T::default).take((FIRST as usize) << segment).collect()
        });
        &slots[place]
    }

    /// The slot of a number, to change it.
    ///
    /// # Panics
    /// Like [`Self::get`].
    pub fn get_mut(&mut self, index: u32) -> &mut T {
        self.get(index);
        let (segment, place) = place(index);
        let slots = self.segments[segment].get_mut().expect("`get` made the segment");
        &mut slots[place]
    }
}

/// Texts that are kept for as long as the table, each once.
///
/// Nearly everything borrows its names from the records of the files. This is for a text that no file
/// has, because it is computed.
#[derive(Debug, Default)]
pub struct Texts {
    places: RwLock<FxHashMap<Box<str>, u32>>,
    texts: Slots<OnceLock<Box<str>>>,
    count: AtomicU32,
}

impl Texts {
    /// The text of the table that is equal to another one.
    pub fn keep(&self, text: &str) -> &str {
        let known = self.places.read().unwrap_or_else(PoisonError::into_inner).get(text).copied();
        let place = known.unwrap_or_else(|| {
            let mut places = self.places.write().unwrap_or_else(PoisonError::into_inner);
            let next = || self.count.fetch_add(1, Ordering::Relaxed);
            *places.entry(text.into()).or_insert_with(next)
        });
        self.texts.get(place).get_or_init(|| text.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::{FIRST, Slots, place};

    #[test]
    fn numbers_the_slots_without_gaps() {
        let mut expected = (0, 0);
        for index in 0..10_000 {
            assert_eq!(place(index), expected, "{index}");
            expected.1 += 1;
            if expected.1 == (FIRST as usize) << expected.0 {
                expected = (expected.0 + 1, 0);
            }
        }
        assert_eq!(place(u32::MAX).0, super::SEGMENTS - 1);
    }

    #[test]
    fn keeps_a_slot_where_it_is() {
        let slots = Slots::<AtomicU32>::default();
        let first = slots.get(3);
        std::thread::scope(|scope| {
            for thread in 0..4 {
                let slots = &slots;
                scope.spawn(move || {
                    for index in 0..1_000 {
                        slots.get(index).fetch_add(thread, Ordering::Relaxed);
                    }
                });
            }
        });
        assert!(std::ptr::eq(first, slots.get(3)));
        assert!((0..1_000).all(|index| slots.get(index).load(Ordering::Relaxed) == 6));
    }
}
