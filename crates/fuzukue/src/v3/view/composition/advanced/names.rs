use super::{Group, Number};
pub(super) fn title(g: Group) -> &'static str {
    match g {
        Group::Methods => tr!("v3-compose-methods"),
        Group::Pages => tr!("v3-compose-tab-pages"),
        Group::Lines => tr!("v3-compose-tab-lines"),
        Group::Hyphens => tr!("v3-compose-tab-hyphens"),
        Group::Native => tr!("v3-compose-tab-native"),
        Group::Floats => tr!("v3-compose-tab-floats"),
    }
}
pub(super) fn caption(n: &Number) -> &'static str {
    match n.key {
        "broken_penalty" => tr!("v3-compose-n-broken-penalty"),
        "club_penalty" => tr!("v3-compose-n-club-penalty"),
        "widow_penalty" => tr!("v3-compose-n-widow-penalty"),
        "display_widow_penalty" => tr!("v3-compose-n-display-widow-penalty"),
        "pretolerance" => tr!("v3-compose-n-pretolerance"),
        "tolerance" => tr!("v3-compose-n-tolerance"),
        "line_penalty" => tr!("v3-compose-n-line-penalty"),
        "hyphen_penalty" => tr!("v3-compose-n-hyphen-penalty"),
        "explicit_hyphen_penalty" => tr!("v3-compose-n-explicit-hyphen-penalty"),
        "relation_penalty" => tr!("v3-compose-n-relation-penalty"),
        "binary_penalty" => tr!("v3-compose-n-binary-penalty"),
        "adjacent_demerits" => tr!("v3-compose-n-adjacent-demerits"),
        "double_hyphen_demerits" => tr!("v3-compose-n-double-hyphen-demerits"),
        "final_hyphen_demerits" => tr!("v3-compose-n-final-hyphen-demerits"),
        "hyphen_limit" => tr!("v3-compose-n-hyphen-limit"),
        "line" => tr!("v3-compose-n-line"),
        "hyphen" => tr!("v3-compose-n-hyphen"),
        "consecutive" => tr!("v3-compose-n-consecutive"),
        "caption_indent" => tr!("v3-compose-n-caption-indent"),
        "above_caption_skip" => tr!("v3-compose-n-above-caption-skip"),
        "below_caption_skip" => tr!("v3-compose-n-below-caption-skip"),
        "in_text_sep" => tr!("v3-compose-n-in-text-sep"),
        "text_float_sep" => tr!("v3-compose-n-text-float-sep"),
        "float_sep" => tr!("v3-compose-n-float-sep"),
        _ => n.key,
    }
}
