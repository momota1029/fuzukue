use super::*;
use fuzukue_reading::deck::{self, Alignment};
use gpui_kit::point;
use std::fs;
use Action::*;

const TIDE: &[u8] = include_bytes!("../../../../../fuzukue-reading/tests/fixtures/tide.slides.json");
const STUDY: &[u8] = include_bytes!("../../../../../fuzukue-reading/tests/fixtures/tide.study.md");

fn sample() -> Result<Model> {
    Model::new(storage::import("test.slides.json", TIDE.into())?, false)
}

#[test]
fn slide_editor_controls_and_history() -> Result<()> {
    let mut m = sample()?;
    m.apply(Add)?;
    m.edit(Field::Title, "比較".into())?;
    m.apply(Insert("text"))?;
    m.edit(Field::Text, "潮位\n日本語".into())?;
    m.apply(Bold)?;
    m.apply(Ink("#2563EB"))?;
    m.apply(Size(4.))?;
    m.apply(Justify("center"))?;
    let i = m.first().unwrap();
    assert!(i.bold && i.font_size == 28. && i.color == "#2563EB" && i.align == "center");
    m.edit(Field::Notes, "発表用".into())?;
    m.apply(Duplicate)?;
    assert_ne!(m.deck().slides[1].id, m.slide().id);
    m.apply(Shift(-1))?;
    assert_eq!(m.page, 1);
    m.apply(Remove)?;
    assert_eq!(m.slide().notes, "発表用");
    m.apply(Undo)?;
    assert_eq!(m.deck().slides.len(), 3);
    m.apply(Redo)?;
    assert_eq!(m.deck().slides.len(), 2);
    assert!(m.dirty);
    Ok(())
}

#[test]
fn slide_editor_selection_group_move_resize() -> Result<()> {
    let mut m = Model::new(blank(Locale::JAPANESE), true)?;
    m.apply(Insert("rect"))?;
    m.apply(Insert("note"))?;
    m.select(0, true);
    m.apply(Align(Alignment::Left))?;
    m.apply(Group(true))?;
    m.selected.clear();
    m.select(0, false);
    assert_eq!(m.selected.len(), 2);
    let before = m.slide().clone();
    m.motion(Motion {
        resize: false,
        dx: 40.,
        dy: -4.,
    })?;
    for i in &m.slide().items {
        assert_eq!(i.x, before.items[0].x + 40.)
    }
    m.apply(Undo)?;
    assert_eq!(m.slide(), &before);
    m.select(1, false);
    m.apply(Group(false))?;
    m.selected.clear();
    m.select(0, false);
    m.motion(Motion {
        resize: true,
        dx: 33.,
        dy: -1000.,
    })?;
    assert_eq!(m.slide().items[0].h, 1.);
    assert_eq!(m.slide().items[1].w, before.items[1].w);
    m.apply(Front)?;
    assert_eq!(m.slide().items[1].id, before.items[0].id);
    m.apply(Delete)?;
    assert!(m.apply(Remove).is_err());
    Ok(())
}

#[test]
fn slide_editor_scaled_drag() {
    for (w, h, scale) in [(988., 568., 1.), (508., 600., 0.5), (980., 163., 0.25)] {
        assert_eq!(view::scale([w, h]), scale);
        let mut drag = Drag {
            start: point(px(30.), px(40.)),
            scale,
            motion: Motion {
                resize: false,
                dx: 0.,
                dy: 0.,
            },
        };
        drag.update(point(px(30. + scale * 80.), px(40. - scale * 12.)));
        assert_eq!((drag.motion.dx, drag.motion.dy), (80., -12.));
    }
}

