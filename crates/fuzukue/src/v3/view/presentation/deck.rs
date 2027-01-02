//! Page numbers include reveals. The overview and rehearsal clock use the
//! logical slide numbers supplied by the compositor, even for generated decks.
use std::{
    ops::Range,
    time::{Duration, Instant},
};

pub(super) const BATCH: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Move {
    First,
    Last,
    Forward,
    Backward,
    NextSlide,
    PreviousSlide,
    Select(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Image {
    Full(usize),
    Thumb(usize),
}

impl Image {
    pub fn page(self) -> usize {
        match self {
            Self::Full(p) | Self::Thumb(p) => p,
        }
    }
    pub fn width(self) -> u32 {
        match self {
            Self::Full(_) => 2160,
            Self::Thumb(_) => 480,
        }
    }
}

pub(super) struct Deck {
    pub slides: Vec<Range<usize>>,
    pub page: usize,
    pub target: usize,
    pub grid: Option<usize>,
    pub clock: Clock,
    pub jump: String,
}

impl Deck {
    // Ranges are already checked for continuity by paper::engine.
    pub fn new(slides: Vec<Range<usize>>, page: usize) -> Option<Self> {
        if page >= slides.last()?.end {
            return None;
        }
        Some(Self {
            slides,
            page,
            target: page,
            grid: None,
            clock: Clock::default(),
            jump: String::new(),
        })
    }

    pub fn count(&self) -> usize {
        self.slides.last().unwrap().end
    }

    pub fn index(&self, page: usize) -> usize {
        self.slides.partition_point(|s| s.end <= page)
    }

    pub fn navigate(&mut self, movement: Move) {
        self.jump.clear();
        let i = self.index(self.target);
        self.target = match movement {
            Move::First => 0,
            Move::Last => self.count() - 1,
            Move::Forward => (self.target + 1).min(self.count() - 1),
            Move::Backward => self.target.saturating_sub(1),
            Move::PreviousSlide => self.slides[i.saturating_sub(1)].start,
            Move::NextSlide => self.slides.get(i + 1).map_or(self.target, |r| r.start),
            Move::Select(i) => self.slides.get(i).map_or(self.target, |r| r.start),
        };
        self.grid = None;
    }

    // Do not count waiting for a remote page as time spent showing it.
    pub fn present(&mut self, page: usize, now: Instant) {
        if page == self.target && page != self.page {
            if self.index(page) != self.index(self.page) {
                self.clock.leave(self.index(self.page), now);
            }
            self.page = page;
        }
    }

    // A number denotes a slide, never a physical page. An out-of-range
    // entry remains editable and must not fall through to advancing.
    pub fn jump_index(&self) -> Option<usize> {
        let index = self.jump.parse::<usize>().ok()?.checked_sub(1)?;
        (index < self.slides.len()).then_some(index)
    }

    pub fn confirm_jump(&mut self) {
        if let Some(i) = self.jump_index() {
            self.navigate(Move::Select(i));
        }
    }

    pub fn toggle_grid(&mut self) {
        self.jump.clear();
        self.grid = if self.grid.is_none() {
            Some(self.index(self.page) / BATCH * BATCH)
        } else {
            None
        };
    }

    pub fn batch(&self) -> Range<usize> {
        let start = self.grid.unwrap_or(0);
        start..(start + BATCH).min(self.slides.len())
    }

    pub fn browse(&mut self, next: bool) {
        if let Some(start) = self.grid {
            if !next {
                self.grid = Some(start.saturating_sub(BATCH))
            } else if start + BATCH < self.slides.len() {
                self.grid = Some(start + BATCH)
            }
        }
    }

    // Keep an in-flight jump and the actual projected frame distinct.
    // Thumbnails are the complete slide. Selection starts at its first step.
    pub fn wanted(&self) -> Vec<Image> {
        let mut jobs = vec![Image::Full(self.target)];
        if self.page != self.target {
            jobs.push(Image::Full(self.page))
        }
        if self.target + 1 < self.count() {
            jobs.push(Image::Full(self.target + 1))
        }
        if self.grid.is_some() {
            jobs.extend(self.batch().map(|i| Image::Thumb(self.slides[i].end - 1)));
        }
        if self.target > 0 {
            jobs.push(Image::Full(self.target - 1))
        }
        jobs
    }
}

#[derive(Default)]
pub(super) struct Clock {
    since: Option<Instant>,
    total: Duration,
    times: std::collections::HashMap<usize, Duration>,
}

impl Clock {
    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    fn live(&self, now: Instant) -> Duration {
        self.since
            .map_or(Duration::ZERO, |start| now.saturating_duration_since(start))
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.total + self.live(now)
    }

    pub fn time(&self, index: usize, current: usize, now: Instant) -> Duration {
        self.times.get(&index).copied().unwrap_or_default()
            + if index == current {
                self.live(now)
            } else {
                Duration::ZERO
            }
    }

    fn leave(&mut self, index: usize, now: Instant) {
        if self.running() {
            let lap = self.live(now);
            self.total += lap;
            *self.times.entry(index).or_default() += lap;
            self.since = Some(now);
        }
    }

    pub fn toggle(&mut self, index: usize, now: Instant) {
        if self.running() {
            self.leave(index, now);
            self.since = None;
        } else {
            self.since = Some(now);
        }
    }
}

pub(super) fn stamp_time(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn logical_slides_skip_reveals_and_stop_at_the_edges() {
        use Move::*;
        assert!(Deck::new(Vec::new(), 0).is_none());
        assert!(Deck::new(vec![0..2, 2..3], 3).is_none());
        let mut d = Deck::new(vec![0..2, 2..3, 3..6], 0).unwrap();
        for (m, p) in [
            (Backward, 0),
            (Forward, 1),
            (NextSlide, 2),
            (NextSlide, 3),
            (PreviousSlide, 2),
            (Last, 5),
            (Forward, 5),
            (First, 0),
            (Select(2), 3),
            (Select(89), 3),
        ] {
            d.navigate(m);
            assert_eq!(d.target, p);
        }
    }

    #[test]
    fn late_render_cannot_replace_the_requested_frame_or_clear_the_screen() {
        let mut d = Deck::new(vec![0..2, 2..3, 3..6], 0).unwrap();
        d.navigate(Move::Forward);
        d.navigate(Move::Last);
        d.present(1, Instant::now());
        assert_eq!(d.page, 0);
        assert_eq!(d.wanted()[0], Image::Full(5));
        assert!(d.wanted().contains(&Image::Full(0)));
        d.present(5, Instant::now());
        assert_eq!(d.page, 5);
        assert!(!d.wanted().contains(&Image::Full(0)));
    }

    #[test]
    fn overview_is_bounded_and_does_not_project_final_steps() {
        let mut d = Deck::new((0..1001).map(|i| i * 2..i * 2 + 2).collect(), 25).unwrap();
        d.toggle_grid();
        assert_eq!(d.batch(), 12..18);
        assert!(d.wanted().contains(&Image::Thumb(25)));
        assert_eq!(d.wanted().len(), BATCH + 3);
        d.browse(true);
        assert_eq!(d.batch(), 18..24);
        assert_eq!(d.page, 25);
        d.navigate(Move::Select(20));
        assert_eq!(d.target, 40);
        assert!(d.grid.is_none());
    }

    #[test]
    fn number_jump_uses_first_reveal_and_does_not_advance_on_bad_input() {
        let mut d = Deck::new(vec![0..3, 3..5, 5..6], 1).unwrap();
        for invalid in ["0", "4", "9999999999999999999999999999999999"] {
            d.jump = invalid.into();
            d.confirm_jump();
            assert_eq!(d.target, 1);
            assert_eq!(d.jump, invalid);
        }
        d.jump = "02".into();
        d.confirm_jump();
        assert_eq!(d.target, 3);
        assert!(d.jump.is_empty());
    }

    #[test]
    fn timing_merges_steps_and_revisits_but_excludes_breaks() {
        let t = Instant::now();
        let at = |s| t + Duration::from_secs(s);
        let mut d = Deck::new(vec![0..2, 2..3], 0).unwrap();
        d.clock.toggle(0, t);
        d.navigate(Move::Forward);
        d.present(1, at(4));
        d.navigate(Move::Forward);
        d.present(2, at(12));
        d.clock.toggle(1, at(20));
        d.navigate(Move::First);
        d.present(0, at(60));
        d.clock.toggle(0, at(100));
        assert_eq!(stamp_time(d.clock.time(0, 0, at(103))), "00:15");
        assert_eq!(stamp_time(d.clock.time(1, 0, at(103))), "00:08");
        assert_eq!(stamp_time(d.clock.elapsed(at(103))), "00:23");
        assert_eq!(stamp_time(Duration::from_secs(3601)), "60:01");
    }
}
