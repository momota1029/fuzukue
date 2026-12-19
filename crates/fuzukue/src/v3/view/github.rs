//! Initial apps keep their native editors and per-manuscript notes. Only
//! the destination of an explicitly reviewed Issue or Draft PR changes.
use super::*;
use crate::{
    forge::StarterPlan,
    starter::{self, State, UPSTREAM},
};

impl Desk {
    pub(super) fn open_github(&mut self, w: &mut Window, cx: &mut Cx) {
        self.apps_open = false;
        self.settings = true;
        self.models = None;
        self.github.open = true;
        w.blur(cx);
        if self.github.busy() {
            return;
        }
        self.github.state = State::Checking;
        // Read the current gh identity only after opening this panel. Neither
        // startup nor the other settings tabs should contact GitHub.
        cx.spawn(async move |desk, cx| {
            let plan = smol::unblock(StarterPlan::inspect).await;
            let _ = desk.update(cx, |s, cx| {
                s.github.state = match plan {
                    Ok(plan) => State::Review(plan),
                    Err(e) => State::Error(format!("{e:#}")),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn link_starters(&mut self, detach: bool, cx: &mut Cx) {
        if self.github.busy() || (!detach && !matches!(self.github.state, State::Review(_))) {
            return;
        }
        let state = std::mem::replace(&mut self.github.state, State::Saving);
        let profile = self.config.profile.clone();
        cx.spawn(async move |desk, cx| {
            let result = smol::unblock(move || -> Result<_> {
                let origins = match state {
                    State::Review(plan) if !detach => plan.confirm()?,
                    _ => vec![],
                };
                starter::save(&profile, &origins)?;
                Ok(origins)
            })
            .await;
            let _ = desk.update(cx, |s, cx| {
                match result {
                    Ok(origins) => {
                        starter::apply(&mut s.apps, origins);
                        s.github.state = State::Idle;
                    }
                    Err(e) => s.github.state = State::Error(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn github_panel(&self, cx: &Cx) -> AnyElement {
        let linked = self.apps[0].origin.as_ref();
        let mut panel = v_flex()
            .id("starter-apps-panel")
            .flex_1().min_h_0().overflow_y_scroll().gap_3()
            .child(div().text_size(px(19.)).font_semibold().child("標準アプリと GitHub"))
            .child("執筆・読解・本・研究の4つをまとめて連携できます。原稿、ノート、アプリの中身はそのまま残ります。")
            .child(label(format!("公開元　{UPSTREAM}")));
        if let Some(origin) = linked {
            let destination = origin.fork.as_ref().map_or(&origin.slug, |f| &f.slug);
            panel = panel.child(
                v_flex().p_3().rounded_md().bg(rgb(SOFT)).gap_1()
                    .child(div().text_color(rgb(GREEN)).font_semibold().child(format!("連携中　{destination}")))
                    .child(label("改善案は各アプリの［＋ Issue］、変更案は差分画面の［Draft PR］から送れます。"))
            );
        }
        match &self.github.state {
            State::Checking => {
                panel = panel.child(label("ログイン先と標準アプリの公開版を確認しています…"))
            }
            State::Saving => panel = panel.child(label("標準アプリの連携を更新しています…")),
            State::Review(plan) => {
                let (action, detail) = if plan.owner() {
                    ("公開元と連携", "公開元の所有者です。Draft PR 用のブランチを自分のリポジトリに作成できます。")
                } else if plan.existing() {
                    (
                        "既存の Fork と連携",
                        "自分の公開 Fork を使います。連携時に既存ブランチは変更しません。",
                    )
                } else {
                    ("公開 Fork を作成して連携", "ボタンを押すと自分の GitHub に公開 Fork が作られます。原稿やノートは送りません。")
                };
                let action = if linked.is_some_and(|origin| {
                    plan.owner() && origin.fork.is_none()
                        || plan.existing()
                            && origin
                                .fork
                                .as_ref()
                                .is_some_and(|f| f.slug == plan.destination())
                }) {
                    "連携する版を更新"
                } else {
                    action
                };
                panel = panel.child(
                    v_flex().rounded_md().border_1().border_color(rgb(LINE)).p_4().gap_2()
                        .child(label(format!("ログイン中　@{}", plan.login())))
                        .child(div().font_semibold().child(plan.destination().to_owned()))
                        .child(detail)
                        .child(label("変更案は差分と送り先を確認し、送信ボタンを押したときだけ公開されます。"))
                        .child(h_flex().flex_wrap().gap_2()
                            .child(btn("link-starters", action, true, cx, |s,_,cx| s.link_starters(false,cx)))
                            .child(btn("skip-starters", if linked.is_some() { "変更しない" } else { "今は連携しない" }, false, cx, |s,_,_| {
                                s.github.state = State::Idle;
                                s.settings = false;
                            })))
                );
            }
            State::Error(reason) => {
                panel = panel
                    .child(div().text_color(rgb(0x9a462a)).child(reason.clone()))
                    .child("この端末で GitHub CLI を使います。未ログインならターミナルで次を実行し、ログイン後に再確認してください。")
                    .child(div().p_3().rounded_md().bg(rgb(SOFT)).child("fuzukue --github-login"))
                    .child(label("インストール前は gh auth login --hostname github.com --web を使えます。"));
            }
            State::Idle if linked.is_none() => {
                panel = panel.child("標準アプリをこの端末だけで使っています。")
            }
            State::Idle => {}
        }
        if !self.github.busy() {
            let actions = h_flex()
                .flex_wrap()
                .gap_2()
                .child(btn(
                    "check-starters",
                    "ログイン先を再確認",
                    false,
                    cx,
                    |s, w, cx| s.open_github(w, cx),
                ))
                .when(linked.is_some(), |a| {
                    a.child(btn(
                        "unlink-starters",
                        "この端末の連携を解除",
                        false,
                        cx,
                        |s, _, cx| s.link_starters(true, cx),
                    ))
                });
            panel = panel.child(actions);
            if linked.is_some() {
                panel = panel.child(label("連携を解除しても GitHub の Fork や提案は残ります。"));
            }
        }
        panel.into_any_element()
    }
}
