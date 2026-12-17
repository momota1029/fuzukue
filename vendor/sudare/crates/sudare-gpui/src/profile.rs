//! UI-thread counters for the opt-in headless manuscript harness. No source,
//! entity references or paths survive a sample.
use std::cell::Cell;

#[derive(Clone, Copy, Default, Debug)]
pub struct Counters {
    pub builds: usize,
    pub incremental: usize,
    pub rebuilt: usize,
    pub retained_prefix: usize,
    pub retained_suffix: usize,
    pub preview_builds: usize,
    pub layout_hits: usize,
    pub formula_hits: usize,
    pub formula_misses: usize,
    pub glyph_hits: usize,
    pub glyph_misses: usize,
    pub editable_paints: usize,
    pub rows: usize,
    pub width: f32,
    pub formula_entries: usize,
    pub glyph_entries: usize,
    pub cache_bytes: usize,
}

thread_local! {
    static STATS: Cell<Counters> = Cell::default();
}

pub fn reset() {
    STATS.set(Counters::default());
}

pub fn counters() -> Counters {
    STATS.get()
}

pub(crate) fn record(change: impl FnOnce(&mut Counters)) {
    let mut stats = counters();
    change(&mut stats);
    STATS.set(stats);
}
