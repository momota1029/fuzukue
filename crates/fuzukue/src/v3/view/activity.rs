//! A single launcher outside the replaceable side panes.
use super::*;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    horizontal: bool,
    order: Vec<String>,
    pinned: Vec<String>,
    hidden: Vec<String>,
}
impl Preferences {
    fn sorted(&self, apps: &[Application]) -> Vec<usize> {
        let mut items: Vec<_> = (0..apps.len()).collect();
        items.sort_by_key(|&i| {
            let key = &apps[i].key;
            (
                !self.pinned.contains(key),
                self.order
                    .iter()
                    .position(|k| k == key)
                    .unwrap_or(usize::MAX),
            )
        });
        items
    }
}
fn toggle(list: &mut Vec<String>, key: &str) {
    if list.iter().any(|k| k == key) {
        list.retain(|k| k != key)
    } else {
        list.push(key.into())
    }
}
fn glyph(app: &str) -> Icon {
    match app {
        "studio" => icon!("file-pen-line"),
        "reading" => icon!("v3-reading"),
        "book" => icon!("book-open"),
        "research" => icon!("v3-research"),
        "development" => icon!("v3-code"),
        _ => icon!("panels-top-left"),
    }
}
#[cfg(all(test, target_os = "macos"))]
thread_local! {pub(crate) static CHAT_ICON:std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>=const{std::cell::Cell::new(None)};}
fn activity(
    id: &str,
    hint: String,
    icon: Icon,
    selected: bool,
    vertical: bool,
    cx: &Cx,
    f: impl Fn(&mut Desk, &mut Window, &mut Cx) + 'static,
) -> AnyElement {
    let icon_button = div().relative();
    #[cfg(all(test, target_os = "macos"))]
    let icon_button = {
        use gpui_kit::base::ElementExt as _;
        icon_button.when(id == "dialogue", |d| {
            d.on_prepaint(|b, _, _| CHAT_ICON.set(Some(b)))
        })
    };
    icon_button
        .flex_none()
        .rounded_md()
        .when(selected, |d| d.bg(rgb(SOFT)))
        .child(symbol(id, &hint, icon, selected, cx, move |s, w, cx| {
            if w.has_marked_text(cx) || s.paper.read(cx).composing() {
                return;
            }
            s.method_open = false;
            s.office.close();
            f(s, w, cx)
        }))
        .when(selected, |d| {
            d.child(
                div()
                    .absolute()
                    .bg(rgb(GREEN))
                    .when(vertical, |d| d.left_0().top(px(6.)).w(px(3.)).h(px(22.)))
                    .when(!vertical, |d| d.top_0().left(px(6.)).w(px(22.)).h(px(3.))),
            )
        })
        .into_any_element()
}

