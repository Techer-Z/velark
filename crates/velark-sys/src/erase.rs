//! Secrets that do not stay behind in memory.
//!
//! The compiler may leave out writes to memory that nobody reads again, so these are
//! volatile. Copies that the compiler made in registers or on the stack are out of reach.
use std::{
    ops::{Deref, DerefMut},
    ptr::write_volatile,
    sync::atomic::{Ordering, compiler_fence},
};

/// Can be overwritten with zeros for good.
pub trait Zeroize {
    fn zeroize(&mut self);
}

macro_rules! numbers {
    ($($t:ty)*) => {$(
        impl Zeroize for $t {
            fn zeroize(&mut self) {
                // SAFETY: `self` is a valid, aligned and exclusive reference.
                unsafe { write_volatile(self, 0) };
                // Keeps the write before what comes next, such as giving the memory back.
                compiler_fence(Ordering::SeqCst);
            }
        }
    )*};
}
numbers!(u8 u32 u64 u128);

impl<T: Zeroize, const N: usize> Zeroize for [T; N] {
    fn zeroize(&mut self) {
        self.iter_mut().for_each(T::zeroize);
    }
}

impl Zeroize for Vec<u8> {
    /// Also reaches what was there before the vector was shortened. Memory that it gave
    /// back while growing is out of reach.
    fn zeroize(&mut self) {
        self.clear();
        for x in self.spare_capacity_mut() {
            // SAFETY: as above, and any byte may be written to memory without a value.
            unsafe { write_volatile(x.as_mut_ptr(), 0) };
        }
        compiler_fence(Ordering::SeqCst);
    }
}

/// Overwrites its content when dropped.
#[derive(Clone, Default)]
pub struct Zeroizing<T: Zeroize>(T);
impl<T: Zeroize> Zeroizing<T> {
    pub fn new(value: T) -> Self {
        Self(value)
    }
}
impl<T: Zeroize> Drop for Zeroizing<T> {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}
impl<T: Zeroize> Deref for Zeroizing<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T: Zeroize> DerefMut for Zeroizing<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}
/// Never shows the content, so that a secret does not end up in a log.
impl<T: Zeroize> std::fmt::Debug for Zeroizing<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Zeroizing(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn everything_is_overwritten() {
        let mut a = [7u64; 5];
        a.zeroize();
        assert_eq!(a, [0; 5]);

        let mut v = vec![7u8; 100];
        v.truncate(10);
        v.zeroize();
        assert!(v.is_empty());
        let capacity = v.capacity();
        // SAFETY: `zeroize` has just given every byte a value.
        unsafe { v.set_len(capacity) };
        assert!(capacity >= 100 && v.iter().all(|&x| x == 0));
    }

    #[test]
    fn dropping_overwrites() {
        #[derive(Clone)]
        struct Told(Rc<Cell<u32>>);
        impl Zeroize for Told {
            fn zeroize(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        let count = Rc::new(Cell::new(0));
        let secret = Zeroizing::new(Told(count.clone()));
        let copy = secret.clone();
        drop(secret);
        assert_eq!(count.get(), 1);
        drop(copy);
        assert_eq!(count.get(), 2);
        assert_eq!(format!("{:?}", Zeroizing::new([1u8; 2])), "Zeroizing(..)");
    }
}
