use super::super::{Raster, Tone};
use super::*;
use serde_json::json;

fn page(wrap: bool) -> Page {
    let site = |range, kind, paragraph, left, right, top, bottom| Site {
        range,
        kind,
        paragraph,
        row: paragraph,
        left,
        right,
        top,
        bottom,
    };
    Page {
        commands: vec![],
        slides: Default::default(),
        index: 0,
        count: 2,
        width_pt: 100.,
        height_pt: 100.,
        area: Some(
            serde_json::from_value(json!({
                "left":[0,0], "width":100, "bottom":100, "leading":10, "em":10,
                "columns_at":null, "gutter":0, "wide":[],
                "panels":[
                    {"page":1,"first":8,"end":10,"x":0,"y":0,"width":40,"height":40,"wrap":false},
                    {"page":0,"first":1,"end":3,"x":60,"y":10,"width":40,"height":30,"wrap":wrap}
                ]
            }))
            .unwrap(),
        ),
        features: Default::default(),
        source: "AB!C".into(),
        sites: vec![
            // The enclosing command and the literal share their placement.
            site(0..4, Kind::Embedding, 0, 0., 0.1, 0.1, 0.2),
            site(0..1, Kind::Literal, 0, 0., 0.1, 0.1, 0.2),
            site(1..2, Kind::Literal, 0, 0.1, 0.2, 0.1, 0.2),
            site(2..3, Kind::Embedding, 2, 0.6, 1., 0.3, 0.4),
            site(3..4, Kind::Literal, 3, 0., 0.1, 0.3, 0.4),
        ],
        raster: Raster::new(image::RgbaImage::new(1, 1), Tone::Original),
    }
}

#[test]
fn a_blank_line_survives_composition_and_the_next_broken_edit() {
    use super::super::mapping;
    let mut p = page(false);
    p.area.as_mut().unwrap().panels.clear();
    p.source = "\u{feff}...\r\n\\proof:\r\n    A\r\n    \r\n\r\n    B".into();
    let a = p.source.find('A').unwrap();
    let b = p.source.find('B').unwrap();
    let head = a + "A\r\n    ".len();
    assert_eq!(blank_start(&p.source, head), Some(a + 1));
    assert_eq!(blank_start(&p.source, a + 1), None);
    assert_eq!(blank_start(&p.source, b), None);
    assert_eq!(blank_start("\\proof:\n  \n\n  x", 10), Some(7));
    for next in [0.2, 0.3] {
        p.sites = vec![
            Site {
                range: a..a + 1,
                ..p.sites[0].clone()
            },
            Site {
                range: b..b + 1,
                paragraph: 2,
                row: 2,
                top: next,
                bottom: next + 0.1,
                ..p.sites[1].clone()
            },
        ];
        for site in &mut p.sites {
            site.kind = Kind::Literal;
        }
        let blank = project(&p, p.source.to_string(), head, None).unwrap();
        let stop = blank
            .sites
            .iter()
            .find(|s| s.range == (head..head))
            .unwrap();
        assert!((stop.top - 0.2).abs() < 0.0001);
        assert!(mapping::press(&p.source, &blank.sites, stop.left, 0.25).is_none());
        let later = blank.sites.iter().find(|s| s.range.start == b).unwrap();
        assert!((later.top - 0.3).abs() < 0.0001);
        let mut draft = p.source.to_string();
        draft.insert_str(head, "$式");
        let end = head + "$式".len();
        let edit = project(&p, draft, end, None).unwrap();
        assert!(edit.sites.iter().any(|s| s.range.end == end));
        assert!(edit.sites.iter().any(|s| s.range.start == b + "$式".len()));
    }
}

#[test]
fn unfinished_drawing_keeps_the_raster_and_only_maps_surrounding_text() {
    let mut p = page(true);
    p.source = "前\\drawing(8000, 4000, { draw(circle(pt(2000,2000),400)) })後".into();
    let end = p.source.find('後').unwrap();
    p.sites = vec![
        Site {
            range: 0..3,
            ..p.sites[1].clone()
        },
        Site {
            range: 3..end,
            ..p.sites[0].clone()
        },
        Site {
            range: end..end + 3,
            ..p.sites[4].clone()
        },
    ];
    for radius in ["1000", "", "半径("] {
        let edited = p.source.replace(",400)", &format!(",{radius})"));
        let at = edited.find('後').unwrap();
        let draft = project(&p, edited.clone(), at, None).unwrap();
        assert!(draft.ops.is_empty());
        assert_eq!(draft.sites.len(), 2);
        assert_eq!(&edited[draft.sites[0].range.clone()], "前");
        assert_eq!(&edited[draft.sites[1].range.clone()], "後");
    }
}

