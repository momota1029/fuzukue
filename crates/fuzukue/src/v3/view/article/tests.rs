use super::*;

#[test]
fn new_post_is_empty_dated_and_private() {
    let post = template();
    let h = Header::detect(&post).unwrap();
    assert_eq!(h.start, Some(post.len()));
    assert_eq!(h.draft, Some(true));
    assert!(h.journal);
    chrono::NaiveDate::parse_from_str(h.date.as_deref().unwrap(), "%Y-%m-%d").unwrap();
    let (title, span) = h.title.unwrap();
    assert_eq!(title, tr!("v3-article-title"));
    assert_eq!(post[span], title);
}

#[test]
fn changing_only_the_title_preserves_a_leading_blank_in_the_body() {
    for nl in ["\n", "\r\n"] {
        let header = template().replace('\n', nl);
        let body = format!("{nl}書き出し");
        let original = Rope::from(body.as_str());
        let renamed = header.replace(tr!("v3-article-title"), "題");
        let raw = format!("{renamed}{body}");
        let h = Header::read(&raw, Some(&original));
        assert_eq!(&raw[h.start.unwrap()..], body);
        let separated = format!("{renamed}{nl}{body}");
        let h = Header::read(&separated, Some(&original));
        assert_eq!(&separated[h.start.unwrap()..], body);
    }
}

#[test]
fn parent_metadata_is_read_from_the_actual_call_only() {
    let head = "\u{feff}// article manuscript::get() {title: \"誤り\"}\r\n\
        my other = { title: \"違う\", draft: true }\r\n\
        my label = \"...\"\r\n\
        article  manuscript::get() {\r\n\
            date: date(), title: \"a: \\u{22}私\\u{22} 🦀\", authors: people,\r\n\
            categories: [\"a\", \"b\"], draft: false\r\n\
        }\r\n\r\n...   \r\n\r\n";
    let body = "\r\n# 本文\r\n\r\n```yu\r\n...\r\n```\r\n";
    let source = format!("{head}{body}");
    let h = Header::detect(&source).unwrap();
    assert_eq!(h.start, Some(head.len()));
    assert!(h.journal);
    assert_eq!(h.draft, Some(false));
    assert!(h.date.is_none());
    let (title, at) = h.title.unwrap();
    assert_eq!(title, "a: \"私\" 🦀");
    assert_eq!(&source[at], "a: \\u{22}私\\u{22} 🦀");
    assert_eq!(&source[h.start.unwrap()..], body);
}

#[test]
fn plain_and_standalone_yumark_do_not_confuse_the_paper_and_journal_editors() {
    let blog = "manuscript::get().write_blog { title: name, draft: flag }\n...\n本文";
    let h = Header::detect(blog).unwrap();
    assert!(h.blog && !h.journal && h.title.is_none() && h.draft.is_none());
    assert_eq!(&blog[h.start.unwrap()..], "本文");
    for raw in [
        NEW,
        SLIDE,
        "my article = \"...\"",
        "// article manuscript::get() {}\n...\n記事",
        "articlemanuscript::get() {title:\"誤り\"}\n...\n本文",
        "my doc = { draft: false }\n...\n# 文",
    ] {
        assert!(Header::detect(raw).is_none(), "{raw}");
    }
    let h = Header::detect("...\n\n  私").unwrap();
    assert_eq!(h.start, Some(5));
    assert!(!h.blog);
    let mut post = template();
    post.truncate(post.find("...").unwrap());
    assert!(Header::detect(&post).unwrap().start.is_none());
    post.push_str("...");
    assert!(Header::detect(&post).unwrap().start.is_none());
}

#[test]
fn markup_is_yumark_with_ranges_in_the_authors_body() {
    let text = "##:name 表題\r\n本文**強い**と*軽い*、\\strong[日本\\em[語]]、[参照](/blog/)\r\n\
        `# 見本` と \\more()\r\n```txt\r\n# 生の見本\r\n\\strong[例]\r\n...\r\n```\r\n";
    let spans = syntax::markup(text);
    let styles: Vec<_> = spans
        .styles
        .iter()
        .map(|(r, s)| (&text[r.clone()], *s))
        .collect();
    for expected in [
        ("表題", Style::Heading(2)),
        ("強い", Style::Strong),
        ("軽い", Style::Emphasis),
        ("日本\\em[語]", Style::Strong),
        ("語", Style::Emphasis),
        ("参照", Style::Link),
        ("# 見本", Style::InlineCode),
    ] {
        assert!(styles.contains(&expected), "{expected:?} in {styles:?}");
    }
    let fence = text.find("```").unwrap();
    for s in &spans.symbols {
        assert!(s.range.end < fence, "code is verbatim");
        let raw = &text[s.range.clone()];
        if raw == "\\more()" {
            assert!(s.reveal.is_none() && !s.replacement.is_empty());
        } else {
            let reveal = s.reveal.clone().unwrap();
            assert!(reveal.start <= s.range.start && reveal.end >= s.range.end);
            if raw == "\\strong[" {
                assert_eq!(&text[reveal], "\\strong[日本\\em[語]]");
            }
        }
    }
    assert!(spans
        .symbols
        .iter()
        .any(|s| &text[s.range.clone()] == "\\more()"));
}

#[test]
fn scrolling_reuses_syntax_but_edits_refresh_markers() {
    let mut cache = syntax::MarkupCache::default();
    let body = Rope::from("# 章\n\\strong[本文]");
    let mut first = cache.for_view(&body, 0);
    assert_eq!(first.symbols.len(), 3);
    first.symbols.clear();
    first.styles.clear();
    let second = cache.for_view(&body, 0);
    assert_eq!(second.symbols.len(), 3);
    assert_eq!(second.styles.len(), 2);
    let edited = cache.for_view(&Rope::from("本文"), 1);
    assert!(edited.symbols.is_empty() && edited.styles.is_empty());
}

