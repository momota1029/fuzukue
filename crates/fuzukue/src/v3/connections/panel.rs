use super::*;
use crate::appearance::rgb;
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex, WindowExt as _,
    },
    div,
};
const GREEN: u32 = 0x126759;
const MUTED: u32 = 0x637876;
const ERROR: u32 = 0xb34b35;

pub(crate) fn open(desk: &Desk, w: &mut Window, cx: &mut Cx) {
    let Some(host) = desk.workspace.upgrade() else {
        return;
    };
    let panel = cx.new(|cx: &mut Context<Panel>| {
        cx.observe_in(&host, w, |panel, host, w, cx| {
            if let Some(site) = &panel.submitted {
                let state = &host.read(cx).links;
                if !state.pending.contains(&site.name) {
                    if state.book.sites.contains(site)
                        && panel.input(cx).ok().as_ref() == Some(site)
                    {
                        for field in [&panel.name, &panel.address, &panel.tls] {
                            field.update(cx, |e, cx| e.set_value("", w, cx));
                        }
                    }
                    panel.submitted = None;
                }
            }
            cx.notify();
        })
        .detach();
        let name = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-connection-name")));
        let address = cx.new(|cx| InputState::new(w, cx).placeholder("192.168.1.20:39741"));
        let tls = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-connection-tls")));
        for field in [&name, &address, &tls] {
            cx.subscribe_in(field, w, |s, _, e, w, cx| match e {
                InputEvent::PressEnter { .. } if !w.has_marked_text(cx) => s.add(w, cx),
                InputEvent::Change => {
                    s.error.clear();
                    cx.notify()
                }
                _ => {}
            })
            .detach();
        }
        Panel {
            host,
            name,
            address,
            tls,
            submitted: None,
            confirm: None,
            error: String::new(),
        }
    });
    w.open_dialog(cx, move |d, w, _| {
        d.title(tr!("v3-connections"))
            .w((w.viewport_size().width - px(44.)).min(px(680.)))
            .on_ok(|_, _, _| false)
            .child(panel.clone())
    });
}

struct Panel {
    host: Entity<Workspace>,
    name: Entity<InputState>,
    address: Entity<InputState>,
    tls: Entity<InputState>,
    submitted: Option<Site>,
    confirm: Option<String>,
    error: String,
}

impl Panel {
    fn input(&self, cx: &Context<Self>) -> Result<Site> {
        Site::parse(
            &self.name.read(cx).value(),
            &self.address.read(cx).value(),
            &self.tls.read(cx).value(),
        )
    }

