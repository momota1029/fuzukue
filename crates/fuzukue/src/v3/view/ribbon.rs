//! A common set of authoring controls. Slide-specific affordances are
//! derived from the composited page, never from the application or file name.
use super::*;
use crate::paper::board::{self, Command as Op, Patch};
use board::formatting::{self as fmt, Change as F, Content};
use gpui_kit::base::ElementExt as _;
use gpui_kit::{
    component::{
        input::{Textarea, TextareaState},
        menu::{ContextMenuExt as _, PopupMenuItem},
        WindowExt as _,
    },
    img, ObjectFit,
};
use insert::Item;
use std::sync::Arc;
mod office;

#[derive(Default)]
pub(super) struct State {
    pub kind: Option<bool>,
    pub fit_width: f32,
    pub library: bool,
    pub reference: bool,
    pub zoom: u32,
    tab: usize,
    layers: bool,
    notes_export: bool,
    cm: bool,
    chosen: Vec<usize>,
    folded: std::collections::BTreeSet<usize>,
    pub expanded: bool,
    pub handout: bool,
}
#[derive(Clone, Copy)]
enum DeckOp {
    New,
    Section,
    Duplicate,
    Delete,
    Move(usize),
    Title,
    Note,
}
#[derive(Clone)]
struct DragSlide {
    file: String,
    stamp: u64,
    index: usize,
}
impl Render for DragSlide {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .bg(rgb(GREEN))
            .text_color(rgb(PAPER))
            .rounded_md()
            .child(format!("スライド {}", self.index + 1))
    }
}
fn row(id: &'static str) -> gpui_kit::Stateful<Div> {
    h_flex()
        .id(id)
        .w_full()
        .h(px(38.))
        .px_2()
        .gap_1()
        .flex_none()
        .overflow_x_scroll()
        .bg(rgb(0xf7faf9))
        .border_b_1()
        .border_color(rgb(LINE))
}
fn divider() -> Div {
    div().flex_none().mx_1().w(px(1.)).h(px(19.)).bg(rgb(LINE))
}
fn tool(id: &str, title: &str, op: Op, on: bool, cx: &Cx) -> AnyElement {
    btn(id, title, on, cx, move |s, w, cx| {
        if !s.can_insert(cx) {
            return;
        }
        let good = s.paper.update(cx, |p, cx| p.operate(op, w, cx));
        if !good {
            s.status = match op {
                Op::Connect(_) => "接続する枠を始点、終点の順に Shift で2個選択。".into(),
                Op::GridEdit("merge") => {
                    "同じ行で結合する範囲をドラッグしてね。左端以外は空のセルが必要だよ。".into()
                }
                Op::GridEdit(_) => "行・列の範囲と紙面の空き、結合セルを確認してね。".into(),
                Op::Space(_) => "間隔をそろえるには枠を3個以上選択。".into(),
                Op::Step => "2個目以降の枠を選択。最初の枠の前には段階を作れません。".into(),
                _ => "この操作に対応する枠を選択してね。組版中は完了後にもう一度。".into(),
            }
        }
    })
}
impl Desk {
    pub(super) fn editing_slides(&self, cx: &Cx) -> bool {
        self.panes.paper() && self.navigator.writing && self.paper.read(cx).slides()
    }
    pub(super) fn slide_tabs(&self, cx: &Cx) -> AnyElement {
        let mut d = h_flex().gap_1().flex_none();
        if self.navigator.ribbon.library {
            d = d.child(btn("r-slides", "縮図", false, cx, |s, _, _| {
                s.navigator.ribbon.library = false
            }))
        }
        if self.navigator.ribbon.reference {
            d = d.child(btn("r-props", "書式", false, cx, |s, _, _| {
                s.navigator.ribbon.reference = false
            }))
        }
        let context = self.paper.read(cx).inspector(cx);
        let mut names = vec![
            "ホーム",
            "挿入",
            "デザイン",
            "配置",
            "表示",
            "発表",
            "ファイル",
            "参照",
        ];
        if let Some((kind, ..)) = context {
            names.push(kind)
        }
        let active = if self.navigator.ribbon.tab < names.len() {
            self.navigator.ribbon.tab
        } else {
            0
        };
        for (i, title) in names.into_iter().enumerate() {
            d = d.child(btn(
                &format!("ribbon-tab-{i}"),
                title,
                active == i,
                cx,
                move |s, _, _| s.navigator.ribbon.tab = i,
            ));
        }
        d.child(divider())
            .child(btn(
                "project-now",
                "▶ 投影",
                true,
                cx,
                Self::open_presentation,
            ))
            .into_any_element()
    }
    fn undo_button(&self, redo: bool, cx: &Cx) -> AnyElement {
        btn(
            if redo { "r-redo" } else { "r-undo" },
            if redo { "↷" } else { "↶" },
            false,
            cx,
            move |s, w, cx| {
                if !s.can_insert(cx) || w.has_marked_text(cx) {
                    return;
                }
                s.paper.update(cx, |p, cx| p.focus_source(cx));
                s.source.update(cx, |e, cx| {
                    e.focus(w, cx);
                    e.replay_history(!redo, w, cx)
                });
            },
        )
    }
    fn insert_tile(&self, name: &'static str, kind: Item, cx: &Cx) -> AnyElement {
        btn(&format!("ri-{name}"), name, false, cx, move |s, w, cx| {
            s.insert(kind, w, cx)
        })
    }
    pub(super) fn ribbon(&self, cx: &Cx) -> AnyElement {
        use Op::*;
        let p = self.paper.read(cx);
        let (_, _, grid, snap) = p.board_info();
        let z = &self.navigator.ribbon;
        let mut d = row("author-tools")
            .child(self.undo_button(false, cx))
            .child(self.undo_button(true, cx))
            .child(divider());
        let add = |name, kind| self.insert_tile(name, kind, cx);
        let action = |name: &'static str, op| tool(&format!("ro-{name}"), name, op, false, cx);
        let source = btn("r-code", "ソース", self.panes.code(), cx, |s, w, cx| {
            s.set_panes(s.panes.toggle_code(), w, cx)
        });
        if !p.slides() {
            for (i, title) in ["太字", "下線", "取消線", "数式", "本文", "見出し"]
                .into_iter()
                .enumerate()
            {
                d = d.child(btn(
                    &format!("body-tool-{i}"),
                    title,
                    false,
                    cx,
                    move |s, w, cx| {
                        s.paper.update(cx, |p, cx| p.format_button(i, w, cx));
                    },
                ));
            }
            if !self.remote {
                d = d
                    .child(btn(
                        "link-section",
                        "一枚にまとめる",
                        false,
                        cx,
                        |s, w, cx| s.attach_slide(w, cx),
                    ))
                    .child(btn(
                        "project-linked",
                        "共用スライドを表示",
                        false,
                        cx,
                        |s, w, cx| {
                            if let Some(deck) = board::linked_deck(&text(&s.source, cx)) {
                                s.present_source(Some(deck), w, cx)
                            } else {
                                s.status = "本文で段落を選び「一枚にまとめる」で追加してね。".into()
                            }
                        },
                    ));
            }
            return d
                .child(divider())
                .child(add("テキスト枠", Item::Text))
                .child(add("表の行", Item::Table))
                .child(add("図形", Item::Drawing))
                .child(add("画像", Item::Image))
                .child(self.composition_button(cx))
                .child(source)
                .into_any_element();
        }
        let context = p.inspector(cx);
        let tab = if z.tab == 8 && context.is_none() {
            0
        } else {
            z.tab
        };
        let draw = tool(
            "r-create-text",
            if p.placing_text() {
                "紙面をクリック／ドラッグ　Esc で中止"
            } else {
                "＋ 文字枠"
            },
            NewText,
            p.placing_text(),
            cx,
        );
        let format = |name: &'static str, op: F| action(name, Format(op));
        let menu = |id: &'static str, name: &str, tab: usize| {
            btn(id, name, false, cx, move |s, _, _| {
                s.navigator.ribbon.tab = tab
            })
        };
        let picker = |id: &'static str, name: &str, what| {
            btn(id, name, false, cx, move |s, w, cx| {
                s.value_dialog(what, w, cx)
            })
        };
        let layers = btn(
            "r-layers",
            "選択ウィンドウ",
            z.layers,
            cx,
            |s, _, _| {
                s.navigator.ribbon.reference = false;
                s.navigator.ribbon.layers ^= true;
            },
        );
        match tab {
            0 => {
                if let Some((kind, f, _, locked)) = context {
                    if locked {
                        return d
                            .child(action("ロック解除", Lock))
                            .child(layers)
                            .into_any_element();
                    }
                    if kind == "接続線" || kind == "図の書式" || kind == "図形の書式" {
                        d = d
                            .child(menu("r-ctx", kind, 8))
                            .child(action("編集", Edit))
                            .child(action("複製", Duplicate))
                            .child(action("削除", Delete))
                            .child(layers)
                            .child(draw);
                    } else {
                        d = d
                            .child(menu("r-family", &format!("{}  ▾", f.family()), 10))
                            .child(picker("r-pt", &format!("{} pt", f.pt), 0))
                            .child(format("A−", F::Delta(-1)))
                            .child(format("A＋", F::Delta(1)))
                            .child(divider());
                        for (title, k, active) in [
                            ("B", "strong", f.bold),
                            ("I", "textit", f.italic),
                            ("U", "underline", f.under),
                            ("S", "strike", f.strike),
                        ] {
                            d = d.child(tool(
                                &format!("r-style-{title}"),
                                title,
                                Format(F::Toggle(k)),
                                active,
                                cx,
                            ))
                        }
                        d = d
                            .child(
                                h_flex()
                                    .flex_none()
                                    .border_b_2()
                                    .border_color(rgb(f.ink.unwrap_or(0x232f3a)))
                                    .child(menu("r-palette", "文字色 ▾", 9)),
                            )
                            .child(menu("r-styles", "スタイル ▾", 2))
                            .child(divider())
                            .child(action("編集", Edit))
                            .child(action("複製", Duplicate))
                            .child(draw)
                            .child(action("コード", Source));
                    }
                } else {
                    d = d
                        .child(draw)
                        .child(add("＋ スライド", Item::Slide))
                        .child(menu("r-layouts", "レイアウト ▾", 11))
                        .child(divider())
                        .child(self.table_button(cx))
                        .child(add("画像", Item::Image))
                        .child(add("数式", Item::Formula))
                        .child(action("全選択", All))
                        .child(layers);
                }
            }
            1 => {
                d = d.child(draw);
                for (title, k) in [
                    ("矢印", "wire"),
                    ("直線", "line"),
                    ("抑制", "bar"),
                    ("両矢印", "both"),
                    ("四角形", "rect"),
                    ("角丸", "round"),
                    ("楕円", "ellipse"),
                    ("三角", "triangle"),
                    ("太矢印", "arrow"),
                ] {
                    d = d.child(tool(
                        &format!("draw-{k}"),
                        title,
                        Draw(k),
                        p.tool_name() == Some(k),
                        cx,
                    ))
                }
                if p.tool_name().is_some() {
                    d = d.child(label("紙面をドラッグ　Esc で中止"))
                }
                for (name, item) in [
                    ("画像", Item::Image),
                    ("数式", Item::Formula),
                    ("表の行", Item::Table),
                    ("新規スライド", Item::Slide),
                ] {
                    d = d.child(add(name, item));
                }
                d = d.child(self.table_button(cx)).child(btn(
                    "r-citation",
                    "リンク",
                    false,
                    cx,
                    |s, w, cx| s.link_dialog(w, cx),
                ));
            }
            2 => {
                d = d
                    .child(btn("r-master", "マスター", false, cx, |s, w, cx| {
                        s.master(w, cx)
                    }))
                    .child(btn(
                        "r-slide-bg",
                        "スライドの背景…",
                        false,
                        cx,
                        |s, w, cx| {
                            let Some((doc, slides)) = s.paper.read(cx).slide_data(cx) else {
                                return;
                            };
                            let Some(i) = slides
                                .iter()
                                .position(|r| r.first <= s.page && s.page <= r.last)
                            else {
                                return;
                            };
                            let now = board::compact::background(&doc, i).map_or(0xffffff, |v| v.1);
                            s.prompt_patch(
                                "スライドの背景　#RRGGBB / R,G,B",
                                format!("#{now:06X}"),
                                doc.clone(),
                                move |v| {
                                    board::compact::set_background(
                                        &doc,
                                        &slides[i],
                                        i,
                                        fmt::color(v)?,
                                    )
                                },
                                w,
                                cx,
                            )
                        },
                    ))
                    .child(menu("r-layout", "レイアウト", 11))
                    .child(btn("r-theme", "共通配色", false, cx, |s, w, cx| {
                        s.theme_dialog(w, cx)
                    }))
                    .child(divider());
                for (i, (name, pt, ..)) in fmt::ROLES.iter().enumerate() {
                    d = d.child(tool(
                        &format!("role{i}"),
                        &format!("{name} {pt}"),
                        Format(F::Role(i)),
                        false,
                        cx,
                    ))
                }
            }
            6 => {
                d = d
                    .child(btn(
                        "r-pptx",
                        "PowerPoint 書き出し…",
                        true,
                        cx,
                        |s, w, cx| s.powerpoint(false, w, cx),
                    ))
                    .child(btn(
                        "r-pptx-notes",
                        if self.navigator.ribbon.notes_export {
                            "✓ ノートを含める"
                        } else {
                            "ノートなし"
                        },
                        self.navigator.ribbon.notes_export,
                        cx,
                        |s, _, _| {
                            s.navigator.ribbon.notes_export = !s.navigator.ribbon.notes_export
                        },
                    ))
                    .child(btn(
                        "r-open-pptx",
                        "PPTX から別稿を作成…",
                        false,
                        cx,
                        |s, w, cx| s.powerpoint(true, w, cx),
                    ))
                    .child(divider())
                    .child(source);
                for (name, kind) in [("PDF", "pdf"), ("TeX", "tex"), ("TeX 一式", "zip")] {
                    d = d.child(btn(
                        &format!("r-export-{kind}"),
                        name,
                        false,
                        cx,
                        move |s, w, cx| s.export(kind, w, cx),
                    ))
                }
            }
            7 => {
                d = d
                    .child(btn(
                        "r-add-link",
                        "原著へのリンク",
                        false,
                        cx,
                        |s, w, cx| s.link_dialog(w, cx),
                    ))
                    .child(btn(
                        "r-library-links",
                        "資料・コメント",
                        z.reference,
                        cx,
                        |s, _, cx| s.ribbon_reference(cx),
                    ))
                    .child(source)
            }
            8 => {
                match context.as_ref().map(|v| v.0) {
                    Some("接続線") => {
                        d = d
                            .child(action("矢印 →", Wire(1)))
                            .child(action("抑制 ⊣", Wire(2)))
                            .child(action("破線", Wire(3)))
                            .child(action("直線", Wire(4)))
                            .child(action("両矢印", Wire(5)))
                            .child(action("接続解除", Detach))
                            .child(action("反転", Reverse))
                            .child(menu("wire-color", "線の色", 9))
                            .child(action("細", Attribute("line", "1")))
                            .child(action("太", Attribute("line", "3")))
                    }
                    Some("図の書式") => {
                        d = d
                            .child(action("トリミング ＋", Crop(5)))
                            .child(action("−", Crop(-5)))
                            .child(action("左回転", Rotate(-15)))
                            .child(action("右回転", Rotate(15)))
                    }
                    Some("図形の書式") if p.compact_kind().is_some() => {
                        d = d
                            .child(picker("shape-fill", "塗りつぶし…", 2))
                            .child(action("塗りなし", Attribute("fill", "\"none\"")))
                            .child(action("枠なし", Attribute("stroke", "\"none\"")))
                            .child(action("細線", Attribute("line", "1")))
                            .child(action("太線", Attribute("line", "3")))
                            .child(picker("shape-size", "文字サイズ", 0))
                            .child(menu("shape-ink", "文字色", 9))
                            .child(action("文字入力", Edit))
                    }
                    Some("テーブル") if p.compact_kind() == Some("table") => {
                        d = d
                            .child(picker("cell-fill", "セルの塗りつぶし…", 2))
                            .child(menu("table-ink", "文字色", 9))
                            .child(action("行", Scope(1)))
                            .child(action("列", Scope(2)))
                            .child(action("表全体", Scope(3)))
                            .child(action("結合", GridEdit("merge")))
                            .child(action("分割", GridEdit("split")))
                            .child(action("行＋", GridEdit("addrow")))
                            .child(action("行−", GridEdit("delrow")))
                            .child(action("列＋", GridEdit("addcol")))
                            .child(action("列−", GridEdit("delcol")))
                    }
                    Some("テーブル") => {
                        d = d
                            .child(action("列幅 −", Column(-4)))
                            .child(action("列幅 ＋", Column(4)))
                            .child(menu("table-ink", "セル文字色", 9))
                            .child(format("見出し", F::Toggle("strong")))
                            .child(format("網掛け", F::Fill(0xf2f2f2)))
                            .child(label("境界をドラッグで列幅変更"))
                    }
                    Some("文字の書式") => {
                        d = d
                            .child(action("文字に合わせる", Fit(1)))
                            .child(action("幅を固定", Fit(2)))
                            .child(action("枠を固定", Fit(3)))
                            .child(format("左揃え", F::Justify("left")))
                            .child(format("中央", F::Justify("center")))
                            .child(format("右揃え", F::Justify("right")))
                            .child(format("書式クリア", F::Clear))
                    }
                    _ => {
                        d = d
                            .child(action("編集", Edit))
                            .child(action("ソース", Source))
                    }
                }
                d = d
                    .child(divider())
                    .child(action("前面", Layer(true)))
                    .child(action("背面", Layer(false)))
                    .child(layers);
            }
            9 => {
                d = d.child(label("テーマ")).gap(px(3.));
                for (i, (_, c)) in fmt::COLORS
                    .into_iter()
                    .chain([("up", fmt::UP), ("down", fmt::DOWN), ("gray", 0x595959)])
                    .enumerate()
                {
                    if i == 12 {
                        d = d.child(divider()).child(label("↑ ↓"))
                    }
                    d = d.child(
                        div()
                            .id(("color", i))
                            .flex_none()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(0xc8d3d0))
                            .bg(rgb(c))
                            .size(px(22.))
                            .cursor_pointer()
                            .hover(|d| d.border_2().border_color(rgb(INK)))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                if s.can_insert(cx)
                                    && s.paper
                                        .update(cx, |p, cx| p.operate(Format(F::Ink(c)), w, cx))
                                {
                                    s.navigator.ribbon.tab = 0
                                } else {
                                    s.status = "先に文字枠かセルを選択してね。".into()
                                }
                                cx.notify()
                            })),
                    )
                }
                d = d.child(picker("r-custom", "HEX / RGB…", 1)).child(picker(
                    "r-fill",
                    "背景色…",
                    2,
                ));
            }
            10 => {
                d = d
                    .child(format("ゴシック", F::Family(true)))
                    .child(format("明朝", F::Family(false)))
                    .child(format("太字", F::Toggle("strong")))
                    .child(divider());
                for n in [11, 13, 16, 17, 18, 20, 22, 24, 26, 30, 32, 36] {
                    d = d.child(tool(
                        &format!("r-size{n}"),
                        &n.to_string(),
                        Format(F::Point(n)),
                        false,
                        cx,
                    ))
                }
            }
            11 => {
                for (i, name) in [
                    "表紙",
                    "タイトルと本文",
                    "比較",
                    "作用機序",
                    "DEG 照合",
                    "考察",
                    "原著紹介",
                    "白紙",
                ]
                .into_iter()
                .enumerate()
                {
                    d = d.child(btn(
                        &format!("r-layout{i}"),
                        name,
                        false,
                        cx,
                        move |s, w, cx| s.add_layout(i, w, cx),
                    ))
                }
            }
            3 => {
                for (name, op) in [
                    ("左", Align(0, 0)),
                    ("中央", Align(0, 1)),
                    ("右", Align(0, 2)),
                    ("上", Align(1, 0)),
                    ("上下中央", Align(1, 1)),
                    ("下", Align(1, 2)),
                    ("横均等", Space(0)),
                    ("縦均等", Space(1)),
                    ("グループ", Group(true)),
                    ("解除", Group(false)),
                    ("前面", Layer(true)),
                    ("背面", Layer(false)),
                    ("接続 →", Connect(1)),
                    ("抑制 ⊣", Connect(2)),
                    ("破線", Connect(3)),
                ] {
                    d = d.child(action(name, op));
                }
            }
            4 => {
                d = d
                    .child(layers)
                    .child(tool("r-grid", "グリッド", Grid, grid, cx))
                    .child(tool("r-snap", "吸着", Snap, snap, cx))
                    .child(btn(
                        "r-library",
                        "目次・履歴",
                        z.library,
                        cx,
                        |s, _, _| s.navigator.ribbon.library ^= true,
                    ))
                    .child(btn(
                        "r-ref",
                        "資料・コメント",
                        z.reference,
                        cx,
                        |s, _, cx| s.ribbon_reference(cx),
                    ))
                    .child(source)
                    .child(self.zoom_controls(cx));
            }
            _ => {
                d = d
                    .child(action("選択枠の前で区切る／解除", Step))
                    .child(btn(
                        "r-note",
                        "発表者ノート",
                        false,
                        cx,
                        |s, w, cx| s.current_slide(DeckOp::Note, w, cx),
                    ))
                    .child(btn(
                        "r-handout",
                        "配布用一覧",
                        z.handout,
                        cx,
                        |s, _, _| s.navigator.ribbon.handout ^= true,
                    ))
                    .child(btn(
                        "r-present",
                        "投影・リハーサル",
                        true,
                        cx,
                        Self::open_presentation,
                    ));
            }
        }
        d.into_any_element()
    }
    fn zoom_controls(&self, cx: &Cx) -> AnyElement {
        let zoom = self.navigator.ribbon.zoom;
        let ratio = self.sheet.0;
        h_flex()
            .flex_none()
            .child(btn("zoom-minus", "−", false, cx, move |s, _, cx| {
                let fitted = (f32::from(s.paper.read(cx).scroll_handle().bounds().size.width)
                    - 24.)
                    .min(s.navigator.ribbon.fit_width);
                let z = &mut s.navigator.ribbon.zoom;
                if *z == 0 {
                    *z = (100. * fitted / ratio.max(1.)).round() as u32
                }
                *z = z.saturating_sub(10).clamp(30, 220);
            }))
            .child(btn(
                "zoom-fit",
                if zoom == 0 {
                    "全体".into()
                } else {
                    format!("{zoom}%")
                },
                false,
                cx,
                |s, _, _| s.navigator.ribbon.zoom = 0,
            ))
            .child(btn("zoom-plus", "＋", false, cx, move |s, _, cx| {
                let fitted = (f32::from(s.paper.read(cx).scroll_handle().bounds().size.width)
                    - 24.)
                    .min(s.navigator.ribbon.fit_width);
                let z = &mut s.navigator.ribbon.zoom;
                if *z == 0 {
                    *z = (100. * fitted / ratio.max(1.)).round() as u32
                }
                *z = z.saturating_add(10).clamp(30, 220);
            }))
            .into_any_element()
    }
    fn slide_index(&self, cx: &Cx) -> usize {
        self.paper
            .read(cx)
            .slide_list()
            .iter()
            .position(|&(a, b, _)| a <= self.page && self.page < b)
            .unwrap_or(0)
    }
    fn after_slide(&mut self, i: usize, w: &mut Window, cx: &mut Cx) {
        let Some((source, deck)) = self.paper.read(cx).slide_data(cx) else {
            return;
        };
        let Some(slide) = deck.get(i) else { return };
        let n = board::nl(&source);
        let name = if source[slide.range.clone()]
            .lines()
            .any(|l| l.starts_with("\\frame["))
        {
            "frame"
        } else {
            "slide"
        };
        let at = slide.range.end;
        self.patch(
            &source,
            (
                at..at,
                if let Some((head, indent)) = crate::indent::slide(&source, at) {
                    format!(
                        "{n}{n}{head}\\{name}[新しいスライド]:{n}{indent}ここから書き始めよう。"
                    )
                } else {
                    format!("{n}{n}\\{name}[新しいスライド]{{{n}ここから書き始めよう。{n}}}")
                },
            ),
            slide.last + 1,
            w,
            cx,
        )
    }
    fn current_slide(&mut self, op: DeckOp, w: &mut Window, cx: &mut Cx) {
        self.deck_op(self.slide_index(cx), op, w, cx)
    }
    fn patch(&mut self, source: &str, edit: Patch, page: usize, w: &mut Window, cx: &mut Cx) {
        if !self.can_insert(cx)
            || w.has_marked_text(cx)
            || self.source.read(cx).text() != source
            || source.get(edit.0.clone()).is_none()
        {
            return;
        }
        self.paper.update(cx, |p, cx| p.focus_source(cx));
        self.source.update(cx, |e, cx| {
            e.replace_range_atomically(edit.0, &edit.1, w, cx);
            e.focus(w, cx)
        });
        self.page = page;
        self.navigator.ribbon.chosen.clear();
        self.invalidate();
        cx.notify()
    }
    fn prompt_patch(
        &self,
        title: &'static str,
        initial: String,
        source: Arc<str>,
        change: impl Fn(&str) -> Option<Patch> + 'static,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if w.has_active_dialog(cx) || w.has_marked_text(cx) {
            return;
        }
        let field = cx.new(|cx| {
            TextareaState::new(w, cx)
                .default_value(initial)
                .auto_grow(2, 8)
        });
        let edit = field.clone();
        let owner = cx.weak_entity();
        let (file, page) = (self.file.clone(), self.page);
        let change = std::rc::Rc::new(change);
        w.open_dialog(cx, move |dialog, w, _| {
            let (input, owner, change, file, source) = (
                field.clone(),
                owner.clone(),
                change.clone(),
                file.clone(),
                source.clone(),
            );
            dialog
                .title(title)
                .w((w.viewport_size().width - px(40.)).min(px(620.)))
                .child(
                    v_flex()
                        .gap_2()
                        .child(Textarea::new(&field).aria_label(title))
                        .child(
                            h_flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    div()
                                        .id("r-cancel")
                                        .p_2()
                                        .cursor_pointer()
                                        .child("閉じる")
                                        .on_click(|_, w, cx| w.close_dialog(cx)),
                                )
                                .child(
                                    div()
                                        .id("r-apply")
                                        .p_2()
                                        .rounded_md()
                                        .bg(rgb(GREEN))
                                        .text_color(rgb(PAPER))
                                        .cursor_pointer()
                                        .child("適用")
                                        .on_click(move |_, w, cx| {
                                            if w.has_marked_text(cx) {
                                                return;
                                            }
                                            let value = input.read(cx).value().to_string();
                                            let _ = owner.update(cx, |s, cx| {
                                                if s.file != file
                                                    || s.source.read(cx).text() != source.as_ref()
                                                    || !s.can_insert(cx)
                                                {
                                                    s.status =
                                                        "原稿が変わったため適用しませんでした。"
                                                            .into();
                                                    cx.notify();
                                                    return;
                                                }
                                                if let Some(patch) = change(&value) {
                                                    w.close_dialog(cx);
                                                    s.patch(&source, patch, page, w, cx)
                                                } else {
                                                    s.status =
                                                        "入力値か括弧の対応を確認してね。".into();
                                                    cx.notify()
                                                }
                                            });
                                        }),
                                ),
                        ),
                )
        });
        edit.update(cx, |e, cx| e.focus(w, cx))
    }
    fn deck_op(&mut self, index: usize, op: DeckOp, w: &mut Window, cx: &mut Cx) {
        if !self.can_insert(cx) || w.has_marked_text(cx) {
            return;
        }
        let Some((s, deck)) = self.paper.read(cx).slide_data(cx) else {
            self.status = "組版後に直接編集できるスライドを選んでね。".into();
            return;
        };
        let Some(slide) = deck.get(index) else { return };
        let n = board::nl(&s);
        let mut target = slide.first;
        let patch = match op {
            DeckOp::New => return self.after_slide(index, w, cx),
            DeckOp::Section => {
                let at = slide.range.start;
                let (span, title) = section_at(&s, at).unwrap_or((at..at, String::new()));
                self.navigator.ribbon.folded.remove(&index);
                return self.prompt_patch(
                    "ここからのセクション名　空欄で解除",
                    title,
                    s,
                    move |v| {
                        let name = v.trim();
                        if name.contains(['\n', '\r']) {
                            return None;
                        }
                        Some((
                            span.clone(),
                            if name.is_empty() {
                                String::new()
                            } else {
                                format!("// fz-section: {name}{n}")
                            },
                        ))
                    },
                    w,
                    cx,
                );
            }
            DeckOp::Title => {
                let r = slide.title.clone();
                return self.prompt_patch(
                    "スライドのタイトル",
                    s[r.clone()].into(),
                    s,
                    move |v| board::balanced(v).then(|| (r.clone(), v.into())),
                    w,
                    cx,
                );
            }
            DeckOp::Note => {
                let range = slide.notes.clone();
                let at = slide.end;
                let initial = range
                    .as_ref()
                    .map(|r| s[r.clone()].to_string())
                    .unwrap_or_default();
                let source = s.clone();
                return self.prompt_patch(
                    "発表者ノート　投影には表示されません",
                    initial,
                    s,
                    move |value| {
                        if !board::balanced(value) {
                            return None;
                        }
                        if let Some(r) = &range {
                            return Some((r.clone(), value.into()));
                        }
                        let margin = crate::indent::slide(&source, at).map_or("", |(_, m)| m);
                        let mut changes =
                            vec![(at..at, format!("{n}{margin}\\speaker_notes{{{value}}}{n}"))];
                        if !source
                            .lines()
                            .take_while(|l| l.trim() != "...")
                            .any(|l| l.contains("speaker_notes") || l.contains("beamer::theme::*"))
                        {
                            let i = source.len() - source.trim_start_matches('\u{feff}').len();
                            changes.push((
                                i..i,
                                format!("use std::mark::beamer::theme::{{speaker_notes}}{n}"),
                            ));
                        }
                        board::combine(&source, changes)
                    },
                    w,
                    cx,
                );
            }
            DeckOp::Duplicate => {
                target = slide.last + 1;
                board::duplicate_slide(&s, slide)
            }
            DeckOp::Delete => {
                if deck.len() < 2 {
                    self.status = "最後の1枚は残してね。".into();
                    return;
                }
                let raw = &s[slide.range.clone()];
                let key = raw
                    .split("\\anchor(\"")
                    .skip(1)
                    .chain(raw.split("\\slide_label(\"").skip(1))
                    .filter_map(|v| v.split_once("\")").map(|p| p.0));
                for id in key {
                    let outside = format!("{}{}", &s[..slide.range.start], &s[slide.range.end..]);
                    if outside.contains(&format!("\"{id}\"")) {
                        self.status =
                            "他のスライドから参照中。リンク先を変更してから削除してね。".into();
                        return;
                    }
                }
                if index == deck.len() - 1 {
                    target = deck[index - 1].first
                }
                Some((slide.range.clone(), String::new()))
            }
            DeckOp::Move(to) => {
                let picked = &self.navigator.ribbon.chosen;
                let ids = if picked.contains(&index) {
                    picked.clone()
                } else {
                    vec![index]
                };
                if to >= deck.len() {
                    return;
                }
                let dest = if index < to { to + 1 } else { to };
                target = deck
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i < dest && !ids.contains(i))
                    .map(|(_, r)| r.last - r.first + 1)
                    .sum();
                board::reorder(&s, &deck, &ids, dest)
            }
        };
        if let Some(edit) = patch {
            self.patch(&s, edit, target, w, cx)
        }
    }
    fn attach_slide(&mut self, w: &mut Window, cx: &mut Cx) {
        let source: Arc<str> = text(&self.source, cx).into();
        let p = self.paper.read(cx);
        if !self.can_insert(cx) || p.checked(cx).is_none() {
            return;
        }
        let r = self.source.read(cx).selected_range();
        let Some(span) = board::paragraph_group(&source, r) else {
            self.status="本文の段落を選択してね。既にまとめた箇所と重なる場合はソースから範囲を調整できるよ。".into();
            return;
        };
        let nl = board::nl(&source);
        let body = source[span.clone()].to_owned();
        self.prompt_patch(
            "共用するスライドのタイトル",
            "要点".into(),
            source,
            move |title| {
                if title.trim().is_empty() || title.contains(['[', ']', '\n', '\r', '\\']) {
                    return None;
                }
                Some((
                    span.clone(),
                    format!("// fz-slide: {title}{nl}{body}{nl}// fz-end"),
                ))
            },
            w,
            cx,
        )
    }
    fn table_button(&self, cx: &Cx) -> AnyElement {
        btn("insert-grid", "表", false, cx, |s, w, cx| {
            if !s.can_insert(cx) {
                return;
            }
            let Some((at, _)) = s.paper.read(cx).insert_at(s.page, false, cx) else {
                return;
            };
            let source: Arc<str> = text(&s.source, cx).into();
            let doc = source.clone();
            let sheet = s.sheet;
            let frames = fuzukue_v3::layout::uses_frames(&doc);
            s.prompt_patch(
                "表を挿入　タブ区切りで貼り付け、改行で次の行へ",
                "項目\t値\t備考\nA\t—\t—\nB\t—\t—".into(),
                source,
                move |v| board::table(&doc, at, sheet, frames, v),
                w,
                cx,
            )
        })
    }
    fn link_dialog(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(span) = self.paper.read(cx).object_edit(cx) else {
            self.status = "出典を付ける文字枠を先に選んでね。".into();
            return;
        };
        let s: Arc<str> = text(&self.source, cx).into();
        let body = s[span.clone()].to_owned();
        let src = s.clone();
        self.prompt_patch(
            "選択枠の出典リンク　https://…",
            String::new(),
            s,
            move |v| {
                let url = url::Url::parse(v.trim()).ok()?;
                if !matches!(url.scheme(), "https" | "http") || v.contains(['"', '\\', '\n', '\r'])
                {
                    return None;
                }
                let mut edits = vec![(span.clone(), format!("\\link(\"{url}\")[{body}]"))];
                edits.extend(board::import(&src, "print"));
                board::combine(&src, edits)
            },
            w,
            cx,
        )
    }
    fn theme_dialog(&mut self, w: &mut Window, cx: &mut Cx) {
        let source: Arc<str> = text(&self.source, cx).into();
        let head = source.split("\n...").next().unwrap_or("");
        let mut spans = vec![];
        for (i, _) in head.match_indices("textcolor(") {
            if !head[..i]
                .split('\n')
                .next_back()
                .unwrap_or("")
                .trim_start()
                .starts_with("my ")
            {
                continue;
            }
            let start = i + 10;
            if let Some(end) = head[start..]
                .find(',')
                .and_then(|a| head[start + a + 1..].find(',').map(|b| a + b + 1))
                .and_then(|b| head[start + b + 1..].find(',').map(|c| b + c + 1))
            {
                let r = start..start + end;
                if rgb_values(&head[r.clone()]) {
                    spans.push(r)
                }
            }
        }
        if spans.is_empty() {
            self.status = "共通の textcolor 定義がないため、色を変える枠を選んでね。".into();
            return;
        }
        let initial = spans
            .iter()
            .map(|r| &head[r.clone()])
            .collect::<Vec<_>>()
            .join("\n");
        let doc = source.clone();
        self.prompt_patch(
            "共通の文字色　定義順に R,G,B を1行ずつ",
            initial,
            source,
            move |input| {
                let lines = input.lines().collect::<Vec<_>>();
                if lines.len() != spans.len() || !lines.iter().all(|v| rgb_values(v)) {
                    return None;
                }
                board::combine(
                    &doc,
                    spans
                        .iter()
                        .cloned()
                        .zip(lines.into_iter().map(String::from))
                        .collect(),
                )
            },
            w,
            cx,
        )
    }
    pub(super) fn thumb_strip(&self, width: f32, cx: &Cx) -> AnyElement {
        let paper = self.paper.read(cx);
        let list = paper.slide_list();
        let here = self.slide_index(cx);
        let stamp = paper.edition().unwrap_or(0);
        let mut col = v_flex()
            .id("slide-miniatures")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .px_2()
            .py_2()
            .gap_2();
        let info = paper.notes_data(cx);
        let mut folded = false;
        for (i, (first, end, name)) in list.iter().enumerate() {
            if let Some((_, title)) = info
                .as_ref()
                .and_then(|(s, slides)| section_at(s, slides.get(i)?.range.start))
            {
                folded = self.navigator.ribbon.folded.contains(&i);
                col = col.child(
                    label(format!("{}  {title}", if folded { "▸" } else { "▾" }))
                        .id(("section", i))
                        .flex_none()
                        .w_full()
                        .truncate()
                        .font_semibold()
                        .cursor_pointer()
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let list = &mut s.navigator.ribbon.folded;
                            if !list.remove(&i) {
                                list.insert(i);
                            }
                            cx.notify();
                        })),
                );
            }
            if folded {
                continue;
            }
            let picked = here == i || self.navigator.ribbon.chosen.contains(&i);
            let page = *end - 1;
            let node = DragSlide {
                file: self.file.clone(),
                index: i,
                stamp,
            };
            let owner = cx.weak_entity();
            let cache = self.paper.clone();
            let mut thumb = div()
                .on_prepaint(move |b, w, cx| {
                    if b.bottom() > px(0.) && b.top() < w.viewport_size().height {
                        cache.read(cx).visible_thumbnail(page);
                    }
                })
                .relative()
                .w_full()
                .aspect_ratio(self.sheet.0 / self.sheet.1)
                .border_2()
                .rounded_sm()
                .overflow_hidden()
                .border_color(rgb(if picked { GREEN } else { LINE }))
                .bg(rgb(PAPER));
            if let Some(image) = paper.thumbnail(if here == i { self.page } else { page }) {
                thumb = thumb.child(
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
            } else {
                thumb = thumb.child(label(name).p_2().text_size(px(11.)).whitespace_normal())
            }
            let num = if *end > *first + 1 {
                format!("{:02} · {}段階", i + 1, end - first)
            } else {
                format!("{:02}", i + 1)
            };
            col = col.child(
                v_flex()
                    .id(("mini", i))
                    .flex_none()
                    .w_full()
                    .gap_1()
                    .cursor_pointer()
                    .rounded_md()
                    .px_1()
                    .py_1()
                    .hover(|d| d.bg(rgb(0xe6eeeb)))
                    .when(picked, |d| d.bg(rgb(SOFT)))
                    .child(thumb)
                    .child(label(num).text_size(px(11.)).text_color(rgb(if picked {
                        GREEN
                    } else {
                        MUTED
                    })))
                    .on_click(cx.listener(move |s, ev: &gpui_kit::ClickEvent, w, cx| {
                        if s.paper.read(cx).edition() != Some(stamp) {
                            return;
                        }
                        if ev.modifiers().shift {
                            let chosen = &mut s.navigator.ribbon.chosen;
                            if chosen.is_empty() {
                                chosen.push(here)
                            }
                            if chosen.contains(&i) {
                                chosen.retain(|&k| k != i)
                            } else {
                                chosen.push(i)
                            }
                        } else {
                            s.navigator.ribbon.chosen.clear();
                            s.visit_page(page, w, cx);
                        }
                        cx.notify()
                    }))
                    .on_drag(node, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    .drag_over::<DragSlide>(|d, _, _, _| d.bg(rgb(0xb4dcd1)))
                    .on_drop(cx.listener(move |s, drag: &DragSlide, w, cx| {
                        if s.file == drag.file
                            && s.paper.read(cx).edition() == Some(drag.stamp)
                            && i != drag.index
                        {
                            s.deck_op(drag.index, DeckOp::Move(i), w, cx)
                        }
                    }))
                    .context_menu(move |mut menu, _, _| {
                        for (title, op) in [
                            ("タイトルを編集", DeckOp::Title),
                            ("セクション名を編集", DeckOp::Section),
                            ("複製", DeckOp::Duplicate),
                            ("新しいスライド", DeckOp::New),
                            ("削除", DeckOp::Delete),
                        ] {
                            let owner = owner.clone();
                            menu =
                                menu.item(PopupMenuItem::new(title).on_click(move |_, w, cx| {
                                    let owner = owner.clone();
                                    w.defer(cx, move |w, cx| {
                                        let _ = owner.update(cx, |s, cx| {
                                            if s.paper.read(cx).edition() != Some(stamp) {
                                                return;
                                            }
                                            s.deck_op(i, op, w, cx)
                                        });
                                    });
                                }));
                        }
                        menu
                    }),
            );
        }
        v_flex()
            .h_full()
            .w(px(width))
            .flex_none()
            .bg(rgb(0xf4f7f6))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                row("slide-heading")
                    .child(label(format!("スライド   {}", list.len())).font_semibold())
                    .child(div().flex_1())
                    .child(btn("switch-library", "目次", false, cx, |s, _, _| {
                        s.navigator.ribbon.library = true
                    })),
            )
            .child(col)
            .child(
                row("mini-options")
                    .child(self.insert_tile("＋", Item::Slide, cx))
                    .child(btn("mini-copy", "複製", false, cx, |s, w, cx| {
                        s.current_slide(DeckOp::Duplicate, w, cx)
                    }))
                    .child(btn("mini-up", "↑", false, cx, move |s, w, cx| {
                        s.current_slide(DeckOp::Move(here.saturating_sub(1)), w, cx)
                    }))
                    .child(btn("mini-down", "↓", false, cx, move |s, w, cx| {
                        s.current_slide(DeckOp::Move(here + 1), w, cx)
                    })),
            )
            .into_any_element()
    }
    pub(super) fn properties(&self, width: f32, cx: &Cx) -> AnyElement {
        use Op::*;
        let p = self.paper.read(cx);
        let (count, bounds, grid, snap) = p.board_info();
        let mut col = v_flex()
            .id("r-inspector")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_2()
            .p_3();
        let section = |s: &str| label(s).font_semibold().text_color(rgb(INK)).pt_1();
        let tools = |items: Vec<(&str, Op)>| {
            h_flex().flex_wrap().gap_1().children(
                items
                    .into_iter()
                    .map(|(name, cmd)| tool(&format!("prop-{name}"), name, cmd, false, cx)),
            )
        };
        if self.navigator.ribbon.layers {
            col = col
                .child(section("選択ウィンドウ"))
                .child(label("手前から順に表示"));
            for (i, name, picked, locked) in p.layers(cx) {
                col = col.child(
                    h_flex()
                        .w_full()
                        .flex_none()
                        .rounded_sm()
                        .when(picked, |v| v.bg(rgb(SOFT)))
                        .child(
                            label(format!(
                                "{}  {}",
                                if locked {
                                    "●".to_owned()
                                } else {
                                    (i + 1).to_string()
                                },
                                name
                            ))
                            .truncate()
                            .flex_1()
                            .min_w_0()
                            .id(("layer", i))
                            .py_2()
                            .cursor_pointer()
                            .on_click(cx.listener(
                                move |s, _, w, cx| {
                                    s.paper.update(cx, |p, cx| p.operate(Select(i), w, cx));
                                    cx.notify()
                                },
                            )),
                        ),
                );
            }
            col = col
                .child(tools(vec![
                    ("ロック／解除", Lock),
                    ("前面", Layer(true)),
                    ("背面", Layer(false)),
                ]))
                .child(btn(
                    "r-back-prop",
                    "書式に戻る",
                    true,
                    cx,
                    |s, _, _| s.navigator.ribbon.layers = false,
                ));
        } else if let Some(r) = bounds {
            if let Some(kind) = p.compact_kind() {
                if kind == "wire" {
                    col = col
                        .child(section("線の書式"))
                        .child(label(p.selection_label()))
                        .child(tools(vec![("接続解除", Detach), ("反転", Reverse)]))
                        .child(tools(vec![
                            ("矢印", Wire(1)),
                            ("抑制", Wire(2)),
                            ("破線", Wire(3)),
                        ]))
                        .child(tools(vec![
                            ("1 pt", Attribute("line", "1")),
                            ("2 pt", Attribute("line", "2")),
                            ("3 pt", Attribute("line", "3")),
                        ]))
                        .child(btn(
                            "prop-wire-color",
                            "線の色…",
                            false,
                            cx,
                            |s, w, cx| s.value_dialog(1, w, cx),
                        ))
                        .child(label("端をドラッグしてつなぐ"))
                        .child(label("中央で自由移動"));
                } else {
                    let grid = kind == "table";
                    if grid {
                        col = col
                            .child(section("セルの書式"))
                            .child(label(p.selection_label()))
                            .child(tools(vec![
                                ("行", Scope(1)),
                                ("列", Scope(2)),
                                ("表全体", Scope(3)),
                            ]))
                    } else {
                        col = col.child(section("図形の書式")).child(tools(vec![
                            ("四角", Attribute("shape", "\"rect\"")),
                            ("角丸", Attribute("shape", "\"round\"")),
                            ("楕円", Attribute("shape", "\"ellipse\"")),
                        ]))
                    }
                    col = col
                        .child(btn(
                            "prop-fill",
                            "塗りつぶし…",
                            false,
                            cx,
                            |s, w, cx| s.value_dialog(2, w, cx),
                        ))
                        .child(tools(vec![
                            ("透明", Attribute("fill", "\"none\"")),
                            ("白", Attribute("fill", "\"white\"")),
                            ("薄緑", Attribute("fill", "\"mint\"")),
                        ]))
                        .child(section(if grid { "罫線" } else { "枠線" }))
                        .child(tools(vec![
                            ("なし", Attribute("stroke", "\"none\"")),
                            ("濃紺", Attribute("stroke", "\"navy\"")),
                            ("濃緑", Attribute("stroke", "\"teal\"")),
                        ]))
                        .child(tools(vec![
                            ("1 pt", Attribute("line", "1")),
                            ("2 pt", Attribute("line", "2")),
                            ("3 pt", Attribute("line", "3")),
                        ]));
                    if grid {
                        col = col
                            .child(tools(vec![
                                ("結合", GridEdit("merge")),
                                ("分割", GridEdit("split")),
                            ]))
                            .child(tools(vec![
                                ("行を追加", GridEdit("addrow")),
                                ("行を削除", GridEdit("delrow")),
                            ]))
                            .child(tools(vec![
                                ("列を追加", GridEdit("addcol")),
                                ("列を削除", GridEdit("delcol")),
                            ]))
                            .child(tools(vec![
                                ("行高 −", RowHeight(-2)),
                                ("行高 ＋", RowHeight(2)),
                            ]))
                    }
                }
                col = col.child(line())
            }
            col = col
                .child(section(&format!(
                    "{}　{count} 個",
                    p.inspector(cx).map(|v| v.0).unwrap_or("選択中")
                )))
                .child(btn(
                    "r-unit",
                    if self.navigator.ribbon.cm {
                        "寸法　cm ▾"
                    } else {
                        "寸法　pt ▾"
                    },
                    false,
                    cx,
                    |s, _, _| s.navigator.ribbon.cm ^= true,
                ))
                .child(btn(
                    "r-bounds",
                    if self.navigator.ribbon.cm {
                        format!(
                            "幅 {:.2}　高さ {:.2}",
                            r.w as f32 * 2.54 / 72.,
                            r.h as f32 * 2.54 / 72.
                        )
                    } else {
                        format!("幅 {}　高さ {}", r.w, r.h)
                    },
                    false,
                    cx,
                    move |s, w, cx| s.geometry(r, w, cx),
                ))
                .child(label(if self.navigator.ribbon.cm {
                    format!(
                        "X {:.2}　Y {:.2}",
                        r.x as f32 * 2.54 / 72.,
                        r.y as f32 * 2.54 / 72.
                    )
                } else {
                    format!("X {}　Y {}", r.x, r.y)
                }))
                .child(tools(vec![
                    ("編集", Edit),
                    ("複製", Duplicate),
                    ("削除", Delete),
                ]))
                .child(line())
                .child(section("整列"))
                .child(tools(vec![
                    ("左", Align(0, 0)),
                    ("中央", Align(0, 1)),
                    ("右", Align(0, 2)),
                    ("上", Align(1, 0)),
                    ("上下中央", Align(1, 1)),
                    ("下", Align(1, 2)),
                ]))
                .child(tools(vec![("横均等", Space(0)), ("縦均等", Space(1))]))
                .child(line())
                .child(section("重なり・グループ"))
                .child(tools(vec![
                    ("前面", Layer(true)),
                    ("背面", Layer(false)),
                    ("まとめる", Group(true)),
                    ("解除", Group(false)),
                ]));
            if let Some((kind, f, mode, locked)) = p.inspector(cx) {
                col = col.child(tool(
                    "p-lock",
                    if locked {
                        "ロック解除"
                    } else {
                        "ロック"
                    },
                    Lock,
                    locked,
                    cx,
                ));
                if kind == "文字の書式" || kind == "テーブル" {
                    col = col
                        .child(line())
                        .child(section(&format!("{}　{} pt", f.family(), f.pt)))
                        .child(
                            h_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .size(px(15.))
                                        .rounded_sm()
                                        .bg(rgb(f.ink.unwrap_or(0x232f3a))),
                                )
                                .child(btn(
                                    "p-ink",
                                    format!("#{:06X}", f.ink.unwrap_or(0x232f3a)),
                                    false,
                                    cx,
                                    |s, w, cx| s.value_dialog(1, w, cx),
                                )),
                        );
                    if kind == "文字の書式" {
                        for (m, name) in [
                            (1, "文字に合わせる"),
                            (2, "幅を固定・自動高さ"),
                            (3, "枠を固定"),
                        ] {
                            col =
                                col.child(tool(&format!("p-fit-{m}"), name, Fit(m), mode == m, cx))
                        }
                    } else {
                        col = col.child(tools(vec![("列幅 −", Column(-4)), ("列幅 ＋", Column(4))]))
                    }
                }
            }
            if let Some((img, angle, crop, rotate)) = p.selected_kind(cx) {
                if rotate {
                    col = col
                        .child(section(&format!("回転　{angle}°")))
                        .child(tools(vec![
                            ("左 15°", Rotate(-15)),
                            ("右 15°", Rotate(15)),
                            ("戻す", Rotate(-angle)),
                        ]));
                }
                if img {
                    col = col
                        .child(section(&format!("トリミング　四辺 {crop}%")))
                        .child(tools(vec![
                            ("−5%", Crop(-5)),
                            ("＋5%", Crop(5)),
                            ("原寸", Crop(-45)),
                        ]));
                }
            }
            if count == 2 {
                col = col.child(section("接続線")).child(tools(vec![
                    ("→", Connect(1)),
                    ("⊣", Connect(2)),
                    ("破線", Connect(3)),
                ]))
            }
        } else {
            col = col
                .child(section("スライド"))
                .child(label(format!("{} × {} pt", self.sheet.0, self.sheet.1)))
                .child(btn(
                    "r-title",
                    "タイトルを編集",
                    false,
                    cx,
                    |s, w, cx| s.current_slide(DeckOp::Title, w, cx),
                ))
                .child(section("挿入"))
                .child(
                    h_flex().flex_wrap().children(
                        [
                            ("テキスト枠", Item::Text),
                            ("画像", Item::Image),
                            ("数式", Item::Formula),
                            ("四角", Item::Rect),
                            ("円", Item::Circle),
                            ("線", Item::Line),
                        ]
                        .into_iter()
                        .map(|(k, i)| {
                            btn(&format!("p-{k}"), k, false, cx, move |s, w, cx| {
                                if i == Item::Text {
                                    s.paper.update(cx, |p, cx| p.operate(NewText, w, cx));
                                } else {
                                    s.insert(i, w, cx)
                                }
                            })
                        }),
                    ),
                )
                .child(line())
                .child(section("紙面での操作"));
            for hint in [
                "クリックで選択",
                "ダブルクリックで編集",
                "Shift ＋ クリックで複数選択",
                "余白をドラッグして囲む",
                "⌘D  複製　 ⌘G  グループ化",
                "⌘ ＋ クリックでリンクへ",
            ] {
                col = col.child(label(hint))
            }
        }
        col = col.child(line()).child(
            h_flex()
                .child(tool("p-grid", "グリッド", Grid, grid, cx))
                .child(tool("p-snap", "吸着", Snap, snap, cx)),
        );
        v_flex()
            .h_full()
            .w(px(width))
            .flex_none()
            .border_l_1()
            .border_color(rgb(LINE))
            .child(
                row("r-prop-tabs")
                    .child(btn(
                        "r-list",
                        if self.navigator.ribbon.layers {
                            "‹ 書式"
                        } else {
                            "選択一覧"
                        },
                        self.navigator.ribbon.layers,
                        cx,
                        |s, _, _| s.navigator.ribbon.layers ^= true,
                    ))
                    .child(div().flex_1())
                    .child(btn("r-resources", "資料 ›", false, cx, |s, _, cx| {
                        s.ribbon_reference(cx)
                    })),
            )
            .child(col)
            .into_any_element()
    }
    pub(super) fn handout(&self, cx: &Cx) -> AnyElement {
        let p = self.paper.read(cx);
        let mut col = v_flex()
            .id("handout-list")
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(rgb(0xe9eeeb))
            .overflow_y_scroll()
            .gap_2()
            .p_3();
        col = col.child(
            h_flex()
                .flex_none()
                .child(label("配布用一覧　各スライドの最終段階"))
                .child(div().flex_1())
                .child(btn("r-normal", "編集に戻る", true, cx, |s, _, _| {
                    s.navigator.ribbon.handout = false
                })),
        );
        for (i, (_, end, title)) in p.slide_list().into_iter().enumerate() {
            let index = end - 1;
            let cache = self.paper.clone();
            let mut d = v_flex()
                .id(("handout", i))
                .on_prepaint(move |b, w, cx| {
                    if b.bottom() > px(0.) && b.top() < w.viewport_size().height {
                        cache.read(cx).visible_thumbnail(index);
                    }
                })
                .w_full()
                .flex_none()
                .bg(rgb(PAPER))
                .p_2()
                .rounded_md()
                .gap_1()
                .cursor_pointer();
            if let Some(image) = p.thumbnail(index) {
                d = d.child(
                    div()
                        .relative()
                        .w_full()
                        .aspect_ratio(self.sheet.0 / self.sheet.1)
                        .child(
                            img(image)
                                .absolute()
                                .inset_0()
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        ),
                );
            } else {
                d = d.child(
                    div()
                        .w_full()
                        .bg(rgb(SOFT))
                        .aspect_ratio(self.sheet.0 / self.sheet.1),
                );
            }
            col = col.child(
                d.child(label(format!("{}　{title}", i + 1)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.navigator.ribbon.handout = false;
                        s.visit_page(index, w, cx);
                        cx.notify()
                    })),
            );
        }
        col.into_any_element()
    }
    pub(super) fn speaker_strip(&self, cx: &Cx) -> AnyElement {
        let here = self.slide_index(cx);
        let p = self.paper.read(cx);
        let slides = p.slide_list();
        let note = p
            .slide_data(cx)
            .and_then(|(s, list)| list.get(here)?.notes.clone().map(|r| s[r].to_string()))
            .unwrap_or("クリックして発表者ノートを追加".into());
        let expanded = self.navigator.ribbon.expanded;
        let mut d = row("notes-bar").child(btn(
            "r-expand",
            if expanded {
                "⌄ ノート"
            } else {
                "⌃ ノート"
            },
            false,
            cx,
            |s, _, _| s.navigator.ribbon.expanded ^= true,
        ));
        if !expanded {
            d = d.child(
                label(&note)
                    .id("note-peek")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .on_click(cx.listener(|s, _, w, cx| s.current_slide(DeckOp::Note, w, cx))),
            )
        }
        if let Some((a, b, _)) = slides.get(here) {
            if b - a > 1 {
                d = d.child(label(format!("段階 {} / {}", self.page - a + 1, b - a)))
            }
        }
        d = d
            .child(div().flex_1())
            .child(self.page_step(false, cx))
            .child(label(format!("{} / {}", here + 1, slides.len())))
            .child(self.page_step(true, cx))
            .child(divider())
            .child(self.zoom_controls(cx));
        v_flex()
            .w_full()
            .flex_none()
            .border_t_1()
            .border_color(rgb(LINE))
            .child(d)
            .when(expanded, |d| {
                d.child(
                    label(note)
                        .id("r-note-body")
                        .w_full()
                        .p_2()
                        .h(px(98.))
                        .overflow_y_scroll()
                        .whitespace_normal()
                        .cursor_pointer()
                        .on_click(cx.listener(|s, _, w, cx| s.current_slide(DeckOp::Note, w, cx))),
                )
            })
            .into_any_element()
    }
}
fn section_at(s: &str, at: usize) -> Option<(board::Span, String)> {
    let prefix = s.get(..at)?.strip_suffix(board::nl(s))?;
    let start = prefix.rfind('\n').map_or(0, |i| i + 1);
    let title = prefix[start..].strip_prefix("// fz-section: ")?;
    Some((start..at, title.to_string()))
}
fn rgb_values(s: &str) -> bool {
    s.split(',').count() == 3 && s.split(',').all(|v| v.trim().parse::<u8>().is_ok())
}