#[test]
fn broken_input_stays_literal_and_the_next_heading_still_works() {
    let raw = "残す\\strong[途中\n\n# 次の段落\n\\custom[未知]";
    let spans = syntax::markup(raw);
    assert_eq!(spans.symbols.len(), 1);
    assert_eq!(&raw[spans.symbols[0].range.clone()], "# ");
    for (word, _) in raw.char_indices() {
        let partial = &raw[..word];
        let spans = syntax::markup(partial);
        for s in spans.symbols {
            assert!(partial.get(s.range).is_some());
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn body_ime_commit_cancel_and_undo_never_rewrite_the_preamble() {
    use gpui_kit::{EntityInputHandler as _, WeakEntity};

    crate::test_app::headless()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            crate::math_render::init(cx);
            let profile = tempfile::tempdir().unwrap();
            let endpoint = Endpoint::new("127.0.0.1:9".parse().unwrap(), None).unwrap();
            let config = Settings {
                launch: connections::Launch {
                    choice: None,
                    wsl: None,
                },
                servers: file_dialog::Servers {
                    current: 0,
                    items: vec![("local".into(), endpoint.clone())],
                },
                addr: endpoint.address(),
                endpoint,
                profile: profile.path().to_owned(),
                app: None,
                file: "post.yu".into(),
                local: false,
            };
            let (window, desk) = gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
                let style = appearance::Style::load(profile.path(), w, cx);
                cx.new(|cx| Desk::new(config, WeakEntity::new_invalid(), true, style, w, cx))
            })
            .unwrap();
            let prefix = format!(
                "\u{feff}{}",
                template()
                    .replace("draft: true", "draft: false")
                    .replace('\n', "\r\n")
            );
            let original = "🌸前後\r\n\r\n##:next 章\r\n\\strong[見本]";
            let at = "🌸前".len();
            let (source, body) = window
                .update(cx, |_, w, cx| {
                    let pair = desk.update(cx, |s, cx| {
                        s.set_base(format!("{prefix}{original}"));
                        s.known.source = stamp(&s.base);
                        replace(&s.source, &s.base, w, cx);
                        s.sync_article(true, w, cx);
                        let body = s.article.as_ref().unwrap().body.clone();
                        body.update(cx, |e, cx| e.set_selected_range(at..at + "後".len(), cx));
                        (s.source.clone(), body)
                    });
                    w.draw(cx).clear(cx);
                    pair
                })
                .unwrap();
            let check = |cx: &gpui_kit::App, expected: &str| {
                assert_eq!(
                    source.read(cx).text().to_string(),
                    format!("{prefix}{expected}")
                );
            };
            let mark = |cx: &mut gpui_kit::App, value: &str| {
                window
                    .update(cx, |_, w, cx| {
                        body.update(cx, |s, cx| {
                            s.replace_and_mark_text_in_range(None, value, Some(1..1), w, cx)
                        });
                        w.draw(cx).clear(cx);
                    })
                    .unwrap()
            };
            mark(cx, "あ");
            check(cx, original);
            mark(cx, "");
            check(cx, original);
            assert_eq!(body.read(cx).text().to_string(), original);
            mark(cx, "な");
            mark(cx, "なか");
            check(cx, original);
            window
                .update(cx, |_, w, cx| {
                    body.update(cx, |e, cx| {
                        e.replace_text_in_range(None, "中", w, cx);
                        e.unmark_text(w, cx);
                    });
                })
                .unwrap();
            check(cx, &original.replace('後', "中"));
            window
                .update(cx, |_, w, cx| {
                    body.update(cx, |e, cx| e.replay_history(true, w, cx))
                })
                .unwrap();
            check(cx, original);
            // A reversed selection can move between the views without touching
            // the hidden BOM, CRLF bytes or the earlier helper declarations.
            window
                .update(cx, |_, w, cx| {
                    desk.update(cx, |s, cx| {
                        body.update(cx, |e, cx| {
                            e.set_selected_range_with_direction(0..at, true, cx)
                        });
                        s.article_source(false, w, cx);
                        assert_eq!(
                            source.read(cx).selected_range(),
                            prefix.len()..prefix.len() + at
                        );
                        assert!(source.read(cx).is_selection_reversed());
                        s.write_body(w, cx);
                        assert_eq!(body.read(cx).selected_range(), 0..at);
                        assert!(body.read(cx).is_selection_reversed());
                        assert!(!s.dirty(cx));
                    });
                })
                .unwrap();
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
}

#[test]
fn unfinished_delimiters_and_extra_arguments_stay_visible() {
    for raw in [
        "##: あ",
        "\\strong[例][続き]",
        "\\strong[文",
        "\\em[]",
        "[abc](/xx",
        "\\more(",
    ] {
        assert!(syntax::markup(raw).symbols.is_empty(), "{raw}");
    }
    let sample =
        "##:春 🍵あ\r\n\\strong[外\\em[内]]と[案内](/)\\subhead(3)[章]、**太**\r\n`例`\n\\more()";
    for end in sample.char_indices().map(|(i, _)| i).chain([sample.len()]) {
        let raw = &sample[..end];
        let spans = syntax::markup(raw);
        let mut last = 0;
        for s in spans.symbols {
            assert!(last <= s.range.start, "overlap in {raw:?}");
            assert!(raw.get(s.range.clone()).is_some_and(|s| !s.is_empty()));
            last = s.range.end;
            if let Some(r) = s.reveal {
                assert!(raw.get(r.clone()).is_some());
                assert!(r.start <= s.range.start && r.end >= s.range.end);
            }
        }
        for (r, _) in spans.styles {
            assert!(raw.get(r).is_some());
        }
    }
}
