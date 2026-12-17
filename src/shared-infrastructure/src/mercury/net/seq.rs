//! Small utility for safe and checked storage of sequence numbers, as used on network.

use std::cmp::Ordering;
use std::fmt;
use std::ops::{Add, AddAssign, Sub, SubAssign};

/// A sequence number is a special wrapper around a `u32` that has special maximum
/// value and with wrapping by default which avoids overflowing the sequence number
/// while still allowing comparison between two values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Seq(u32);

impl Seq {
    /// Zero constant for this number.
    pub const ZERO: Self = Self(0);

    const SIZE: u32 = 0x1000_0000;
    const MASK: u32 = 0x0FFF_FFFF;

    /// Create a new sequence number, returning none if illegal value.
    #[inline]
    pub const fn new(num: u32) -> Option<Self> {
        if num <= Self::MASK {
            Some(Self(num))
        } else {
            None
        }
    }

    /// Get the underlying real value of this sequence number.
    #[inline]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// Compare this sequence number with another one, this comparison isn't implemented
    /// as standard partial or total ordering because it's isn't transitive, because it
    /// allows comparison of wrapping values, and so the comparison is based on the
    /// difference between the two value, and not there absolute value.
    ///
    /// You must be really careful when using this ordering to sort an array, prefer to
    /// use the underlying `u32` value for comparison.
    #[inline]
    pub const fn wrapping_cmp(self, other: Self) -> Ordering {
        let a = self.0;
        let b = other.0;
        if a == b {
            Ordering::Equal
        } else if (a.wrapping_sub(b) & Self::MASK) > (Self::SIZE / 2) {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    }
}

impl fmt::Display for Seq {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl Default for Seq {
    #[inline]
    fn default() -> Self {
        Self::ZERO
    }
}

fn wrap_sequence(raw: u32) -> Seq {
    Seq(raw & Seq::MASK)
}

impl Add<u32> for Seq {
    type Output = Self;
    #[inline]
    fn add(self, rhs: u32) -> Self::Output {
        wrap_sequence(self.0.wrapping_add(rhs))
    }
}

impl AddAssign<u32> for Seq {
    #[inline]
    fn add_assign(&mut self, rhs: u32) {
        *self = *self + rhs;
    }
}

impl Sub<u32> for Seq {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: u32) -> Self::Output {
        wrap_sequence(self.0.wrapping_sub(rhs))
    }
}

impl SubAssign<u32> for Seq {
    #[inline]
    fn sub_assign(&mut self, rhs: u32) {
        *self = *self - rhs;
    }
}

/// Delta between two sequence numbers.
impl Sub for Seq {
    type Output = u32;
    #[inline]
    fn sub(self, rhs: Self) -> Self::Output {
        (self - rhs.0).get()
    }
}

impl TryFrom<u32> for Seq {
    type Error = ();
    #[inline]
    fn try_from(value: u32) -> Result<Self, Self::Error> {
        Self::new(value).ok_or(())
    }
}

/// An allocator for contiguous sequence numbers.
#[derive(Debug)]
pub struct SeqAlloc {
    next: Seq,
}

impl SeqAlloc {
    #[inline]
    pub const fn new(next: Seq) -> Self {
        Self { next }
    }

    pub(super) fn last_allocated(&self) -> Seq {
        self.next - 1
    }

    #[inline]
    pub fn alloc(&mut self, count: u32) -> Seq {
        let ret = self.next;
        self.next += count;
        ret
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn invalid_value() {
        let receiver = Actor::named("Receiver").who_can(Seq::new);
        assert!(receiver.reads(0).is_some());
        assert!(receiver.reads(0x0FFF_FFFF).is_some());
        assert!(receiver.reads(0x1000_0000).is_none());
    }

    #[test]
    fn ordering() {
        let receiver = Actor::named("Receiver").who_can(Seq::wrapping_cmp);
        const ZERO: Seq = Seq(0);
        const HALF: Seq = Seq(0x0800_0000);
        const FULL: Seq = Seq(0x0FFF_FFFF);

        assert_eq!(ZERO - 1, FULL);

        assert_eq!(
            receiver.asks(|compare| compare(ZERO + 0, ZERO + 1)),
            Ordering::Less
        );
        assert_eq!(
            receiver.asks(|compare| compare(ZERO + 0, ZERO - 1)),
            Ordering::Greater
        );

        assert_eq!(
            receiver.asks(|compare| compare(ZERO + 0, HALF - 1 + 0)),
            Ordering::Less
        );
        assert_eq!(
            receiver.asks(|compare| compare(ZERO + 0, HALF - 1 + 1)),
            Ordering::Greater
        ); // Because we are too far.

        // Check that the limit of less/greater is moving, relative.
        assert_eq!(
            receiver.asks(|compare| compare(ZERO + 1, HALF - 1 + 1)),
            Ordering::Less
        );
        assert_eq!(
            receiver.asks(|compare| compare(ZERO + 1, HALF - 1 + 2)),
            Ordering::Greater
        );
    }
}
