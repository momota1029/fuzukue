//! Anchor long unique substrings first. Bridge short gaps with a bounded
//! longest common subsequence so repetitive matrices have a fixed work limit.
use super::*;
use std::collections::HashMap;

const N: usize = 12;
fn unique(s: &[char]) -> HashMap<&[char], usize> {
    let mut result = HashMap::new();
    for (i, w) in s.windows(N).enumerate() {
        result.entry(w).and_modify(|v| *v = usize::MAX).or_insert(i);
    }
    result
}
fn matches(a: &[char], b: &[char], budget: &mut usize) -> Vec<(usize, usize)> {
    if a == b {
        return (0..a.len()).map(|i| (i, i)).collect();
    }
    let mut seeds = Vec::new();
    let (ua, ub) = (unique(a), unique(b));
    let mut tails: Vec<usize> = vec![];
    let mut last = Vec::new();
    let mut chain = vec![];
    for (i, w) in a.windows(N).enumerate() {
        if ua[w] != i {
            continue;
        }
        let Some(j) = ub.get(w).copied().filter(|j| *j != usize::MAX) else {
            continue;
        };
        let k = tails.partition_point(|x| *x < j);
        let prev = k.checked_sub(1).map(|q| last[q]);
        if k == tails.len() {
            tails.push(j);
            last.push(chain.len())
        } else {
            tails[k] = j;
            last[k] = chain.len()
        }
        chain.push((i, j, prev));
    }
    let mut end = last.last().copied();
    while let Some(k) = end {
        let (i, j, prev) = chain[k];
        if seeds.last().is_none_or(|&(x, y)| i + N <= x && j + N <= y) {
            seeds.push((i, j))
        }
        end = prev;
    }
    let mut out = vec![];
    let (mut x, mut y) = (0, 0);
    for (i, j) in seeds.into_iter().rev().chain([(a.len(), b.len())]) {
        while x < i && y < j && a[x] == b[y] {
            out.push((x, y));
            x += 1;
            y += 1
        }
        let (n, m) = (i - x, j - y);
        if n > 0 && m > 0 && n * m <= (*budget).min(4_000_000) {
            *budget -= n * m;
            let width = m + 1;
            let mut lcs = vec![0u16; (n + 1) * width];
            for u in (0..n).rev() {
                for v in (0..m).rev() {
                    let q = u * width + v;
                    lcs[q] = if a[x + u] == b[y + v] {
                        lcs[q + width + 1] + 1
                    } else {
                        lcs[q + 1].max(lcs[q + width])
                    };
                }
            }
            let (mut u, mut v) = (0, 0);
            while u < n && v < m {
                let q = u * width + v;
                if a[x + u] == b[y + v] {
                    out.push((x + u, y + v));
                    u += 1;
                    v += 1
                } else if lcs[q + 1] > lcs[q + width] {
                    v += 1
                } else {
                    u += 1
                }
            }
        }
        if i < a.len() {
            out.extend((0..N).map(|k| (i + k, j + k)));
        }
        x = i + N;
        y = j + N;
    }
    out
}

