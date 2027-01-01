//! Additive Yumark navigation metadata. Ordinary outgoing links remain
//! usable with older canvases and when a malformed node is rejected.
use super::links::Link;
use fuzukue_v3::PreviewSite as Site;
use gpui_kit::{div, prelude::*, relative, Div};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Deserialize)]
struct Place {
    id: usize,
    site: Site,
    title: String,
}

#[derive(Deserialize)]
struct Use {
    site: Site,
    group: Option<usize>,
    section: String,
    excerpt: String,
}

#[derive(Deserialize)]
struct Target {
    title: String,
    sites: Vec<Site>,
    contents: Vec<Place>,
    uses: Vec<Use>,
    before: Option<Place>,
    after: Option<Place>,
}

#[derive(Deserialize)]
struct Row {
    id: usize,
    target: usize,
    site: Site,
    body: Site,
}

#[derive(Deserialize)]
struct Raw {
    version: u32,
    targets: Vec<Target>,
    rows: Vec<Row>,
    peers: BTreeMap<usize, Vec<Place>>,
    hover: u32,
    underline: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub site: Site,
    pub text: String,
    pub group: Option<usize>,
    pub section: String,
}

impl Entry {
    fn simple(site: Site, text: String) -> Self {
        Self {
            site,
            text,
            group: None,
            section: String::new(),
        }
    }
}

#[derive(Default, Debug)]
pub(super) struct Menu {
    pub title: String,
    pub fixed: Vec<Entry>,
    pub uses: Vec<Entry>,
}

pub(super) enum Action {
    Go(Site, Site),
    Choose(Site, Arc<Menu>),
}

struct Spot {
    site: Site,
    primary: Option<Site>,
    contents: usize,
    menu: Arc<Menu>,
}

#[derive(Default)]
pub(super) struct Relations {
    rows: Vec<Spot>,
    targets: Vec<Spot>,
    style: Option<(u32, bool)>,
}

fn contains(s: Site, x: f32, y: f32) -> bool {
    s.left <= x && x < s.right && s.top <= y && y < s.bottom
}

impl Relations {
    pub fn read(frame: &Value, page: usize, count: usize, width: f32, height: f32) -> Self {
        let Ok(r) = Raw::deserialize(&frame["navigation"]) else {
            return Self::default();
        };
        if r.version != 1 || r.hover > 0xffffff {
            return Self::default();
        }
        let valid = |s: Site| {
            s.valid(count)
                && s.right > s.left
                && s.bottom > s.top
                && s.left >= 0.
                && s.top >= 0.
                && s.right <= width
                && s.bottom <= height
        };
        let mut out = Self {
            style: Some((r.hover, r.underline)),
            ..Self::default()
        };
        for row in r.rows {
            if row.site.page != page || !valid(row.site) || !valid(row.body) {
                continue;
            }
            let mut menu = Menu::default();
            menu.fixed
                .push(Entry::simple(row.body, tr!("v3-paper-body").to_owned()));
            if let Some(peers) = r.peers.get(&row.target) {
                for p in peers {
                    if p.id == row.id {
                        menu.title = p.title.clone();
                        menu.fixed[0].text = format!("{} · {}", tr!("v3-paper-body"), p.title);
                    } else if valid(p.site) {
                        menu.fixed.push(Entry::simple(
                            p.site,
                            crate::waypoints::contents_name(p.site, &p.title),
                        ));
                    }
                }
            }
            out.rows.push(Spot {
                site: row.site,
                primary: Some(row.body),
                contents: 0,
                menu: Arc::new(menu),
            });
        }
        for node in r.targets {
            let mut menu = Menu {
                title: node.title.clone(),
                ..Menu::default()
            };
            for p in &node.contents {
                if valid(p.site) {
                    menu.fixed.push(Entry::simple(
                        p.site,
                        crate::waypoints::contents_name(p.site, &node.title),
                    ));
                }
            }
            let n = menu.fixed.len();
            for (dir, place) in [("‹", node.before), ("›", node.after)] {
                if let Some(p) = place.filter(|p| valid(p.site)) {
                    menu.fixed
                        .push(Entry::simple(p.site, format!("{dir}  {}", p.title)));
                }
            }
            for u in node.uses.into_iter().filter(|u| valid(u.site)) {
                menu.uses.push(Entry {
                    site: u.site,
                    text: u.excerpt,
                    group: u.group,
                    section: u.section,
                });
            }
            if menu.uses.is_empty() && menu.fixed.is_empty() {
                continue;
            }
            let primary = if n == 1 {
                Some(menu.fixed[0].site)
            } else if n == 0 && menu.uses.len() == 1 {
                Some(menu.uses[0].site)
            } else {
                None
            };
            let menu = Arc::new(menu);
            for site in node
                .sites
                .into_iter()
                .filter(|s| s.page == page && valid(*s))
            {
                out.targets.push(Spot {
                    site,
                    primary,
                    contents: n,
                    menu: menu.clone(),
                });
            }
        }
        out
    }