#[test]
fn slide_editor_source_conversions_are_static() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tex = dir.path().join("source.tex");
    let original=br"\documentclass{beamer}\begin{document}\begin{frame}{T}Hi\includegraphics{absent.png}\end{frame}\end{document}";
    fs::write(&tex, original)?;
    let (deck, saved) = storage::local(tex.clone())?;
    assert!(saved.is_none());
    assert!(deck
        .slides
        .iter()
        .flat_map(|s| &s.items)
        .any(|i| i.kind == "raw" || (i.kind == "image" && i.src.is_empty())));
    storage::output(
        &deck,
        Format::Json,
        &dir.path().join("copy.slides.json"),
        None,
    )?;
    assert_eq!(fs::read(tex)?, original);
    let study = storage::import("lesson.study.md", STUDY.into())?;
    assert!(study.extra.contains_key("study_id"));
    assert!(study.slides[0].extra.contains_key("study"));
    assert!(storage::import("x.md", STUDY.into()).is_err());
    Ok(())
}

#[test]
fn slide_editor_guard_bad_links_and_assets() -> Result<()> {
    let mut m = sample()?;
    m.select(1, false);
    let old = m.deck().clone();
    for url in [
        "file:///etc/passwd",
        "javascript:noop",
        "data:text/plain,abc",
    ] {
        assert!(m.edit(Field::Link, url.into()).is_err());
        assert_eq!(m.deck(), &old);
    }
    m.edit(Field::Source, "原図 3".into())?;
    m.edit(Field::Link, "https://example.org/p#figure".into())?;
    for src in [
        "../pic.png",
        "https://example.org/a",
        "data:image/png;base64,AA==",
    ] {
        let mut i = deck::Item::new("bad", "image", [0., 1., 2., 3.]);
        i.src = src.into();
        assert!(m.insert(i).is_err());
    }
    assert!(storage::import("bad.slides.json", vec![255]).is_err());
    assert!(storage::import("bad.pdf", b"oops".to_vec()).is_err());
    Ok(())
}

#[test]
fn slide_editor_save_reopen_conflict_and_validation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("deck.slides.json");
    let mut m = sample()?;
    m.select(0, false);
    m.edit(Field::Text, "見出し".into())?;
    storage::output(m.deck(), Format::Json, &path, None)?;
    let (mut deck, saved) = storage::local(path.clone())?;
    assert_eq!(&deck, m.deck());
    deck.title = "改訂".into();
    let next = storage::output(&deck, Format::Json, &path, saved.as_ref())?;
    assert_eq!(storage::local(path.clone())?.0, deck);
    deck.version = 2;
    assert!(storage::output(&deck, Format::Json, &path, next.as_ref()).is_err());
    assert_eq!(storage::local(path.clone())?.0.title, "改訂");
    fs::write(&path, b"external")?;
    assert!(storage::output(m.deck(), Format::Json, &path, next.as_ref()).is_err());
    assert_eq!(fs::read(path)?, b"external");
    Ok(())
}

#[test]
fn slide_editor_paths_and_no_overwrite() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let m = sample()?;
    for format in [Format::Json, Format::Pdf, Format::Pptx, Format::Beamer] {
        let p = dir.path().join(format.suggestion());
        fs::write(&p, b"untouched")?;
        assert!(storage::output(m.deck(), format, &p, None).is_err());
        assert_eq!(fs::read(p)?, b"untouched");
        assert!(storage::output(m.deck(), format, format.suggestion().as_ref(), None).is_err());
        assert!(storage::output(m.deck(), format, &dir.path().join("wrong.txt"), None).is_err());
    }
    assert!(storage::local("host.slides.json".into()).is_err());
    assert!(storage::local(dir.path().join("../deck.slides.json")).is_err());
    assert!(storage::local(dir.path().join("doc:1.slides.json")).is_err());
    #[cfg(unix)]
    {
        let link = dir.path().join("symlink.slides.json");
        let original = dir.path().join("a.slides.json");
        fs::write(&original, TIDE)?;
        std::os::unix::fs::symlink(original, &link)?;
        assert!(storage::local(link).is_err());
    }
    Ok(())
}

