use fuzukue_proto::{ClientMsg, ThreadView, DIARY_PROTOCOL, DIARY_WORKSPACE, MEMOS_PROTOCOL};
use gpui_kit::{
    div, px, prelude::*, Context, Div, Focusable, IntoElement, Pixels, Window,
    component::{h_flex, v_flex, ActiveTheme as _, Disableable as _},
};
use crate::sidebar::{action, section_header, tree_row_button, tree_selection, TreeGuide, TREE_CHILD_INDENT};
use crate::{RightPane, Symbol, Workbench};

const RECENT_THREADS: usize = 5;

impl Workbench {
    pub(super) fn diary_active(&self) -> bool {
        self.workspaces.active.as_deref() == Some(DIARY_WORKSPACE)
    }

    pub(super) fn render_diary_sidebar(&self, width: Pixels, window: &Window, cx: &mut Context<Self>) -> Div {
        let open = !self.sidebar.diary_collapsed;
        let available = self.protocol >= DIARY_PROTOCOL;
        let memos = self.protocol >= MEMOS_PROTOCOL;
        let header = section_header("sidebar-diary", tr!("sidebar-diary"), open, cx)
            .flex_1()
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar.diary_collapsed = !this.sidebar.diary_collapsed;
                this.subscribe_workspace_sidebars();
                cx.notify();
            }));
        let header = h_flex().id("sidebar-diary-row").child(header);
        if !available {
            return v_flex().child(header
                .child(tree_row_button("sidebar-new-memo", Symbol::Plus, tr!("sidebar-new-memo"), cx)
                    .disabled(!memos)
                    .on_click(cx.listener(|this, _, window, cx| this.compose_memo(window, cx))))
                .child(tree_row_button("sidebar-memo-settings", Symbol::Settings, tr!("menu-memos"), cx)
                    .disabled(!memos)
                    .on_click(cx.listener(|this, _, window, cx| this.show_memos(window, cx)))))
                .children((open && memos).then(|| self.render_sidebar_memos(width - TREE_CHILD_INDENT, window, cx)));
        }
        let header = header
            .child(tree_row_button("diary-new-thread", Symbol::Plus, tr!("diary-new-thread"), cx)
                .disabled(self.workspaces.pending)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.sidebar.diary_collapsed = false;
                    this.navigate_workspace(Some(DIARY_WORKSPACE.into()), |this, window, cx| {
                        this.select_sidebar_thread(String::new(), window, cx);
                        this.input.read(cx).focus_handle(cx).focus(window, cx);
                    }, window, cx);
                })))
            .child(tree_row_button("diary-settings", Symbol::Settings, tr!("diary-settings"), cx)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.return_to_sidebar_conversation(cx);
                    this.settings_open = false;
                    this.right = RightPane::DiarySettings;
                    this.sidebar.mobile_open = false;
                    cx.notify();
                })));
        v_flex().child(header)
            .children(open.then(|| self.diary_sidebar_rows(width - TREE_CHILD_INDENT, window, cx)))
    }

    fn diary_sidebar_rows(&self, width: Pixels, window: &Window, cx: &mut Context<Self>) -> Div {
        let background = (!self.diary_active()).then_some(DIARY_WORKSPACE);
        let listing = self.workspaces.sidebar_listings.get(DIARY_WORKSPACE);
        let threads = if background.is_none() {
            self.active_sidebar_threads()
        } else {
            listing.map_or(&[][..], |listing| listing.threads.as_slice())
        };
        let hidden = if let Some(id) = background {
            self.workspaces.saved.get(id).map(|saved| &saved.sidebar.hidden_threads)
        } else {
            Some(&self.sidebar.hidden_threads)
        };
        let mut threads: Vec<&ThreadView> = threads.iter()
            .filter(|thread| !hidden.is_some_and(|hidden| hidden.contains(&thread.id))).collect();
        threads.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
        let more = self.sidebar.diary_show_more;
        let recent = threads.iter().copied().filter(|thread| !thread.archived);
        let archived = threads.iter().copied().filter(|thread| thread.archived);
        let show_archive = more && archived.clone().next().is_some();
        let show_control = threads.len() > RECENT_THREADS || archived.clone().next().is_some();
        let count = if more { threads.len() } else { RECENT_THREADS };
        let guide = TreeGuide::default();
        let mut list = guide.children(true, cx)
            .children(recent.take(count).map(|thread| self.render_thread(background, thread, false, width, window, cx, &guide)))
            .children(show_control.then(|| action("diary-more", if more { Symbol::ChevronUp } else { Symbol::ChevronDown },
                if more { tr!("diary-show-less") } else { tr!("diary-show-more") }, false, Some(window), cx)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar.diary_show_more = !this.sidebar.diary_show_more;
                    cx.notify();
                }))));
        if show_archive {
            list = list.child(div().px_2().pt_1().text_xs().text_color(cx.theme().muted_foreground)
                .child(tr!("diary-archive")))
                .children(archived.map(|thread| self.render_thread(background, thread, false, width, window, cx, &guide)));
        }
        list.children(listing.and_then(|listing| listing.error.as_ref()).map(|error| {
            div().px_2().text_xs().text_color(cx.theme().danger).child(error.clone())
        }))
        .child(div().id("diary-memos-row").relative().min_w_0()
            .children(self.memos_visible().then(|| tree_selection(true, cx.theme().muted)))
            .child(guide.branch())
            .child(action("diary-memos", Symbol::FileText, tr!("diary-memos"), false, Some(window), cx)
                .relative().on_click(cx.listener(|this, _, window, cx| this.show_memos(window, cx)))))
    }

    pub(super) fn render_diary_settings(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex().id("diary-settings-pane").size_full().p_4().gap_3()
            .child(self.pane_heading(div().text_lg().child(tr!("diary-settings")), cx))
            .child(v_flex().gap_1()
                .child(tr!("diary-storage"))
                .child(div().text_sm().child(tr!("diary-location")))
                .child(div().text_sm().text_color(cx.theme().muted_foreground).child(tr!("diary-backup"))))
            .child(div().text_sm().max_w(px(560.)).child(tr!("diary-model")))
            .child(div().text_sm().max_w(px(560.)).child(tr!("diary-data")))
            .child(div().text_sm().max_w(px(560.)).child(tr!("diary-isolation")))
            .child(action("diary-settings-memos", Symbol::FileText, tr!("diary-memos"), false, None, cx)
                .on_click(cx.listener(|this, _, window, cx| this.show_memos(window, cx))))
            .child(action("diary-settings-archive", Symbol::Archive, tr!("diary-archive"), false, None, cx)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar.diary_collapsed = false;
                    this.sidebar.diary_show_more = true;
                    this.subscribe_workspace_sidebars();
                    this.close_right_pane(cx);
                })))
    }

    pub(super) fn diary_privacy_action(&self, thread: &ThreadView) -> Option<(&'static str, ClientMsg)> {
        self.diary_active().then(|| (
            if thread.private { tr!("diary-make-public") } else { tr!("diary-make-private") },
            ClientMsg::SetDiaryPrivate { id: thread.id.clone(), private: !thread.private },
        ))
    }
}

pub(super) fn date_label(updated: i64) -> Option<String> {
    let date = chrono::DateTime::from_timestamp_millis(updated)?.with_timezone(&chrono::Local).date_naive();
    let today = chrono::Local::now().date_naive();
    Some(if date == today {
        tr!("diary-today").into()
    } else if Some(date) == today.pred_opt() {
        tr!("diary-yesterday").into()
    } else {
        date.format("%m/%d").to_string()
    })
}
