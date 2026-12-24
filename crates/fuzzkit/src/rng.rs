//! Reproducible pseudo-random numbers: SplitMix64.
//!
//! SplitMix64 is the generator of Steele, Lea and Flood, "Fast splittable
//! pseudorandom number generators" (OOPSLA 2014), with the constants of
//! Sebastiano Vigna's public-domain reference `splitmix64.c`. It is small,
//! fast, and fully determined by its seed, which is what a fuzzer needs: the
//! seed printed at the end of a run replays the run. It is not a
//! cryptographic generator and must never be used as one.

use std::time::{SystemTime, UNIX_EPOCH};

/// The SplitMix64 generator. Equal seeds give equal sequences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// A generator that starts from `seed`.
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..n`, every value equally likely; `0` when `n` is `0`.
    ///
    /// Lemire's multiply-and-reject method: no modulo bias.
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        let mut wide = u128::from(self.next_u64()) * u128::from(n);
        let mut low = wide as u64;
        if low < n {
            // 2^64 mod n: the values of `low` below it would make some
            // results more likely than others.
            let threshold = n.wrapping_neg() % n;
            while low < threshold {
                wide = u128::from(self.next_u64()) * u128::from(n);
                low = wide as u64;
            }
        }
        (wide >> 64) as u64
    }

    /// An index in `0..len`, every value equally likely; `0` when `len` is `0`.
    pub fn index(&mut self, len: usize) -> usize {
        // usize is at most 64 bits on every platform Rust supports, and the
        // result is below `len`, so both conversions are lossless.
        self.below(len as u64) as usize
    }

    /// `true` with probability `num / den`; always `false` when `den` is `0`.
    pub fn chance(&mut self, num: u64, den: u64) -> bool {
        den != 0 && self.below(den) < num
    }

    /// One element of `items`, every element equally likely; `None` when
    /// `items` is empty.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        items.get(self.index(items.len()))
    }

    /// One random byte.
    pub fn byte(&mut self) -> u8 {
        (self.next_u64() >> 56) as u8
    }
}

/// A seed taken from the clock and the process id, for runs started without
/// `--seed`. The fuzzer prints it so the run can be repeated.
pub fn time_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5EED);
    let mixed = nanos ^ (u64::from(std::process::id()) << 32);
    // One SplitMix64 step spreads clock values that differ in a few low bits.
    SplitMix64::new(mixed).next_u64()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic() {
        let mut a = SplitMix64::new(42);
        let mut b = SplitMix64::new(42);
        let xs: Vec<u64> = (0..100).map(|_| a.next_u64()).collect();
        let ys: Vec<u64> = (0..100).map(|_| b.next_u64()).collect();
        assert_eq!(xs, ys);
        let mut c = SplitMix64::new(43);
        assert_ne!(xs[0], c.next_u64(), "another seed gives another sequence");
    }

    #[test]
    fn rng_matches_the_reference_sequence() {
        // First outputs of the reference splitmix64.c started with x = 0.
        let mut r = SplitMix64::new(0);
        assert_eq!(r.next_u64(), 0xE220_A839_7B1D_CDAF);
        assert_eq!(r.next_u64(), 0x6E78_9E6A_A1B9_65F4);
        assert_eq!(r.next_u64(), 0x06C4_5D18_8009_454F);
    }

    #[test]
    fn below_stays_in_range() {
        let mut r = SplitMix64::new(7);
        for n in [1_u64, 2, 3, 7, 10, 255, 1000, u64::MAX / 3 + 1, u64::MAX] {
            for _ in 0..2_000 {
                assert!(r.below(n) < n, "below({n}) left its range");
            }
        }
        assert_eq!(r.below(0), 0);
        assert_eq!(r.index(0), 0);
        // Every value of a small range turns up, and roughly evenly.
        let mut counts = [0_u32; 6];
        for _ in 0..60_000 {
            counts[r.index(6)] += 1;
        }
        for (v, c) in counts.iter().enumerate() {
            assert!(
                (9_000..11_000).contains(c),
                "value {v} came {c} times in 60000"
            );
        }
    }

    #[test]
    fn chance_and_pick_behave() {
        let mut r = SplitMix64::new(9);
        assert!(!r.chance(1, 0));
        assert!(!(0..1000).any(|_| r.chance(0, 5)));
        assert!((0..1000).all(|_| r.chance(5, 5)));
        let empty: [u8; 0] = [];
        assert_eq!(r.pick(&empty), None);
        let items = ["a", "b", "c"];
        let mut seen = [false; 3];
        for _ in 0..200 {
            match r.pick(&items) {
                Some(&"a") => seen[0] = true,
                Some(&"b") => seen[1] = true,
                Some(&"c") => seen[2] = true,
                other => unreachable!("pick returned {other:?}"),
            }
        }
        assert_eq!(seen, [true; 3]);
    }

    #[test]
    fn time_seeds_differ_between_calls() {
        // Not a guarantee of the clock, but two seeds taken a moment apart
        // being equal would mean the clock is not read at all.
        let a = time_seed();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = time_seed();
        assert_ne!(a, b);
    }
}
