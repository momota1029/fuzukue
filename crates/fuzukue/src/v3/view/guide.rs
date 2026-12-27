//! On-device navigation. Only a fresh submission in the foreground chat or a
//! button click can reach these actions. No program execution or grant changes.
use super::*;
use fuzukue_v3::{
    guide::{Screen, Topic},
    PermissionMode,
};

fn title(topic: Topic) -> &'static str {
    match topic {
        Topic::Fuzukue => "Fuzukue",
        Topic::Operations => tr!("v3-guide-controls"),
        Topic::Development => tr!("v3-development"),
        Topic::Yulang => "Yulang",
        Topic::Yumark => "Yumark",
        Topic::YuDev => tr!("v3-guide-yu-dev"),
    }
}

impl Desk {
    pub(super) fn guide_actions_enabled(&self) -> bool {
        self.tab_app().is_empty() && !self.special() && self.archive.is_none()
    }

    pub(super) fn show_guide(&mut self, topic: Topic, cx: &mut Cx) {
        // Keep the pages readable alongside settings and read-only history.
        // Only the live chat exposes the actions below.
        if self.tab_app().is_empty() {
            self.guide = topic;
            self.select_panel("@guide", cx);
            cx.notify();
        }
    }

    pub(super) fn set_history(&mut self, show: bool, cx: &mut Cx) {
        self.tabs.show_history = show;
        if show {
            self.last_list = Instant::now() - Duration::from_secs(5);
            self.next_sync = Instant::now();
        }
        cx.notify();
    }

    pub(super) fn set_settings(&mut self, open: bool, w: &mut Window, cx: &mut Cx) {
        self.office.close();
        self.settings = open;
        self.style_open = false;
        self.github.open = false;
        self.models = None;
        w.blur(cx)
    }

    pub(super) fn open_model_settings(&mut self, w: &mut Window, cx: &mut Cx) {
        self.github.open = false;
        self.style_open = false;
        if self.models.is_none() {
            let apps = std::iter::once((DIALOGUE.to_owned(), tr!("v3-dialogue").to_owned()))
                .chain(self.apps.iter().map(|a| (a.key.clone(), a.name.clone())))
                .collect();
            let panel = cx
                .new(|cx| models::Panel::new(self.config.endpoint.clone(), self.demo, apps, w, cx));
            cx.observe(&panel, |_, _, cx| cx.notify()).detach();
            self.models = Some(panel);
        }
    }

    fn navigate(&mut self, screen: Screen, w: &mut Window, cx: &mut Cx) -> bool {
        if !self.guide_actions_enabled() || !self.foreground || w.has_marked_text(cx) {
            return false;
        }
        match screen {
            Screen::Guide(topic) => self.show_guide(topic, cx),
            Screen::Settings => self.set_settings(true, w, cx),
            Screen::Models => {
                self.set_settings(true, w, cx);
                self.open_model_settings(w, cx);
            }
            Screen::History => self.set_history(true, cx),
            Screen::Files => self.select_panel("@files", cx),
            Screen::Tasks => self.select_panel("todo", cx),
            Screen::Office if self.office.enabled => self.toggle_office(w, cx),
            Screen::Work if self.tabs.chat_permissions == Some(true) => {
                self.select_panel("@dev", cx)
            }
            Screen::Unknown => {
                self.show_guide(Topic::Operations, cx);
                self.status = tr!("v3-guide-command").into();
                return false;
            }
            _ => {
                self.status = tr!("v3-guide-unavailable").into();
                return false;
            }
        }
        true
    }

    pub(crate) fn open_from_prompt(&mut self, message: &str, w: &mut Window, cx: &mut Cx) -> bool {
        if !self.tab_app().is_empty() {
            return false;
        }
        let Some(screen) = Screen::parse(message) else {
            return false;
        };
        if !self.sending && !self.supplement_sending() && self.navigate(screen, w, cx) {
            self.prompt
                .update(cx, |editor, cx| editor.set_value("", w, cx));
        }
        cx.notify();
        true
    }

    pub(super) fn guide_shortcuts(&self, cx: &Cx) -> AnyElement {
        let mut shortcuts = h_flex().flex_wrap().justify_center().gap_2();
        for (topic, name) in [
            (Topic::Fuzukue, tr!("v3-guide")),
            (Topic::Yulang, "Yulang"),
            (Topic::Development, tr!("v3-development")),
        ] {
            shortcuts = shortcuts.child(btn(
                &format!("start-{}", topic.key()),
                name,
                true,
                cx,
                move |s, _, cx| s.show_guide(topic, cx),
            ));
        }
        shortcuts.into_any_element()
    }