    pub fn hit(
        &self,
        links: &[Link],
        point: (f32, f32),
        size: (f32, f32),
        choose: bool,
        last: Option<Site>,
    ) -> Option<Action> {
        let (x, y) = (point.0 * size.0, point.1 * size.1);
        let row = self.rows.iter().find(|s| contains(s.site, x, y));
        let target = self.targets.iter().find(|s| contains(s.site, x, y));
        let forward = links.iter().find(|l| l.contains(point));
        // Explicit linked text inside a theorem keeps its ordinary action.
        if row.is_none() && (!choose || target.is_none()) {
            if let Some(l) = forward {
                return Some(Action::Go(l.origin, l.target));
            }
        }
        let s = row.or(target)?;
        if !choose {
            let preferred =
                last.filter(|old| s.menu.fixed[..s.contents].iter().any(|e| e.site == *old));
            if let Some(to) = preferred.or(s.primary) {
                return Some(Action::Go(s.site, to));
            }
        }
        Some(Action::Choose(s.site, s.menu.clone()))
    }

    pub fn cursors(
        &self,
        links: &[Link],
        width: f32,
        height: f32,
        index: Option<&Arc<crate::waypoints::Index>>,
        cx: &gpui_kit::Context<super::sheet::Paper>,
    ) -> Vec<gpui_kit::AnyElement> {
        let (rgb, line) = self.style.unwrap_or((0x168773, false));
        let decorate = |d: Div| {
            d.cursor_pointer()
                .when(line, |d| {
                    d.border_b_1()
                        .border_color(gpui_kit::rgba((rgb << 8) | 0x9f))
                })
                .hover(move |d| d.bg(gpui_kit::rgba((rgb << 8) | 0x25)))
        };
        let hint = |d: Div, site: Site, dest: Option<Site>, n: usize| {
            let Some(idx) = index else {
                return d.into_any_element();
            };
            let from = idx.nearest(site);
            let linked = from
                .filter(|&k| {
                    idx.rows[k].role != crate::waypoints::Role::Body && idx.rows[k].site == site
                })
                .and_then(|k| idx.target(k));
            let Some(i) = linked
                .or_else(|| dest.and_then(|s| idx.nearest(s)))
                .or_else(|| from.and_then(|k| idx.target(k)))
            else {
                return d.into_any_element();
            };
            let edition = idx.clone();
            d.id(("reference-hint", n))
                .on_hover(cx.listener(move |s, over: &bool, _, cx| {
                    s.preview_hover(&edition, i, site, *over, cx)
                }))
                .into_any_element()
        };
        let mut areas = Vec::new();
        for s in self.targets.iter().chain(&self.rows) {
            let a = s.site;
            areas.push(hint(
                decorate(
                    div()
                        .absolute()
                        .left(relative(a.left / width))
                        .top(relative(a.top / height))
                        .w(relative((a.right - a.left) / width))
                        .h(relative((a.bottom - a.top) / height)),
                ),
                a,
                None,
                areas.len(),
            ));
        }
        // Link text inside a statement takes precedence over the header.
        for l in links {
            areas.push(hint(
                decorate(l.cursor()),
                l.origin,
                Some(l.target),
                areas.len(),
            ));
        }
        areas
    }
}
