//! Shrinking a failing input: delta debugging (ddmin).
//!
//! Zeller and Hildebrandt's ddmin ("Simplifying and Isolating
//! Failure-Inducing Input", IEEE TSE 28(2), 2002): split the input into `n`
//! chunks, keep a chunk alone or drop it while the input still fails, and
//! split finer when neither helps. The caller chooses the units (lines,
//! tokens, bytes) and calls [`ddmin`] once per level, coarse to fine.

use std::time::{Duration, Instant};

/// How much work one [`ddmin`] call may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// The most candidates `still_fails` is asked about.
    pub max_candidates: usize,
    /// The longest the call runs; checked before each candidate.
    pub max_time: Duration,
}

impl Default for Budget {
    /// 400 candidates or 30 seconds, whichever comes first.
    fn default() -> Self {
        Self {
            max_candidates: 400,
            max_time: Duration::from_secs(30),
        }
    }
}

/// Shrink `units`, which must fail, to a smaller list that still fails.
///
/// `still_fails` answers whether a candidate still shows the same failure.
/// The result is always `units` itself or a candidate `still_fails` accepted;
/// when the budget lasts, it is 1-minimal (removing any one unit makes it
/// pass). The empty list is never tried: test the empty input separately.
pub fn ddmin<T: Clone>(
    units: Vec<T>,
    budget: Budget,
    mut still_fails: impl FnMut(&[T]) -> bool,
) -> Vec<T> {
    let started = Instant::now();
    let mut asked = 0_usize;
    let mut ask = |candidate: &[T]| -> Option<bool> {
        if asked >= budget.max_candidates || started.elapsed() >= budget.max_time {
            return None;
        }
        asked += 1;
        Some(still_fails(candidate))
    };

    let mut current = units;
    let mut n = 2_usize;
    while current.len() >= 2 {
        let chunks = chunk_ranges(current.len(), n);
        let mut reduced = false;

        // Try each chunk alone.
        for r in &chunks {
            let candidate = current
                .get(r.clone())
                .map(<[T]>::to_vec)
                .unwrap_or_default();
            match ask(&candidate) {
                None => return current,
                Some(true) => {
                    current = candidate;
                    n = 2;
                    reduced = true;
                    break;
                }
                Some(false) => {}
            }
        }
        if reduced {
            continue;
        }

        // Try each complement (with two chunks the complements are the
        // chunks just tried).
        if n > 2 {
            for r in &chunks {
                let mut candidate = Vec::with_capacity(current.len() - r.len());
                candidate.extend_from_slice(current.get(..r.start).unwrap_or_default());
                candidate.extend_from_slice(current.get(r.end..).unwrap_or_default());
                match ask(&candidate) {
                    None => return current,
                    Some(true) => {
                        current = candidate;
                        n = (n - 1).max(2);
                        reduced = true;
                        break;
                    }
                    Some(false) => {}
                }
            }
            if reduced {
                continue;
            }
        }

        if n >= current.len() {
            break;
        }
        n = (n * 2).min(current.len());
    }
    current
}

/// `n` contiguous ranges covering `0..len`, sizes differing by at most one.
fn chunk_ranges(len: usize, n: usize) -> Vec<std::ops::Range<usize>> {
    let n = n.clamp(1, len.max(1));
    let base = len / n;
    let extra = len % n;
    let mut out = Vec::with_capacity(n);
    let mut start = 0;
    for i in 0..n {
        let size = base + usize::from(i < extra);
        out.push(start..start + size);
        start += size;
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn ddmin_shrinks_to_the_marker() {
        // One marker byte.
        let input = b"aaaaaaaaaaaaaaaaaaaaXbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_vec();
        let out = ddmin(input, Budget::default(), |c| c.contains(&b'X'));
        assert_eq!(out, b"X");

        // Two markers far apart: both must stay, nothing else.
        let input = b"some text X more text and more Y the end".to_vec();
        let out = ddmin(input, Budget::default(), |c| {
            c.contains(&b'X') && c.contains(&b'Y')
        });
        assert_eq!(out, b"XY");

        // Order matters to the predicate: "X before Y".
        let lines: Vec<&str> = vec!["a", "X", "b", "c", "Y", "d", "e"];
        let out = ddmin(lines, Budget::default(), |c| {
            let x = c.iter().position(|l| *l == "X");
            let y = c.iter().position(|l| *l == "Y");
            matches!((x, y), (Some(x), Some(y)) if x < y)
        });
        assert_eq!(out, ["X", "Y"]);
    }

    #[test]
    fn ddmin_result_is_one_minimal() {
        // Fails when at least three of the five markers are present.
        let input: Vec<u32> = (0..40).collect();
        let markers = [3_u32, 11, 19, 27, 35];
        let fails = |c: &[u32]| markers.iter().filter(|m| c.contains(m)).count() >= 3;
        let out = ddmin(input, Budget::default(), fails);
        assert!(fails(&out));
        assert_eq!(out.len(), 3);
        for i in 0..out.len() {
            let mut fewer = out.clone();
            fewer.remove(i);
            assert!(!fails(&fewer), "dropping {} still fails", out[i]);
        }
    }

    #[test]
    fn ddmin_respects_its_budget() {
        // Every even number must stay: shrinking needs many candidates.
        let input: Vec<u32> = (0..1000).collect();
        let fails = |c: &[u32]| (0..1000).step_by(2).all(|e| c.contains(&e));
        let mut asked = 0;
        let out = ddmin(
            input.clone(),
            Budget {
                max_candidates: 10,
                max_time: Duration::from_secs(30),
            },
            |c| {
                asked += 1;
                fails(c)
            },
        );
        assert_eq!(asked, 10, "asked more or fewer candidates than the budget");
        assert!(fails(&out), "the result must still fail");

        // No time: nothing is asked, the input comes back as it was.
        let mut asked = 0;
        let out = ddmin(
            input.clone(),
            Budget {
                max_candidates: 400,
                max_time: Duration::ZERO,
            },
            |_| {
                asked += 1;
                true
            },
        );
        assert_eq!(asked, 0);
        assert_eq!(out, input);
    }

    #[test]
    fn ddmin_leaves_tiny_inputs_alone() {
        let out = ddmin(vec![7_u8], Budget::default(), |_| panic!("not asked"));
        assert_eq!(out, [7]);
        let out: Vec<u8> = ddmin(Vec::new(), Budget::default(), |_| panic!("not asked"));
        assert!(out.is_empty());
    }

    #[test]
    fn chunks_cover_evenly() {
        assert_eq!(chunk_ranges(10, 3), [0..4, 4..7, 7..10]);
        assert_eq!(chunk_ranges(2, 2), [0..1, 1..2]);
        assert_eq!(chunk_ranges(3, 8), [0..1, 1..2, 2..3]);
    }
}