    fn guide_links(&self, cx: &Cx) -> Div {
        let mut row = h_flex().flex_wrap().gap_1();
        for (id, name, screen) in [
            ("settings", tr!("v3-settings"), Screen::Settings),
            ("models", tr!("v3-models"), Screen::Models),
            ("history", tr!("v3-closed-chat"), Screen::History),
            ("files", tr!("v3-attachments"), Screen::Files),
            ("tasks", "TODO", Screen::Tasks),
            ("office", tr!("v3-office"), Screen::Office),
        ] {
            if screen == Screen::Office && !self.office.enabled {
                continue;
            }
            row = row.child(btn(
                &format!("guide-open-{id}"),
                name,
                true,
                cx,
                move |s, w, cx| {
                    s.navigate(screen, w, cx);
                },
            ));
        }
        row
    }

    fn development_guide(&self, cx: &Cx) -> Div {
        let mut section = v_flex().flex_none().gap_2();
        if self.tabs.chat_permissions == Some(true) {
            let mut row = h_flex().flex_wrap().gap_1().child(btn(
                "guide-work",
                tr!("v3-dev-continue"),
                true,
                cx,
                |s, w, cx| {
                    s.navigate(Screen::Work, w, cx);
                },
            ));
            if self.office.enabled {
                row = row.child(self.team_button("guide-team", cx));
            }
            section = section.child(row);
            let folders = self.development().map(Vec::as_slice).unwrap_or_default();
            if folders.is_empty() {
                section = section.child(label(tr!("v3-guide-no-workspace")));
            } else {
                for folder in folders {
                    section = section.child(label(folder.clone()).whitespace_normal());
                }
            }
        }
        if let Some(mode) = self.chat_permission() {
            section = section.child(
                label(tr!(
                    "v3-guide-available",
                    mode = permissions::labels(mode).0
                ))
                .whitespace_normal(),
            );
        }
        if let Some(reason) = self.chat_modes().restriction(PermissionMode::Auto) {
            section = section.child(label(reason).whitespace_normal());
        }
        if self.sending || self.supplement_target().is_some() {
            return section;
        }
        let mut drafts = h_flex().flex_wrap().gap_1();
        let requests = if self.guide == Topic::YuDev {
            vec![
                (tr!("v3-guide-typecheck"), tr!("v3-guide-typecheck-request")),
                (tr!("v3-guide-implement"), tr!("v3-guide-implement-request")),
                (tr!("v3-guide-compiler"), tr!("v3-guide-compiler-request")),
            ]
        } else {
            vec![
                (
                    tr!("v3-guide-investigate"),
                    tr!("v3-guide-investigate-request"),
                ),
                (tr!("v3-guide-review"), tr!("v3-guide-review-request")),
            ]
        };
        for (i, (name, request)) in requests.into_iter().enumerate() {
            drafts = drafts.child(btn(
                &format!("guide-draft-{i}"),
                name,
                true,
                cx,
                move |s, w, cx| {
                    if s.guide_actions_enabled() && !s.sending && s.supplement_target().is_none() {
                        s.compose_request(request, w, cx);
                    }
                },
            ));
        }
        section
            .child(line())
            .child(div().font_semibold().child(tr!("v3-guide-prompts")))
            .child(label(tr!("v3-guide-prompt-hint")).whitespace_normal())
            .child(drafts)
    }

    pub(super) fn guide_panel(&self, cx: &Cx) -> AnyElement {
        let current = self.guide;
        let mut topics = h_flex().flex_none().flex_wrap().gap_1();
        for topic in Topic::ALL {
            topics = topics.child(btn(
                &format!("guide-{}", topic.key()),
                title(topic),
                current == topic,
                cx,
                move |s, _, cx| s.show_guide(topic, cx),
            ));
        }
        let mut body = v_flex()
            .id(format!("guide-content-{}", current.key()))
            .p_3()
            .gap_3()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll();
        if self.guide_actions_enabled() {
            match current {
                Topic::Fuzukue | Topic::Operations => {
                    body = body
                        .child(div().font_semibold().child(tr!("v3-guide-open")))
                        .child(self.guide_links(cx));
                }
                Topic::Development | Topic::YuDev => body = body.child(self.development_guide(cx)),
                _ => {}
            }
        }
        let page = current.page(i18n::current().tag() == "en");
        body = body.child(
            div()
                .min_w_0()
                .flex_none()
                .text_size(px(14.))
                .line_height(px(22.))
                .child(conversation::guide_text(
                    format!("guide-page-{}-{}", current.key(), i18n::current().tag()),
                    page,
                    false,
                )),
        );
        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
                v_flex()
                    .flex_none()
                    .gap_1()
                    .p_2()
                    .child(label(tr!("v3-guide-read")))
                    .child(topics),
            )
            .child(line())
            .child(scroll::Panel {
                id: format!("guide-{}", current.key()),
                body,
            })
            .into_any_element()
    }
}
