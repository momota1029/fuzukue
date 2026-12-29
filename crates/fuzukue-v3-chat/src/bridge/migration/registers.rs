//! The import and patch paths must agree on the TeX spelling, the
//! document class default, and what counts as a literal assignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct FloatLength {
    pub name: &'static str,
    pub argument: &'static str,
    pub points: u8,
    /// Class stretch and shrink, in points. An explicit assignment
    /// of the same natural width removes both components.
    pub elastic: Option<(u8, u8)>,
}

pub(super) const FLOAT_LENGTHS: [FloatLength; 6] = [
    FloatLength {
        name: "captionindent",
        argument: "caption_indent",
        points: 36,
        elastic: None,
    },
    FloatLength {
        name: "abovecaptionskip",
        argument: "above_caption_skip",
        points: 12,
        elastic: None,
    },
    FloatLength {
        name: "belowcaptionskip",
        argument: "below_caption_skip",
        points: 12,
        elastic: None,
    },
    FloatLength {
        name: "intextsep",
        argument: "in_text_sep",
        points: 12,
        elastic: Some((6, 4)),
    },
    FloatLength {
        name: "textfloatsep",
        argument: "text_float_sep",
        points: 15,
        elastic: Some((8, 5)),
    },
    FloatLength {
        name: "floatsep",
        argument: "float_sep",
        points: 12,
        elastic: Some((6, 4)),
    },
];

pub(super) fn float_length(name: &str) -> Option<FloatLength> {
    FLOAT_LENGTHS.into_iter().find(|length| length.name == name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Register {
    pub name: &'static str,
    pub argument: &'static str,
    initial: i32,
    min: i32,
    max: i32,
}

impl Register {
    pub fn initial(self, ams: bool) -> i32 {
        if ams && matches!(self.name, "clubpenalty" | "widowpenalty") {
            10_000
        } else {
            self.initial
        }
    }

    pub fn value(self, text: &str) -> Option<i32> {
        text.parse()
            .ok()
            .filter(|n| (self.min..=self.max).contains(n))
    }
}

const fn setting(
    name: &'static str,
    argument: &'static str,
    initial: i32,
    min: i32,
    max: i32,
) -> Register {
    Register {
        name,
        argument,
        initial,
        min,
        max,
    }
}

pub(super) const REGISTERS: &[Register] = &[
    setting("brokenpenalty", "broken_penalty", 10000, -9999, 10000),
    setting("clubpenalty", "club_penalty", 150, -9999, 10000),
    setting("widowpenalty", "widow_penalty", 150, -9999, 10000),
    setting(
        "displaywidowpenalty",
        "display_widow_penalty",
        50,
        -9999,
        10000,
    ),
    setting("pretolerance", "pretolerance", 100, -1, 10000),
    setting("tolerance", "tolerance", 200, 0, 10000),
    setting("linepenalty", "line_penalty", 10, -9999, 10000),
    setting("hyphenpenalty", "hyphen_penalty", 50, -9999, 10000),
    setting(
        "exhyphenpenalty",
        "explicit_hyphen_penalty",
        50,
        -9999,
        10000,
    ),
    setting("relpenalty", "relation_penalty", 500, -9999, 10000),
    setting("binoppenalty", "binary_penalty", 700, -9999, 10000),
    setting(
        "adjdemerits",
        "adjacent_demerits",
        10000,
        -100000000,
        100000000,
    ),
    setting(
        "doublehyphendemerits",
        "double_hyphen_demerits",
        10000,
        -100000000,
        100000000,
    ),
    setting(
        "finalhyphendemerits",
        "final_hyphen_demerits",
        5000,
        -100000000,
        100000000,
    ),
];

pub(super) fn register(name: &str) -> Option<Register> {
    REGISTERS.iter().copied().find(|r| r.name == name)
}