#[test]
fn slide_editor_large_local_image_crop_and_exports() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photo.png");
    let pixels = image::RgbImage::from_fn(320, 320, |x, y| {
        let v = (x + y * 320).wrapping_mul(2654435761);
        image::Rgb([(v >> 24) as u8, (v >> 8) as u8, (v ^ y) as u8])
    });
    pixels.save(&path)?;
    let mut m = sample()?;
    m.insert(storage::picture(&path)?)?;
    m.apply(Crop(Some(1)))?;
    assert_eq!(m.first().unwrap().crop, Some([0., 0.05, 0., 0.]));
    let path = dir.path().join("large.slides.json");
    storage::output(m.deck(), Format::Json, &path, None)?;
    assert!(path.metadata()?.len() > fuzukue_server_protocol::MAX_DOCUMENT_BYTES as u64);
    let (deck, saved) = storage::local(path)?;
    assert_eq!(&deck, m.deck());
    let loaded = Loaded::new(deck, saved)?;
    assert_eq!(loaded.1.len(), 1);

    // A local presentation can exceed even the host viewer's range cap.
    // Reused images should consume just one decoded preview.
    let mut large = loaded.0.deck().clone();
    let item = large.slides[0].items.last().unwrap().clone();
    for n in 0..MAX_DOCUMENT_VIEW_BYTES / item.src.len() + 1 {
        let mut image = item.clone();
        image.id = format!("reused{n}");
        large.slides[0].items.push(image);
    }
    let local = dir.path().join("beyond-host.slides.json");
    storage::output(&large, Format::Json, &local, None)?;
    assert!(local.metadata()?.len() > MAX_DOCUMENT_VIEW_BYTES as u64);
    let (reopened, saved) = storage::local(local)?;
    assert_eq!(reopened, large);
    assert_eq!(Loaded::new(reopened, saved)?.1.len(), 1);
    for format in [Format::Pdf, Format::Pptx, Format::Beamer] {
        let p = dir.path().join(format.suggestion());
        storage::output(loaded.0.deck(), format, &p, None)?;
        match format {
            Format::Pdf => assert!(fs::read(p)?.starts_with(b"%PDF-")),
            Format::Pptx => assert!(fs::read(p)?.starts_with(b"PK")),
            Format::Beamer => {
                assert_eq!(p.read_dir()?.count(), 2);
                let tex = fs::read_to_string(p.join("slides.tex"))?;
                assert!(tex.contains("includegraphics"));
                assert_eq!(&deck::from_beamer(&tex)?, loaded.0.deck());
            }
            _ => unreachable!(),
        }
    }
    Ok(())
}

#[test]
fn slide_editor_pdf_background_overlay() -> Result<()> {
    let mut source = Model::new(blank(Locale::JAPANESE), true)?;
    source.apply(Insert("rect"))?;
    let pdf = fuzukue_reading::deck_export::pdf(&deck::to_json(source.deck())?)?;
    let mut m = Model::new(storage::import("test.PDF", pdf)?, true)?;
    m.select(0, false);
    assert!(m.selected.is_empty());
    let page = m.slide().items[0].clone();
    assert!(model::background(&page) && page.src.starts_with("data:image/jpeg;base64,"));
    assert!(page.w <= 960.001 && page.h <= 540.001);
    m.apply(Insert("highlight"))?;
    m.apply(Insert("arrow"))?;
    assert_eq!(m.slide().items[0], page);
    assert_eq!(deck::parse(&deck::to_json(m.deck())?)?, *m.deck());
    Ok(())
}

#[test]
fn slide_editor_bilingual_labels() {
    for lang in ["ja", "en"] {
        let locale = Locale::supported(lang).unwrap();
        for name in [
            "slides-new",
            "slides-local",
            "slides-save",
            "slides-notes",
            "slides-hint",
            "slides-private",
            "slides-host",
            "slides-discard",
        ] {
            assert_ne!(locale.text(name), "�", "{lang}: {name}");
        }
    }
}