impl Desk {
    pub(crate) fn vertical_bar(&self, w: &Window) -> bool {
        !self.layout.activity.horizontal && f32::from(w.viewport_size().width) >= 780.
    }
    pub(crate) fn desk_width(&self, w: &Window) -> f32 {
        f32::from(w.viewport_size().width) - if self.vertical_bar(w) { 46. } else { 0. }
    }
    // Method follows the configured applications without taking a tab slot.
    pub(super) fn activity_count(&self) -> usize {
        self.visible_apps().len() + usize::from(self.method_available())
    }
    fn visible_apps(&self) -> Vec<usize> {
        let prefs = &self.layout.activity;
        prefs
            .sorted(&self.apps)
            .into_iter()
            .filter(|&i| {
                self.apps[i].key == self.tab_app() || !prefs.hidden.contains(&self.apps[i].key)
            })
            .collect()
    }
    // Use the last open conversation across desks, excluding archived threads.
    fn recent_chat(&self, cx: &Cx) -> Option<(usize, String, String)> {
        let host = self.workspace.upgrade()?;
        host.read(cx)
            .desks
            .iter()
            .enumerate()
            .filter_map(|(server, entity)| {
                let d = if server == self.servers.current {
                    self
                } else {
                    entity.read(cx)
                };
                let (time, key) = d.tabs.last("")?;
                if d.tabs.closed("", key) {
                    return None;
                }
                let t = d
                    .threads
                    .iter()
                    .find(|t| t.key == *key && t.app().is_empty() && !t.archived)?;
                Some((*time, server, key.clone(), t.title.clone()))
            })
            .max_by_key(|(time, ..)| *time)
            .map(|(_, id, key, title)| (id, key, title))
    }
    pub(super) fn activity_shortcut(&mut self, n: usize, w: &mut Window, cx: &mut Cx) {
        if self.method_available() && n == self.activity_count() {
            self.show_method(w, cx);
            return;
        }
        self.method_open = false;
        self.apps_open = false;
        self.office.close();
        if n == 0 {
            if let Some((server, file, _)) = self.recent_chat(cx) {
                if server != self.servers.current {
                    self.visit(server, file, w, cx);
                    return;
                }
            }
            self.open_dialogue(w, cx)
        } else if let Some(&i) = self.visible_apps().get(n - 1) {
            self.choose_app(i, w, cx)
        }
    }
    fn activity_bar(&self, vertical: bool, cx: &Cx) -> AnyElement {
        let mut bar = div()
            .id("desk-activities")
            .flex()
            .items_center()
            .flex_none()
            .gap_1()
            .border_color(rgb(LINE))
            .bg(rgb(0xf6f8f7))
            .when(vertical, |d| {
                d.flex_col().h_full().w(px(46.)).border_r_1().py_2()
            })
            .when(!vertical, |d| d.w_full().h(px(40.)).border_t_1().px_2());
        let selected = !self.method_open && !self.settings && !self.apps_open;
        let global = self.office.in_rail() || self.tab_app().is_empty();
        let thread = self
            .threads
            .iter()
            .find(|t| t.key == self.last_thread && t.app().is_empty())
            .map_or("", |t| t.title.as_str());
        let hint = |title: &str, last: &str, n: usize| {
            let mut h = title.to_string();
            if n < 10 {
                h.push_str(&format!("   Ctrl+{n}"));
            }
            if !last.is_empty() {
                h.push_str(&format!("\n{}", waypoints::short(last, 60)))
            }
            h
        };
        bar = bar.child(activity(
            "dialogue",
            hint(
                tr!("v3-dialogue"),
                self.recent_chat(cx)
                    .as_ref()
                    .map_or(thread, |(_, _, title)| title.as_str()),
                0,
            ),
            icon!("message-square"),
            global && selected,
            vertical,
            cx,
            |s, w, cx| s.activity_shortcut(0, w, cx),
        ));
        let mut items = div()
            .id("activity-items")
            .flex()
            .flex_1()
            .gap_1()
            .items_center()
            .when(vertical, |d| {
                d.flex_col().min_h_0().overflow_y_scroll().w_full()
            })
            .when(!vertical, |d| d.min_w_0().overflow_x_scroll().h_full());
        let visible = self.visible_apps();
        for (n, &i) in visible.iter().enumerate() {
            let app = &self.apps[i];
            let last = self.tabs.last(&app.key).map_or("", |(_, file)| {
                if is_dialogue(file) {
                    self.threads
                        .iter()
                        .find(|t| t.key == *file)
                        .map_or("", |t| t.title.as_str())
                } else {
                    fuzukue_v3::leaf(file)
                }
            });
            items = items.child(activity(
                &format!("tool-{i}"),
                hint(&app.name, last, n + 1),
                glyph(&app.key),
                selected && !global && self.active == i,
                vertical,
                cx,
                move |s, w, cx| {
                    s.apps_open = false;
                    s.choose_app(i, w, cx)
                },
            ));
        }
        if self.method_available() {
            items = items.child(activity(
                "open-method",
                hint(tr!("rail-method"), "", visible.len() + 1),
                icon!("v3-code"),
                self.method_open,
                vertical,
                cx,
                Self::show_method,
            ));
        }
        bar.child(items)
            .child(activity(
                "apps",
                tr!("v3-library").into(),
                icon!("plus"),
                self.apps_open,
                vertical,
                cx,
                |s, _, _| s.apps_open ^= true,
            ))
            .child(activity(
                "activity-settings",
                tr!("v3-common-settings").into(),
                icon!("settings"),
                self.settings && !self.method_open,
                vertical,
                cx,
                |s, w, cx| {
                    s.apps_open = false;
                    s.set_settings(!s.settings, w, cx)
                },
            ))
            .into_any_element()
    }
    pub(super) fn with_activities(&self, body: AnyElement, w: &Window, cx: &Cx) -> AnyElement {
        let vertical = self.vertical_bar(w);
        div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .when(!vertical, |row| row.flex_col())
            .when(vertical, |row| row.child(self.activity_bar(true, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(body),
            )
            .when(!vertical, |row| row.child(self.activity_bar(false, cx)))
            .into_any_element()
    }
    pub(super) fn manage_activities(&self, cx: &Cx) -> AnyElement {
        let prefs = &self.layout.activity;
        let mut list = v_flex()
            .id("enabled")
            .max_h(px(244.))
            .flex_none()
            .overflow_y_scroll()
            .p_2()
            .gap_1()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .gap_1()
                    .child(btn("acquire", tr!("v3-github"), false, cx, |s, w, cx| {
                        s.acquire(w, cx)
                    }))
                    .child(btn(
                        "starter-apps",
                        tr!("v3-link-starters"),
                        false,
                        cx,
                        |s, w, cx| {
                            s.apps_open = false;
                            s.open_github(w, cx)
                        },
                    ))
                    .child(btn(
                        "horizontal",
                        tr!("rail-bottom"),
                        prefs.horizontal,
                        cx,
                        |s, _, _| {
                            s.layout.activity.horizontal ^= true;
                            s.save_layout()
                        },
                    ))
                    .child(btn("dismiss-activities", "×", false, cx, |s, _, _| {
                        s.apps_open = false
                    })),
            );
        let order = prefs.sorted(&self.apps);
        for (pos, &i) in order.iter().enumerate() {
            let app = &self.apps[i];
            let pinned = prefs.pinned.contains(&app.key);
            let mut row = h_flex()
                .flex_none()
                .flex_wrap()
                .gap_1()
                .child(glyph(&app.key))
                .child(btn(
                    &format!("app-{i}"),
                    &app.name,
                    self.tab_app() == app.key,
                    cx,
                    move |s, w, cx| {
                        s.apps_open = false;
                        s.choose_app(i, w, cx)
                    },
                ))
                .child(div().flex_1());
            for (step, arrow) in [(-1, "↑"), (1, "↓")] {
                let Some(other) = pos.checked_add_signed(step).filter(|&k| k < order.len()) else {
                    continue;
                };
                if prefs.pinned.contains(&self.apps[order[other]].key) != pinned {
                    continue;
                }
                row = row.child(btn(
                    &format!("move-{i}-{other}"),
                    arrow,
                    false,
                    cx,
                    move |s, _, _| {
                        let mut order = s.layout.activity.sorted(&s.apps);
                        order.swap(pos, other);
                        s.layout.activity.order =
                            order.into_iter().map(|j| s.apps[j].key.clone()).collect();
                        s.save_layout()
                    },
                ));
            }
            list = list.child(
                row.child(btn(
                    &format!("pin-app-{i}"),
                    tr!("nav-pin-side"),
                    pinned,
                    cx,
                    move |s, _, _| {
                        toggle(&mut s.layout.activity.pinned, &s.apps[i].key);
                        s.save_layout()
                    },
                ))
                .child(btn(
                    &format!("hide-app-{i}"),
                    tr!("rail-hidden"),
                    prefs.hidden.contains(&app.key),
                    cx,
                    move |s, _, _| {
                        toggle(&mut s.layout.activity.hidden, &s.apps[i].key);
                        s.save_layout()
                    },
                )),
            );
        }
        list.into_any_element()
    }
    pub(super) fn document_tabs(&self, cx: &Cx) -> AnyElement {
        let file = self.file.clone();
        let owner = cx.weak_entity();
        let choose = Button::new("open-same")
            .ghost()
            .label(format!("{} ▾", self.apps[self.active].name))
            .tooltip(tr!("rail-open-as").to_owned())
            .dropdown_menu_with_anchor(gpui_kit::Anchor::TopLeft, move |mut menu, _, cx| {
                let Some(desk) = owner.upgrade() else {
                    return menu;
                };
                let desk = desk.read(cx);
                menu = menu.label(tr!("rail-open-as").to_owned());
                if desk.method_available() {
                    let owner = owner.clone();
                    let current = file.clone();
                    menu = menu.item(
                        PopupMenuItem::new("Method")
                            .icon(icon!("v3-code"))
                            .on_click(move |_, w, cx| {
                                let _ = owner.update(cx, |s, cx| {
                                    if s.file == current {
                                        s.show_method(w, cx)
                                    }
                                });
                            }),
                    );
                }
                for (i, app) in desk.apps.iter().take(STARTERS.len()).enumerate() {
                    if desk.active == i || is_draft(&file) {
                        continue;
                    }
                    let owner = owner.clone();
                    let file = file.clone();
                    menu = menu.item(
                        PopupMenuItem::new(app.name.clone())
                            .icon(glyph(&app.key))
                            .on_click(move |_, w, cx| {
                                let _ = owner.update(cx, |s, cx| {
                                    if file == s.file {
                                        s.open_same_item(i, w, cx)
                                    }
                                });
                            }),
                    );
                }
                let owner = owner.clone();
                let file = file.clone();
                menu.item(
                    PopupMenuItem::new(tr!("rail-discuss").to_owned())
                        .icon(icon!("message-square"))
                        .on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |s, cx| {
                                if s.file == file && !w.has_marked_text(cx) {
                                    s.chatting = true;
                                    w.focus(&s.prompt.read(cx).focus_handle(cx), cx);
                                    cx.notify()
                                }
                            });
                        }),
                )
            });
        let mut tabs = h_flex()
            .id("document-tabs")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll()
            .gap_1();
        let open = self.tabs.open(self.tab_app());
        for (i, path) in open
            .iter()
            .chain((!open.contains(&self.file)).then_some(&self.file))
            .enumerate()
        {
            let selected = path == &self.file;
            let dirty = if selected {
                self.dirty(cx) || self.comments.pending(cx)
            } else {
                self.parked_edit(path, cx)
            };
            let key = path.clone();
            let close = key.clone();
            let hint = key.clone();
            let caption = format!(
                "{}{}",
                if dirty { "● " } else { "" },
                self.tab_source(path)
                    .and_then(|field| {
                        let rope = field.read(cx).text();
                        // A bounded header read even when several books are parked.
                        let end = rope.floor_char_boundary(rope.len().min(16384));
                        manuscript_title(&rope.slice(..end).to_string())
                    })
                    .unwrap_or_else(|| file_caption(path))
            );
            tabs = tabs.child(
                h_flex()
                    .flex_none()
                    .rounded_md()
                    .when(selected, |d| d.bg(rgb(SOFT)).text_color(rgb(GREEN)))
                    .child(
                        div()
                            .id(("tab-file", i))
                            .cursor_pointer()
                            .pl_2()
                            .py_1()
                            .max_w(px(190.))
                            .truncate()
                            .child(caption)
                            .tooltip(move |w, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(hint.clone())
                                    .build(w, cx)
                            })
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.switch(key.clone(), s.active, w, cx)
                            })),
                    )
                    .child(btn(
                        &format!("tab-close-{i}"),
                        "×",
                        false,
                        cx,
                        move |s, w, cx| s.close_tab(&close, w, cx),
                    )),
            );
        }
        h_flex()
            .h_full()
            .flex_1()
            .min_w_0()
            .gap_1()
            .text_size(px(13.))
            .child(choose)
            .child(tabs)
            .child(self.new_menu(false, "new-tab", cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_order_and_visibility_round_trip_by_app_key() {
        let apps: Vec<_> = STARTERS
            .iter()
            .map(|(k, _, _)| Application {
                key: k.to_string(),
                name: String::new(),
                source: String::new(),
                origin: None,
            })
            .collect();
        let mut prefs = Preferences {
            horizontal: true,
            order: vec!["book".into(), "reading".into()],
            ..Default::default()
        };
        toggle(&mut prefs.hidden, "studio");
        toggle(&mut prefs.pinned, "research");
        let loaded: Preferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(loaded.sorted(&apps), [3, 2, 1, 0]);
        assert_eq!(loaded.hidden, ["studio"]);
        assert!(loaded.horizontal);
    }
    #[test]
    fn existing_layout_gets_the_vertical_rail() {
        let layout: Layout =
            serde_json::from_str(r#"{"preferred":[200,240],"invite":false}"#).unwrap();
        assert!(!layout.activity.horizontal);
        assert_eq!(layout.fit(1200.), (200., 240.));
    }
}

fn file_caption(path: &str) -> String {
    let leaf = fuzukue_v3::leaf(path);
    if leaf == "main.yu" {
        if let Some(folder) = path.rsplit('/').nth(1).filter(|s| !s.is_empty()) {
            return format!("{folder} / {leaf}");
        }
    }
    leaf.to_owned()
}

fn manuscript_title(header: &str) -> Option<String> {
    let mut body = false;
    let mut volume = "";
    for line in header.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if !body {
            if let Some(key) = line.strip_prefix("// nav-volume:") {
                volume = key.trim();
            }
            body = line == "...";
        } else if let Some(name) = line
            .strip_prefix(r"\title:")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(if volume.is_empty() || name.starts_with(volume) {
                name.to_owned()
            } else {
                format!("{volume}　{name}")
            });
        } else if line.starts_with('#') || line.starts_with(r"\slide[") {
            break;
        }
    }
    None
}

#[test]
fn named_tabs_disambiguate_main_yu() {
    assert_eq!(
        manuscript_title("// nav-volume: Sample\n...\n\\title: 例題\n").as_deref(),
        Some("Sample　例題")
    );
    assert_eq!(
        manuscript_title("...\r\n\\title: A\r\n").as_deref(),
        Some("A")
    );
    assert_eq!(
        manuscript_title("// \\title: note\n...\n# start\n\\title: example"),
        None
    );
    assert_eq!(file_caption("test/abc/main.yu"), "abc / main.yu");
    assert_eq!(file_caption("test/chapter.yu"), "chapter.yu");
}