impl Desk {
    fn value_dialog(&mut self, what: usize, w: &mut Window, cx: &mut Cx) {
        let paper = self.paper.read(cx);
        let Some((_, f, ..)) = paper.inspector(cx) else {
            return;
        };
        let Some(target) = paper.style_target(cx) else {
            return;
        };
        let (name, initial) = match what {
            0 => ("文字サイズ　6～96 pt", f.pt.to_string()),
            1 => (
                if paper.compact_kind() == Some("wire") {
                    "線の色　#RRGGBB / R,G,B"
                } else {
                    "文字色　#RRGGBB または R,G,B"
                },
                format!("#{:06X}", f.ink.unwrap_or(0x232f3a)),
            ),
            _ => (
                match paper.compact_kind() {
                    Some("table") => "セルの塗りつぶし　#RRGGBB / R,G,B",
                    Some("shape") => "図形の塗りつぶし　#RRGGBB / R,G,B",
                    _ => "文字の背景色　#RRGGBB / R,G,B",
                },
                format!("#{:06X}", f.fill.unwrap_or(0xf2f2f2)),
            ),
        };
        self.prompt_patch(
            name,
            initial,
            text(&self.source, cx).into(),
            move |v| {
                target(match what {
                    0 => F::Point(v.trim().parse().ok()?),
                    1 => F::Ink(fmt::color(v)?),
                    _ => F::Fill(fmt::color(v)?),
                })
            },
            w,
            cx,
        )
    }
    fn geometry(&mut self, r: board::BoxPt, w: &mut Window, cx: &mut Cx) {
        let cm = self.navigator.ribbon.cm;
        let unit = if cm { 72f32 / 2.54 } else { 1. };
        let initial = [r.x, r.y, r.w, r.h]
            .map(|n| format!("{:.2}", n as f32 / unit))
            .join(", ");
        let Some(plan) = self.paper.read(cx).geometry_target(cx) else {
            return;
        };
        self.prompt_patch(
            if cm {
                "X, Y, 幅, 高さ （cm）"
            } else {
                "X, Y, 幅, 高さ （pt）"
            },
            initial,
            text(&self.source, cx).into(),
            move |v| {
                let [x, y, w, h] = v
                    .split(',')
                    .map(|s| {
                        s.trim()
                            .parse::<f32>()
                            .ok()
                            .filter(|x| x.is_finite() && *x >= 0. && *x <= 5000.)
                            .map(|x| (x * unit).round() as i32)
                    })
                    .collect::<Option<Vec<_>>>()?
                    .try_into()
                    .ok()?;
                if w < 4 || h < 4 {
                    return None;
                }
                plan(board::BoxPt { x, y, w, h })
            },
            w,
            cx,
        )
    }
    fn master(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some((s, list)) = self.paper.read(cx).slide_data(cx) else {
            return;
        };
        let Some(first) = list.first() else { return };
        let title = &s[first.title.clone()];
        let face = Content::parse(&s, title).face();
        let pt = if title.contains("\\size(") {
            face.pt
        } else {
            26
        };
        let initial = format!("{pt}\n#{:06X}", face.ink.unwrap_or(0x163652));
        let doc = s.clone();
        self.prompt_patch(
            "タイトルマスター　1行目に pt、2行目に色。個別に変更した見出しは維持",
            initial,
            s,
            move |v| {
                let (size, ink) = v.split_once('\n')?;
                let (size, ink) = (size.trim().parse::<i32>().ok()?, fmt::color(ink)?);
                let mut edits = vec![];
                for slide in &list {
                    let t = &doc[slide.title.clone()];
                    let f = Content::parse(&doc, t).face();
                    if f.ink != face.ink || f.pt != face.pt {
                        continue;
                    }
                    let value = fmt::change(&doc, t, None, F::Point(size), 656)?;
                    edits.push((
                        slide.title.clone(),
                        fmt::change(&doc, &value, None, F::Ink(ink), 656)?,
                    ));
                }
                edits.extend(board::import(&doc, "print"));
                board::combine(&doc, edits)
            },
            w,
            cx,
        )
    }
    fn add_layout(&mut self, layout: usize, w: &mut Window, cx: &mut Cx) {
        let Some((s, deck)) = self.paper.read(cx).slide_data(cx) else {
            return;
        };
        let Some(slide) = deck.get(self.slide_index(cx)) else {
            return;
        };
        if let Some(edit) = fmt::layout(&s, slide, layout, self.sheet) {
            self.patch(&s, edit, slide.last + 1, w, cx);
            self.navigator.ribbon.tab = 0
        }
    }
}
