// SPDX-License-Identifier: AGPL-3.0-or-later

//! Which pages go side by side in Two pages and Book view. Pairs run 1-2,
//! 3-4… (Book view: the cover alone, then 2-3, 4-5…), but a page drawn as a
//! two-page spread, one wide picture as comics and manga often have, stands
//! alone, and the pairs carry on after it (GitHub #69).

use kitab_core::Spread;

/// A page this much wider for its height than the document's usual page,
/// and wider than tall, is a spread of its own. An all-landscape document
/// (slides) has landscape as its usual page, so its pages still pair.
const SPREAD_ASPECT: f32 = 1.5;

/// Which pages are two-page spreads, from the pages' width-to-height ratios.
pub(super) fn wide(aspects: &[f32]) -> Vec<bool> {
    let usual = median(aspects);
    aspects
        .iter()
        .map(|&a| a.is_finite() && a > 1.0 && a >= usual * SPREAD_ASPECT)
        .collect()
}

/// Each page's row lead (the first page of the row it's in), given which
/// pages are spreads (`wide`).
pub(super) fn leads(wide: &[bool], spread: Spread) -> Vec<u32> {
    let n = wide.len();
    let mut out: Vec<u32> = (0..n as u32).collect();
    if spread == Spread::Single || n == 0 {
        return out;
    }
    let mut i = if spread == Spread::Book { 1 } else { 0 };
    while i < n {
        if i + 1 < n && !wide[i] && !wide[i + 1] {
            out[i + 1] = i as u32;
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn median(values: &[f32]) -> f32 {
    let mut v: Vec<f32> = values.iter().copied().filter(|a| a.is_finite()).collect();
    if v.is_empty() {
        return 1.0;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: f32 = 0.7; // portrait
    const W: f32 = 1.4; // a two-page spread

    fn leads(aspects: &[f32], spread: Spread) -> Vec<u32> {
        super::leads(&wide(aspects), spread)
    }

    #[test]
    fn pairs_as_before_without_spreads() {
        assert_eq!(leads(&[P; 5], Spread::Two), [0, 0, 2, 2, 4]);
        assert_eq!(leads(&[P; 5], Spread::Book), [0, 1, 1, 3, 3]);
        assert_eq!(leads(&[P; 3], Spread::Single), [0, 1, 2]);
        assert!(leads(&[], Spread::Two).is_empty());
    }

    #[test]
    fn a_spread_stands_alone_and_the_pairs_go_on_after_it() {
        // Pages 1-2, then the spread (3) alone, then 4-5.
        assert_eq!(leads(&[P, P, W, P, P], Spread::Two), [0, 0, 2, 3, 3]);
        // A spread where the second of a pair would be: the first stands
        // alone too, rather than beside a picture twice its width.
        assert_eq!(leads(&[P, W, P, P], Spread::Two), [0, 1, 2, 2]);
        // Book view: the cover alone, 2-3, the spread, then 5-6.
        assert_eq!(leads(&[P, P, P, W, P, P], Spread::Book), [0, 1, 1, 3, 4, 4]);
    }

    #[test]
    fn slides_all_landscape_still_pair() {
        assert_eq!(leads(&[1.33; 4], Spread::Two), [0, 0, 2, 2]);
        assert_eq!(wide(&[P, W, P]), [false, true, false]);
        assert!(wide(&[1.33; 3]).iter().all(|w| !w));
    }
}