// AppKit is restricted to the main thread. Exercise GPUI with the isolated
// test dispatcher and native input handler, following the study bridge tests.
#[cfg(target_os = "macos")]
#[test]
fn slide_editor_native_input_save_and_draft_guard() -> Result<()> {
    use gpui_kit::{size, EntityInputHandler, Focusable, MouseDownEvent};
    let app = gpui_kit::TestAppContext::single();
    let root = tempfile::tempdir()?;
    let target = root.path().join("typed.slides.json");
    let loaded = Loaded::new(sample()?.deck().clone(), None)?;
    let (handle, workspace) = app.update(|cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(Default::default(), cx, |_, cx| {
            cx.new(|cx| Workspace::new(loaded, Locale::JAPANESE, cx))
        })
    })?;
    app.simulate_window_resize(handle, size(px(1200.), px(780.)));
    app.update(|cx| {
        handle.update(cx, |_, window, cx| {
            window.draw(cx).clear(cx);
            // TestPlatform can exercise the input handler without an AppKit
            // main thread. Real Metal capture uses the study-window-check entry.
            match window.render_to_image() {
                Ok(image) => assert!(image.width() > 0 && image.height() > 0),
                Err(e) => assert!(e.to_string().contains("no HeadlessRenderer"), "{e}"),
            }
            workspace.update(cx, |v, cx| {
                v.press(
                    0,
                    false,
                    &MouseDownEvent {
                        click_count: 2,
                        ..Default::default()
                    },
                    window,
                    cx,
                );
            });
            window.draw(cx).clear(cx);
            workspace.update(cx, |v, cx| {
                let input = v.field.as_ref().unwrap().1.clone();
                assert!(input.read(cx).focus_handle(cx).is_focused(window));
                input.update(cx, |i, cx| {
                    i.replace_and_mark_text_in_range(None, "かんそく", Some(4..4), window, cx)
                });
                assert!(v.finish(window, cx).is_err());
                assert!(v.protected());
                input.update(cx, |i, cx| {
                    i.replace_text_in_range(None, "観測", window, cx)
                });
                v.finish(window, cx).unwrap();
                assert_eq!(v.model.value(Field::Text), "観測");
                v.exit(window, cx);
            });
        })
    })?;
    app.simulate_prompt_answer(Locale::JAPANESE.text("slides-stay"));
    app.run_until_parked();
    app.simulate_window_resize(handle, size(px(420.), px(680.)));
    app.update(|cx| {
        handle.update(cx, |_, window, cx| {
            window.draw(cx).clear(cx);
            workspace.update(cx, |v, cx| {
                assert!(v.protected() && !v.busy);
                v.save(Format::Json, false, cx);
            });
        })
    })?;
    app.simulate_new_path_selection(|_| Some(target.clone()));
    app.run_until_parked();
    app.update(|cx| assert!(!workspace.read(cx).protected()));
    assert_eq!(storage::local(target)?.0.slides[0].items[0].text, "観測");
    Ok(())
}

#[test]
fn slide_editor_arrow_rotation_geometry_and_history() -> Result<()> {
    for (angle, expected) in [(0., (50., 0.)), (90., (0., 50.)), (180., (-50., 0.)), (270., (0., -50.))] {
        let points = view::arrow_points(100., 20., angle);
        assert!((points[3].0 - expected.0).abs() < 1e-9);
        assert!((points[3].1 - expected.1).abs() < 1e-9);
        for (x, y) in points {
            assert!(x.abs() <= 100_f64.hypot(20.) / 2.);
            assert!(y.abs() <= 100_f64.hypot(20.) / 2.);
        }
    }
    let mut m = Model::new(blank(Locale::JAPANESE), true)?;
    m.apply(Insert("arrow"))?;
    m.apply(RotateArrow)?;
    assert_eq!(m.first().unwrap().rotate, 90.);
    m.apply(Undo)?;
    assert_eq!(m.slide().items[0].rotate, 0.);
    m.apply(Redo)?;
    assert_eq!(m.slide().items[0].rotate, 90.);
    Ok(())
}