#[test]
fn only_the_innermost_command_opens_and_generated_contents_stay_closed() {
    use super::super::spelling;
    let mut p = page(true);
    p.source = r"\proof{前$x$後}".into();
    let start = p.source.find('$').unwrap();
    let embedding = |range| Site {
        kind: Kind::Embedding,
        range,
        ..p.sites[0].clone()
    };
    let outer = embedding(0..p.source.len());
    let math = embedding(start..start + 3);
    let body = Site {
        range: start - 3..start,
        kind: Kind::Literal,
        ..outer.clone()
    };
    let contents = r"\contents()";
    assert!(!spelling::command(contents, &embedding(0..contents.len())));
    p.commands = vec![outer.clone(), math.clone()];
    p.sites = vec![outer, body, math];
    let at = |offset| spelling::at(&p, &p.source, offset..offset, None, false);
    assert!(at(start - 3).is_none());
    assert_eq!(at(start + 1).unwrap().span, start..start + 3);
    assert!(spelling::at(&p, &p.source, start..start + 2, None, false).is_none());
}

#[test]
fn broken_formula_and_a_second_paragraph_keep_current_utf8_offsets() {
    use super::super::{mapping, spelling};
    let mut p = page(true);
    p.area.as_mut().unwrap().panels.clear();
    p.source = "前$x$ 後\r\n# 題\r\n次段".into();
    let site = |token: &str, left: f32, row: usize, kind| {
        let start = p.source.find(token).unwrap();
        Site {
            range: start..start + token.len(),
            kind,
            paragraph: row,
            row,
            left,
            right: left + 0.1,
            top: 0.1 + row as f32 * 0.1,
            bottom: 0.2 + row as f32 * 0.1,
        }
    };
    p.sites = vec![
        site("前", 0., 0, Kind::Literal),
        site("$x$", 0.1, 0, Kind::Embedding),
        site(" ", 0.2, 0, Kind::Literal),
        site("後", 0.3, 0, Kind::Literal),
        site("# 題", 0., 1, Kind::Embedding),
        site("次", 0., 2, Kind::Literal),
        site("段", 0.1, 2, Kind::Literal),
    ];
    p.commands = vec![p.sites[1].clone()];
    assert!(mapping::press(&p.source, &p.sites, 0.25, 0.15).is_none());
    assert!(mapping::press(&p.source, &p.sites, 0.6, 0.15).is_none());
    assert!(mapping::hit(&p.sites, 0.25, 0.15).is_some());
    let open = spelling::at(&p, &p.source, 4..4, None, false).unwrap();
    let broken = "前$x 後\r\n# 題\r\n次段";
    let kept = spelling::at(&p, broken, 5..5, Some(&open), false).unwrap();
    assert_eq!(&broken[kept.span], "$x");
    let at = broken.find("段").unwrap();
    assert!(spelling::at(&p, broken, at..at, Some(&open), false).is_none());
    let plain = project(&p, broken.into(), at, None).unwrap();
    assert!(plain.sites.iter().any(|s| s.range.start == at));

    let edited = "前$x 後\r\n# 題\r\n次の段";
    let cursor = edited.find("段").unwrap();
    let draft = project(&p, edited.into(), cursor, None).unwrap();
    assert!(draft.sites.iter().any(|s| s.kind == Kind::Embedding
        && &edited[s.range.clone()] == "# 題"
        && s.top == p.sites[4].top));
    for token in ["前", "$", "x", "後", "次", "の", "段"] {
        let start = edited.find(token).unwrap();
        assert!(
            draft
                .sites
                .iter()
                .any(|s| s.range == (start..start + token.len())),
            "{token}"
        );
    }
    assert!(draft
        .sites
        .iter()
        .all(|s| edited.get(s.range.clone()).is_some()));
}

