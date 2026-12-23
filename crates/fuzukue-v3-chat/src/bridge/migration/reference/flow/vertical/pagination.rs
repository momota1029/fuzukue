//! An article can have the right words on each page but a taller table
//! or display. Try nearby breaks before abandoning the matched pages.
use super::*;

struct Item {
    ink: Ink,
    page: usize,
    fixed: bool,
    cell: bool,
    keep_next: bool,
}
#[derive(Clone, Copy)]
struct Break {
    end: usize,
    previous: usize,
    cost: usize,
}

// The search is only for crowded pages. It preserves order, moves a
// line at most one sheet, and never splits a row or a native table.
// Bound both the number of alternative breaks and the ink examined.
fn breaks(items: &[Item], limits: &[i64], top: i64, em: i64) -> Option<Vec<usize>> {
    const RANGE: usize = 24;
    let mut budget = 12_000_000usize;
    let mut history = vec![vec![Break {
        end: 0,
        previous: 0,
        cost: 0,
    }]];
    for (page, &bottom) in limits.iter().enumerate() {
        let expected = items.partition_point(|r| r.page <= page);
        let empty = expected == 0 || items[expected - 1].page != page;
        let (lo, hi) = if page + 1 == limits.len() {
            (items.len(), items.len())
        } else {
            (
                expected.saturating_sub(RANGE),
                (expected + RANGE).min(items.len()),
            )
        };
        let mut choices = vec![None::<Break>; hi - lo + 1];
        for (previous, from) in history.last()?.iter().enumerate() {
            let mut space = Clearance::new(top);
            let mut cost = from.cost;
            if empty && from.end == expected {
                choices[expected - lo] = Some(Break {
                    end: expected,
                    previous,
                    cost,
                });
            }
            for (k, item) in items[from.end..hi].iter().enumerate() {
                if item.page.abs_diff(page) > 1 {
                    break;
                }
                budget = budget.checked_sub(item.ink.len().max(1))?;
                space.add(&item.ink, item.cell, em);
                if space.floor > bottom {
                    break;
                }
                if item.page != page {
                    cost += if item.fixed { 16 } else { 1 };
                }
                let end = from.end + k + 1;
                if end < lo || item.keep_next {
                    continue;
                }
                let choice = &mut choices[end - lo];
                if choice.is_none_or(|prior| cost < prior.cost) {
                    *choice = Some(Break {
                        end,
                        previous,
                        cost,
                    });
                }
            }
        }
        let options: Vec<_> = choices.into_iter().flatten().collect();
        if options.is_empty() {
            return None;
        }
        history.push(options);
    }
    let mut chosen = vec![0; limits.len()];
    let mut at = 0;
    for (end, choices) in chosen.iter_mut().zip(&history[1..]).rev() {
        let step = choices[at];
        *end = step.end;
        at = step.previous;
    }
    Some(chosen)
}

#[test]
fn crowded_pages_move_the_whole_table_or_abandon_the_plan() {
    let line = |page, cell, keep_next| Item {
        ink: BTreeMap::from([(-1, (7000, 3000))]),
        page,
        cell,
        keep_next,
        fixed: !cell,
    };
    let rows = [
        line(0, false, false),
        line(0, true, true),
        line(0, true, false),
        line(1, false, false),
    ];
    assert_eq!(breaks(&rows, &[22000, 32000], 0, 9000), Some(vec![1, 4]));
    assert_eq!(breaks(&rows, &[22000, 22000], 0, 9000), None);
    assert_eq!(breaks(&rows, &[32000, 32000], 0, 9000), Some(vec![3, 4]));
    assert_eq!(breaks(&rows, &[5000, 50000], 0, 9000), None);
}

pub(in super::super) fn paginate(flow: &mut [Line<'_>], d: &Layout, limits: &[i64]) -> Option<()> {
    if flow.chunk_by(|a, b| a.page == b.page).all(|page| {
        let mut space = Clearance::new(d.top);
        let bottom = limits[page[0].page];
        page.iter().all(|r| {
            space.add(&profile(r, d.em), r.p.role() == "Cell", d.em);
            space.floor <= bottom
        })
    }) {
        return Some(());
    }
    let mut budget = 1_500_000usize;
    let mut items = Vec::new();
    for (i, r) in flow.iter().enumerate() {
        let ink = profile(r, d.em);
        budget = budget.checked_sub(ink.len().max(1))?;
        let cell = r.p.role() == "Cell";
        let keep_next = cell
            && flow.get(i + 1).is_some_and(|next| {
                next.p.role() == "Cell" && r.p.at(r.a).page == next.p.at(next.a).page
            });
        items.push(Item {
            ink,
            page: r.page,
            fixed: r.fixed,
            cell,
            keep_next,
        });
    }
    let mut start = 0;
    for (page, end) in breaks(&items, limits, d.top, d.em)?.into_iter().enumerate() {
        for r in &mut flow[start..end] {
            if r.page != page {
                r.page = page;
                r.fixed = false;
                r.y = r.p.at(r.a).y;
            }
        }
        start = end;
    }
    Some(())
}