pub(super) fn assign(
    ps: &mut [Paragraph],
    pdf: &Reference,
    d: &Layout,
    movable: bool,
) -> Result<(usize, usize)> {
    let slides = !d.steps.is_empty();
    // In a Latin article there may be no Japanese glyphs to anchor.
    // Count prose only: numbers in tables and isolated formula letters
    // must not be enough to opt into a different alignment alphabet.
    let latin = slides || {
        let (mut letters, mut japanese) = (0usize, 0usize);
        for c in ps
            .iter()
            .filter(|p| !matches!(p.role(), "Picture" | "Rule" | "Display" | "Cell" | "Node"))
            .flat_map(|p| &p.chars)
            .filter_map(|g| g.letter(true))
        {
            letters += usize::from(c.is_ascii_alphabetic());
            japanese += usize::from(letter(c, false));
        }
        letters >= N && letters > 4 * japanese
    };
    let band = |page: usize, y: i64| {
        if movable {
            0
        } else if !slides {
            page
        } else {
            page * 3
                + if y < 14000 {
                    0
                } else if y > d.height - 11500 {
                    2
                } else {
                    1
                }
        }
    };
    let mut src = BTreeMap::new();
    let mut dst = BTreeMap::new();
    for (key, p) in ps.iter_mut().enumerate() {
        p.anchors.clear();
        if !slides && matches!(p.role(), "Picture" | "Rule" | "Display") {
            continue;
        }
        for (j, g) in p.chars.iter().enumerate() {
            if let Some(c) = g.letter(latin) {
                let r = p.at(j);
                src.entry(band(r.page, r.y))
                    .or_insert_with(Vec::new)
                    .push((c, key, j));
            }
        }
    }
    for (page, r) in pdf.pages.iter().enumerate() {
        for &(c, x, y, size) in &r.chars {
            if !slides && !(d.top - 500..=d.top + d.depth + d.em).contains(&y) {
                continue;
            }
            if letter(c, latin) {
                dst.entry(band(page, y))
                    .or_insert_with(Vec::new)
                    .push((c, Point { page, x, y, size }));
            }
        }
    }
    let target: usize = dst.values().map(Vec::len).sum();
    // Text anchors don't include math boxes. A PDF does include their
    // scripts. Keep all glyphs in the alignment, but also measure the
    // agreement of the two bodies without the smaller script sizes.
    let body_size = |p: Point| 4 * p.size >= 3 * d.em;
    let full_size = dst
        .values()
        .flatten()
        .filter(|(_, p)| body_size(*p))
        .count();
    let mut full_matches = 0;
    // A long article can drift by two sheets in the middle and still
    // finish on the same page. Keep the tight local band for short works.
    let drift = if movable {
        d.pages.div_ceil(20).clamp(1, 4)
    } else {
        1
    };
    let (mut total, mut matched, mut budget) = (0, 0, 24_000_000);
    for (key, items) in src {
        let body = !slides || key % 3 == 1;
        if body {
            total += items.len()
        }
        let Some(chars) = dst.get(&key) else { continue };
        let a = items.iter().map(|v| v.0).collect::<Vec<_>>();
        let b = chars.iter().map(|v| v.0).collect::<Vec<_>>();
        let pairs = matches(&a, &b, &mut budget);
        for (k, &(u, v)) in pairs.iter().enumerate() {
            let (_, pi, i) = items[u];
            let p = &mut ps[pi];
            let point = chars[v].1;
            let r = p.at(i);
            if r.page.abs_diff(point.page) > drift {
                continue;
            }
            let long = (0..=3).any(|n| {
                k >= n
                    && pairs
                        .get(k + 3 - n)
                        .is_some_and(|&(a, b)| pairs[k - n] == (a - 3, b - 3))
            });
            if slides {
                if (r.y - point.y).abs() > if long { 86000 } else { 36000 }
                    || !long && (p.chars[i].2 - point.x).abs() > 70000
                {
                    continue;
                }
            } else if !movable && (r.y - point.y).abs() > 130000 {
                continue;
            }
            if (p.chars[i].4 - point.size).abs() * 100 > point.size * if slides { 35 } else { 22 } {
                continue;
            }
            p.anchors.insert(i, point);
            if body {
                matched += 1;
                full_matches += usize::from(body_size(point));
            }
        }
    }
    ensure!(
        matched >= 4 && 5 * matched >= 3 * total && (slides || 2 * matched >= target),
        "Insufficient text agreement"
    );
    ensure!(
        d.pages == pdf.pages.len()
            || pagination_agrees(matched, total, target, latin)
            || latin && prose_agrees(matched, total, full_matches, full_size),
        "Different pagination ({matched}/{total}, target {target}, Latin {latin})"
    );
    Ok((matched, total))
}

fn prose_agrees(matched: usize, total: usize, body_matches: usize, body_size: usize) -> bool {
    matched * 10 >= 9 * total && body_matches * 4 >= 3 * total.max(body_size)
}

fn pagination_agrees(matched: usize, total: usize, target: usize, latin: bool) -> bool {
    // Titles, running heads and text inside displays can add Latin
    // characters to the PDF. Always require 90% of the manuscript.
    matched * 10 >= 9 * total
        && if latin {
            matched * 4 >= 3 * target
        } else {
            matched * 10 >= 9 * target
        }
}

#[test]
fn scripts_cannot_stand_in_for_missing_prose() {
    assert!(prose_agrees(97, 100, 90, 120));
    assert!(!prose_agrees(97, 100, 89, 120));
    assert!(!prose_agrees(97, 100, 74, 85));
    assert!(!prose_agrees(89, 100, 80, 90));
}

#[test]
fn page_drift_requires_a_close_match_in_both_directions() {
    assert!(pagination_agrees(90, 100, 120, true));
    assert!(!pagination_agrees(89, 100, 100, true));
    assert!(!pagination_agrees(90, 100, 121, true));
    assert!(!pagination_agrees(90, 100, 101, false));
    assert!(pagination_agrees(90, 100, 100, false));
}

#[test]
fn repeated_text_uses_ordered_nonoverlapping_matches() {
    let a: Vec<_> = "前半これは何度も現れる文章です。これは何度も現れる文章です。後半"
        .chars()
        .collect();
    let b: Vec<_> = "前半これは何度も現れる文章です。別の行。これは何度も現れる文章です。後半"
        .chars()
        .collect();
    let m = matches(&a, &b, &mut 100000);
    assert_eq!(m.len(), a.len());
    assert!(m.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
}