#[test]
fn insertion_uses_the_neighboring_glyph_not_the_row_height_or_body_em() {
    let mut page = page(true);
    for site in &mut page.sites[..3] {
        site.bottom = 0.29; // A tall title line with 19 points of ascent + descent.
    }
    let edit = "A和B!C";
    page.area.as_mut().unwrap().glyphs = vec![(10., 24., 16.)];
    let result = project(&page, edit.into(), edit.find('B').unwrap(), None).unwrap();
    let (rect, em, baseline) = result
        .ops
        .iter()
        .find_map(|op| match op {
            Op::Text {
                rect,
                em,
                baseline,
                text,
            } if text == "和" => Some((*rect, *em, *baseline)),
            _ => None,
        })
        .unwrap();
    assert_eq!(em, 0.16);
    assert_eq!(baseline, Some(0.14));
    assert!((rect.bottom - rect.top - 0.19).abs() < 0.0001);
    assert!((rect.right - rect.left - em).abs() < 0.0001);
    assert!((rect.left - 0.14).abs() < 0.0001);
    assert!((result.sites[2].left - (rect.right + 0.04)).abs() < 0.0001);
}

#[test]
fn existing_quarters_are_recomputed_at_the_edit_not_inserted_as_text() {
    // A canvas for 前A後 at 10pt. Both of the first two advances include
    // a trailing quarter em. Keep the actual 7.18pt advance of A.
    let mut p = page(true);
    p.source = "前A後".into();
    let site = |range, left, right| Site {
        range,
        left,
        right,
        ..p.sites[1].clone()
    };
    p.sites = vec![
        site(0..3, 0., 0.125),
        site(3..4, 0.125, 0.2218),
        site(4..7, 0.2218, 0.3218),
    ];
    for (edit, expected) in [
        ("前後", &[0., 0.1][..]),
        ("前7A後", &[0., 0.125, 0.182, 0.2788]),
        ("前あA後", &[0., 0.1, 0.225, 0.3218]),
        ("前 A後", &[0., 0.1, 0.157, 0.2538]),
        ("前。A後", &[0., 0.1, 0.2, 0.2968]),
        ("前Ａ後", &[0., 0.1, 0.2]),
    ] {
        let result = project(&p, edit.into(), edit.find('後').unwrap(), None).unwrap();
        assert_eq!(result.source, edit);
        assert_eq!(result.sites.len(), expected.len());
        for (s, x) in result.sites.iter().zip(expected) {
            assert!((s.left - x).abs() < 0.0001, "{edit} at {x}: {s:?}");
        }
    }
}

