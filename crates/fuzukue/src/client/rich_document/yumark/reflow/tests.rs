use super::*;
use gpui_kit::RenderImage;
use serde_json::json;
use std::sync::Arc;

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
        image: Arc::new(RenderImage::new([image::Frame::new(
            image::RgbaImage::new(1, 1),
        )])),
    }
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