    fn add(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.submitted.is_some() {
            return;
        }
        let result = (|| -> Result<()> {
            let site = self.input(cx)?;
            let host = self.host.read(cx);
            let links = &host.links;
            ensure!(
                !(site.name == "WSL" && links.wsl().is_some())
                    && !links
                        .book
                        .sites
                        .iter()
                        .any(|v| v.name == site.name || v.address == site.address)
                    && !host.desks[0]
                        .read(cx)
                        .servers
                        .items
                        .iter()
                        .any(|(name, e)| name == &site.name || e.address() == site.address),
                tr!("v3-connection-duplicate")
            );
            self.submitted = Some(site.clone());
            self.host
                .update(cx, |s, cx| s.connect_site(Target::Remote(site), w, cx));
            Ok(())
        })();
        self.error = result.err().map(|e| e.to_string()).unwrap_or_default();
        self.confirm = None;
        cx.notify()
    }
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = self.host.read(cx);
        let links = &host.links;
        let servers = &host.desks[0].read(cx).servers;
        let mut rows = v_flex()
            .id("connection-list")
            .gap_1()
            .min_h_0()
            .max_h((w.viewport_size().height - px(406.)).clamp(px(105.), px(280.)))
            .overflow_y_scroll();
        let mut names = servers
            .items
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        if links.wsl().is_some() && !names.iter().any(|n| n == "WSL") {
            names.push("WSL".into());
        }
        for site in &links.book.sites {
            if !names.contains(&site.name) {
                names.push(site.name.clone());
            }
        }
        for (i, name) in names.into_iter().enumerate() {
            let id = servers.items.iter().position(|(n, _)| n == &name);
            let active = id == Some(host.active);
            let pending = links.pending.contains(&name);
            let wsl = name == "WSL" && links.wsl().is_some();
            let target = if wsl {
                links.wsl()
            } else {
                links
                    .book
                    .sites
                    .iter()
                    .find(|site| site.name == name)
                    .cloned()
                    .map(Target::Remote)
            };
            let detail = if pending {
                tr!("v3-connection-pending").to_owned()
            } else if let Some(id) = id {
                let (_, endpoint) = &servers.items[id];
                let up = host.desks[id].read(cx).online;
                let where_to = if roots::key(endpoint).is_some() {
                    tr!("v3-connection-desktop").to_owned()
                } else {
                    endpoint.address().to_string()
                };
                format!(
                    "{}  ·  {where_to}",
                    if up {
                        tr!("v3-connection-online")
                    } else {
                        tr!("v3-connection-pending")
                    }
                )
            } else if let Some(Target::Remote(site)) = &target {
                site.address.to_string()
            } else {
                tr!("v3-connection-wsl").to_owned()
            };
            let saved = if wsl {
                links
                    .book
                    .launch
                    .as_deref()
                    .is_some_and(|n| n.ends_with("+wsl"))
                    || links.child.is_some()
            } else {
                target.is_some()
            };
            let mut row = h_flex().gap_2().child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_semibold()
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .truncate()
                            .child(detail),
                    ),
            );
            if let Some(id) = id {
                if active {
                    row = row.child(
                        div()
                            .text_sm()
                            .text_color(rgb(GREEN))
                            .child(tr!("v3-connection-current")),
                    );
                } else {
                    row = row.child(
                        Button::new(format!("switch-site-{i}"))
                            .label(tr!("v3-open"))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.host.update(cx, |h, cx| h.activate(id, w, cx));
                                w.close_dialog(cx)
                            })),
                    );
                }
            } else if let Some(target) = target {
                row = row.child(
                    Button::new(format!("connect-site-{i}"))
                        .label(if saved {
                            tr!("v3-connection-retry")
                        } else {
                            tr!("v3-connection-enable")
                        })
                        .disabled(pending)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.error.clear();
                            s.confirm = None;
                            s.host
                                .update(cx, |h, cx| h.connect_site(target.clone(), w, cx));
                        })),
                );
            }
            let confirm = self.confirm.as_ref() == Some(&name);
            if saved && id != Some(0) {
                let remove = name.clone();
                row = row.child(
                    Button::new(format!("remove-site-{i}"))
                        .label(if confirm {
                            tr!("v3-connection-forget")
                        } else {
                            tr!("v3-remove")
                        })
                        .when(confirm, |b| b.danger())
                        .disabled(pending)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.error.clear();
                            if confirm {
                                let r = s.host.update(cx, |h, cx| h.disconnect(&remove, w, cx));
                                if let Err(e) = r {
                                    s.error = e.to_string();
                                }
                                s.confirm = None;
                            } else {
                                s.confirm = Some(remove.clone());
                            }
                            cx.notify();
                        })),
                );
            }
            rows = rows.child(
                v_flex()
                    .flex_none()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .when(active, |d| d.bg(rgb(0xe5f3ee)))
                    .child(row)
                    .when_some(links.errors.get(&name), |d, error| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(rgb(ERROR))
                                .whitespace_normal()
                                .child(error.clone()),
                        )
                    })
                    .when(confirm, |d| {
                        d.child(div().text_xs().whitespace_normal().child(if wsl {
                            tr!("v3-connection-wsl-stop")
                        } else {
                            tr!("v3-connection-remove-tip")
                        }))
                    }),
            );
        }
        let message = if !self.error.is_empty() {
            self.error.clone()
        } else {
            links
                .read_error
                .clone()
                .unwrap_or_else(|| links.message.clone())
        };
        let pending = links.pending.iter().any(|n| n != "WSL");
        v_flex()
            .gap_3()
            .child(rows)
            .child(div().h(px(1.)).bg(rgb(0xdce7e5)))
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(tr!("v3-connection-add")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().w(px(200.)).child(Input::new(&self.name)))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.address))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.tls)))
                    .child(
                        Button::new("connect-remote")
                            .primary()
                            .label(if pending {
                                tr!("v3-connection-pending")
                            } else {
                                tr!("v3-connection-save")
                            })
                            .disabled(pending || self.address.read(cx).value().trim().is_empty())
                            .on_click(cx.listener(|s, _, w, cx| s.add(w, cx))),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .whitespace_normal()
                    .text_color(rgb(MUTED))
                    .child(tr!("v3-connection-tip")),
            )
            .when(!message.is_empty(), |d| {
                d.child(
                    div()
                        .text_sm()
                        .text_color(rgb(ERROR))
                        .whitespace_normal()
                        .child(message),
                )
            })
            .when(links.launch.choice.is_some(), |d| {
                d.child(
                    h_flex()
                        .gap_2()
                        .justify_between()
                        .child(div().text_sm().child(if links.book.launch.is_none() {
                            tr!("v3-connection-next")
                        } else {
                            tr!("v3-connection-remember")
                        }))
                        .child(
                            Button::new("choose-start")
                                .ghost()
                                .label(tr!("v3-connection-choose"))
                                .disabled(links.book.launch.is_none())
                                .on_click(cx.listener(|s, _, _, cx| {
                                    let r = s.host.update(cx, |h, cx| {
                                        let result = h.links.edit(|b| b.launch = None);
                                        cx.notify();
                                        result
                                    });
                                    if let Err(e) = r {
                                        s.error = e.to_string();
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
}