#[test]
fn marked_run_has_separate_ink_at_quarters_and_no_space_across_lines() {
    let mut p = page(true);
    let edit = "A和7字B!C";
    let result = project(&p, edit.into(), edit.find('B').unwrap(), None).unwrap();
    let runs = result
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Text { rect, text, .. } => Some((rect, text.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        runs.iter().map(|r| r.1).collect::<Vec<_>>(),
        ["和", "7", "字"]
    );
    for pair in runs.windows(2) {
        assert!((pair[1].0.left - pair[0].0.right - 0.025).abs() < 0.0001);
    }
    for panels in [true, false] {
        let area = p.area.as_mut().unwrap();
        if panels {
            area.panels[1].x = 21;
            area.panels[1].width = 79;
        } else {
            area.panels.clear();
            area.width = 21.;
        }
        // Two 10pt sites fit, but each pair would need another 2.5pt.
        for edit in ["A和B!C", "A\n和B!C"] {
            let result = project(&p, edit.into(), edit.find('B').unwrap(), None).unwrap();
            for (i, site) in result.sites.iter().take(3).enumerate() {
                assert_eq!(site.row, i);
                assert_eq!(site.left, 0.);
                assert!((site.right - 0.1).abs() < 0.0001);
            }
        }
    }
}

#[test]
fn latin_letters_get_their_own_advances_before_the_compositor_returns() {
    let page = page(true);
    let mut widths = [0.57; 128];
    widths[b'W' as usize] = 0.93;
    widths[b'i' as usize] = 0.25;
    let edit = "AWiB!C";
    let result = project_measured(&page, edit.into(), 3, None, &widths).unwrap();
    for (letter, expected) in [("W", 0.093), ("i", 0.025)] {
        let site = result
            .sites
            .iter()
            .find(|s| &edit[s.range.clone()] == letter)
            .unwrap();
        assert!((site.right - site.left - expected).abs() < 0.0001);
    }
}

#[test]
fn fixed_picture_retains_its_pixels_and_source_when_the_next_paragraph_moves() {
    let page = page(true);
    let edited = "AあいうえおB!C";
    let projection = project(&page, edited.into(), edited.find('B').unwrap(), None).unwrap();
    let lookup = |needle: &str| {
        projection
            .sites
            .iter()
            .find(|s| &edited[s.range.clone()] == needle)
            .unwrap()
    };
    assert_eq!(lookup("A").kind, Kind::Literal);
    assert_eq!(lookup("B").top, 0.2);
    assert_eq!(lookup("!").top, 0.3);
    assert_eq!(lookup("C").top, 0.4);
    let panels = Panels::on(&page, page.area.as_ref().unwrap(), 0).unwrap();
    let check = |rect: Rect| assert!(!panels.intersects(rect), "paint over panel: {rect:?}");
    for op in projection.ops {
        match op {
            Op::Clear(rect) | Op::Text { rect, .. } => check(rect),
            Op::Copy { from, left, top } => {
                check(from);
                check(Rect {
                    left,
                    top,
                    right: left + (from.right - from.left),
                    bottom: top + (from.bottom - from.top),
                });
            }
        }
    }
}

#[test]
fn future_pictures_reserve_space_but_only_visible_overlays_block_reflow() {
    let mut page = page(true);
    page.slides = serde_json::from_value(json!([
        {"title":"Test", "first":0, "end":2}
    ]))
    .unwrap();
    page.sites.retain(|site| site.paragraph != 2);
    let area = page.area.as_mut().unwrap();
    // Both the picture and the overlay are revealed at the second step.
    area.panels[1].page = 1;
    let edit = "AあいうえおB!C";
    let reflow = |page: &Page| project(page, edit.into(), edit.find('B').unwrap(), None);
    let projection = reflow(&page).unwrap();
    let b = projection
        .sites
        .iter()
        .find(|s| &edit[s.range.clone()] == "B")
        .unwrap();
    assert_eq!(b.top, 0.2);
    assert!(projection.sites.iter().all(|s| s.right <= 0.6));
    page.index = 1;
    assert!(reflow(&page).is_none());
    page.area.as_mut().unwrap().panels.remove(0);
    let visible = reflow(&page).unwrap();
    // Both the edited text and the following paragraph must stay in place.
    let positions = |p: &Projection| {
        p.sites
            .iter()
            .map(|s| (s.range.clone(), s.left, s.top, s.right, s.bottom))
            .collect::<Vec<_>>()
    };
    assert_eq!(positions(&visible), positions(&projection));
}

#[test]
fn keep_last_image_for_overlays_fixed_contents_and_colliding_following_lines() {
    assert!(project(&page(false), "AうB!C".into(), 4, None).is_none());
    assert!(project(&page(true), "AB?C".into(), 3, None).is_none());
    let mut page = page(true);
    // A formerly unobstructed lower line cannot be shifted into the panel.
    page.area.as_mut().unwrap().panels = serde_json::from_value(json!([
        {"page":0,"first":1,"end":3,"x":0,"y":40,"width":40,"height":30,"wrap":true}
    ]))
    .unwrap();
    assert!(project(&page, "AあいうえおかきくけこB!C".into(), 31, None).is_none());
}

#[test]
fn openings_use_the_first_widest_gap_across_overlaps() {
    let page = page(true);
    let mut area = page.area.clone().unwrap();
    area.panels = serde_json::from_value(json!([
        {"page":0,"first":1,"end":2,"x":50,"y":0,"width":40,"height":10,"wrap":true},
        {"page":0,"first":2,"end":3,"x":10,"y":0,"width":45,"height":20,"wrap":true}
    ]))
    .unwrap();
    let panels = Panels::on(&page, &area, 0).unwrap();
    let line = Rect {
        left: 0.,
        right: 1.,
        top: 0.,
        bottom: 0.1,
    };
    assert_eq!(panels.band(line), (0., 0.1, Some(0.1)));
    assert_eq!(panels.band(line.shifted(0.1)), (0.55, 1., Some(0.2)));
    assert_eq!(panels.band(line.shifted(0.2)), (0., 1., None));
}

#[test]
fn a_panel_spanning_the_whole_frame_skips_to_its_bottom_or_waits_for_layout() {
    let mut page = page(true);
    let edit = "AあいうえおかきくけこB!C";
    let panel = |height| {
        serde_json::from_value(json!([
            {"page":0, "first":1,"end":3,"x":0,"y":20,"width":100,"height":height,"wrap":true}
        ]))
        .unwrap()
    };
    page.area.as_mut().unwrap().panels = panel(15);
    let projection = project(&page, edit.into(), 31, None).unwrap();
    let b = projection
        .sites
        .iter()
        .find(|s| &edit[s.range.clone()] == "B")
        .unwrap();
    assert_eq!(b.top, 0.35);
    page.area.as_mut().unwrap().panels = panel(78);
    assert!(project(&page, edit.into(), 31, None).is_none());
}
