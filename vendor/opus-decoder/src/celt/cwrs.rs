//! CELT combinatorial PVQ pulse decoding (`cwrs.c`) for decode path.
//!
//! hitpad: the original worked out a row of `U(n, k)` for every vector and stepped it back for
//! every dimension, `O(n * k)` twice, in three `Vec`s. Here `U` is a table made by the
//! compiler, as in libopus, and the pulses go to a buffer of the caller.

use crate::entropy::EcDec;

/// The largest vector of CELT: the last band of a 20 ms frame, `(100 - 78) << 3`.
pub(crate) const MAX_PVQ: usize = 176;

/// Rows of the table. `U` is symmetric, and for every pair that fits into 32 bits the smaller
/// number is below 15.
const ROWS: usize = 15;

/// `U(n, k)`: how many vectors of `n` dimensions with `k` pulses do not start with a negative
/// one. Entries that do not fit into 32 bits are never asked for.
static PVQ_U: [[u32; MAX_PVQ + 1]; ROWS] = pvq_u();

const fn pvq_u() -> [[u32; MAX_PVQ + 1]; ROWS] {
    let mut u = [[0u32; MAX_PVQ + 1]; ROWS];
    u[0][0] = 1;
    let mut n = 1;
    while n < ROWS {
        let mut k = 1;
        while k <= MAX_PVQ {
            u[n][k] = u[n - 1][k]
                .wrapping_add(u[n][k - 1])
                .wrapping_add(u[n - 1][k - 1]);
            k += 1;
        }
        n += 1;
    }
    u[0][0] = 0;
    u
}

#[inline(always)]
fn pvq(n: usize, k: usize) -> u32 {
    PVQ_U[n.min(k)][n.max(k)]
}

/// Unrank one PVQ codeword index into the signed pulses of `y`.
fn cwrsi(mut k: usize, mut idx: u32, y: &mut [i32]) {
    let dimensions = y.len();
    for (i, yj) in y.iter_mut().enumerate() {
        let n = dimensions - i;
        let p = pvq(n, k + 1);
        let neg = idx >= p;
        if neg {
            idx = idx.wrapping_sub(p);
        }
        let yk = k;
        let mut cur = pvq(n, k);
        while cur > idx {
            k -= 1;
            cur = pvq(n, k);
        }
        idx = idx.wrapping_sub(cur);
        let val = (yk - k) as i32;
        *yj = if neg { -val } else { val };
    }
}

/// Decode PVQ pulse vector for one band.
///
/// Params: range decoder `dec`, pulse count `k` and the output `pulses`, one for a dimension.
/// Returns: nothing; `pulses` is written over.
pub(crate) fn decode_pulses(dec: &mut EcDec<'_>, k: usize, pulses: &mut [i32]) {
    let n = pulses.len();
    if n == 0 || k == 0 {
        pulses.fill(0);
        return;
    }
    let nc = pvq(n, k).wrapping_add(pvq(n, k + 1));
    let idx = dec.dec_uint(nc.max(2));
    cwrsi(k, idx, pulses);
}

#[cfg(test)]
mod tests {
    use super::{MAX_PVQ, ROWS, cwrsi, pvq};
    use crate::celt::{modes, rate};

    /// Every pair of dimensions and pulses that the mode can ask for.
    fn pairs() -> Vec<(usize, usize)> {
        let mode = modes::mode48000_960_120();
        let mut pairs = Vec::new();
        for lm in 0..5 {
            for band in 0..mode.nb_ebands {
                let n = ((mode.e_bands[band + 1] - mode.e_bands[band]) as usize) << lm >> 1;
                let base = mode.cache.index[lm * mode.nb_ebands + band];
                if base >= 0 && n > 0 {
                    for q in 1..=i32::from(mode.cache.bits[base as usize]) {
                        pairs.push((n, rate::get_pulses(q) as usize));
                    }
                }
            }
        }
        pairs
    }

    #[test]
    fn table_holds_all_that_the_mode_asks_for() {
        // U in u64 by its recurrence, stopping at a number that no longer fits.
        let mut u = vec![[0u64; 2 * MAX_PVQ]; MAX_PVQ + 1];
        u[0][0] = 1;
        for n in 1..=MAX_PVQ {
            for k in 1..2 * MAX_PVQ {
                u[n][k] = (u[n - 1][k] + u[n][k - 1] + u[n - 1][k - 1]).min(1 << 40);
            }
        }
        for (n, k) in pairs() {
            assert!(
                n.max(k + 1) <= MAX_PVQ && n.min(k + 1) < ROWS,
                "n {n}, k {k}"
            );
            assert!(u[n][k] + u[n][k + 1] < 1 << 32, "n {n}, k {k}");
            assert_eq!(u64::from(pvq(n, k)), u[n][k]);
            assert_eq!(u64::from(pvq(n, k + 1)), u[n][k + 1]);
        }
    }

    #[test]
    fn every_index_gives_its_own_vector() {
        for (n, k) in [(1, 3), (2, 5), (3, 4), (4, 3), (6, 2)] {
            let count = pvq(n, k) + pvq(n, k + 1);
            let mut seen = std::collections::BTreeSet::new();
            for idx in 0..count {
                let mut y = vec![0; n];
                cwrsi(k, idx, &mut y);
                assert_eq!(
                    y.iter()
                        .map(|v: &i32| v.unsigned_abs() as usize)
                        .sum::<usize>(),
                    k
                );
                assert!(seen.insert(y));
            }
        }
    }
}
