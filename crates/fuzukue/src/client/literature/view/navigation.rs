use gpui_kit::{base::Disableable as _, point, PathBuilder};

use super::*;
use crate::literature::{navigation::*, reading};

#[derive(Default)]
pub(super) struct Navigation {
    pub(super) visible: bool,
    tags_visible: bool,
    tags: Vec<(usize, usize)>,
    map: Option<usize>,
    graph: Load<Map>,
    route: Option<usize>,
    sections: Load<Route>,
    selected_sections: HashSet<usize>,
    node: Option<String>,
    map_filter: bool,
    map_claims: HashSet<String>,
    map_records: HashSet<String>,
    task: Option<Task<()>>,
    reading_task: Option<Task<()>>,
    reading_notice: Option<&'static str>,
}

impl Navigation {
    fn update_map_entries(&mut self) {
        self.map_claims.clear();
        self.map_records.clear();
        if let Load::Ready(map) = &self.graph {
            for edge in map.edges_for(self.node.as_deref()) {
                self.map_claims.extend(edge.claims.iter().cloned());
                self.map_records.extend(edge.evidence.iter().cloned());
            }
        }
    }

    pub(super) fn matches(&self, entry: &Entry) -> bool {
        matches_tags(entry, &self.tags)
            && (!self.map_filter
                || match entry.kind {
                    Kind::Claim => self.map_claims.contains(&entry.id),
                    Kind::Record => self.map_records.contains(&entry.id),
                    Kind::Source => false,
                })
    }
}

impl Literature {
    pub(super) fn navigate(&mut self, route: bool, index: usize, cx: &mut Context<Self>) {
        let Load::Ready((location, manifest)) = &self.manifest else {
            return;
        };
        let descriptors = if route {
            &manifest.routes
        } else {
            &manifest.maps
        };
        let Some(descriptor) = descriptors.get(index) else {
            return;
        };
        let locator = location.navigation(&manifest.generation, route, index);
        let (id, generation, address) = (
            descriptor.id.clone(),
            manifest.generation.clone(),
            self.address,
        );
        self.navigation.visible = true;
        self.navigation.selected_sections.clear();
        if route {
            self.navigation.route = Some(index);
            self.navigation.sections = Load::Loading;
            if matches!(self.navigation.graph, Load::Loading) {
                self.navigation.map = None;
                self.navigation.map_filter = false;
                self.filter();
            }
        } else {
            self.navigation.route = None;
            self.navigation.node = None;
            self.navigation.sections = Load::Loading;
            self.navigation.map = Some(index);
            self.navigation.graph = Load::Loading;
            self.navigation.update_map_entries();
            self.filter();
        }
        self.navigation.task = Some(cx.spawn(async move |view, cx| {
            if route {
                let result = timely(load(address, locator, &id, &generation)).await;
                let _ = view.update(cx, |this, cx| {
                    this.navigation.sections = result.map_or(Load::Unavailable, Load::Ready);
                    cx.notify();
                });
            } else {
                let result = timely(load(address, locator, &id, &generation)).await;
                let _ = view.update(cx, |this, cx| {
                    this.navigation.graph = result.map_or(Load::Unavailable, Load::Ready);
                    this.navigation.update_map_entries();
                    if matches!(this.navigation.graph, Load::Unavailable) {
                        this.navigation.map_filter = false;
                    }
                    this.filter();
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }

    pub(super) fn navigation_controls(&self, index: &Manifest, cx: &Context<Self>) -> AnyElement {
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .when(!index.maps.is_empty() || !index.routes.is_empty(), |row| {
                        row.child(
                            self.button("literature-navigation", "literature-navigation")
                                .selected(self.navigation.visible)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.navigation.visible
                                        && this.navigation.map.is_none()
                                        && !index_has_routes_only(this)
                                    {
                                        this.navigate(false, 0, cx);
                                    } else {
                                        this.navigation.visible = !this.navigation.visible;
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!index.facets.is_empty(), |row| {
                        row.child(
                            self.button("literature-tags", "literature-tags")
                                .selected(
                                    self.navigation.tags_visible
                                        || !self.navigation.tags.is_empty(),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.navigation.tags_visible = !this.navigation.tags_visible;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(self.navigation.map_filter, |row| {
                        row.child(
                            self.button("literature-clear-map", "literature-clear-map")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.navigation.map_filter = false;
                                    this.filter();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(self.navigation.tags_visible, |view| {
                view.child(
                    v_flex()
                        .id("literature-tag-filters")
                        .max_h(px(144.))
                        .overflow_y_scroll()
                        .children(index.facets.iter().enumerate().map(|(f, facet)| {
                            h_flex()
                                .gap_1()
                                .flex_wrap()
                                .child(div().font_semibold().child(if facet.label.is_empty() {
                                    self.locale.text("literature-tags").to_owned()
                                } else {
                                    facet.label.clone()
                                }))
                                .children(facet.values.iter().enumerate().map(|(v, title)| {
                                    touch_button(format!("literature-tag-{f}-{v}"))
                                        .ghost()
                                        .label(title.clone())
                                        .selected(self.navigation.tags.contains(&(f, v)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let selected = this.navigation.tags.contains(&(f, v));
                                            this.navigation.tags.retain(|(facet, _)| *facet != f);
                                            if !selected {
                                                this.navigation.tags.push((f, v));
                                            }
                                            this.filter();
                                            cx.notify();
                                        }))
                                }))
                        })),
                )
            })
            .children(
                self.navigation
                    .reading_notice
                    .map(|key| self.status("literature-reading-notice", key, cx)),
            )
            .into_any_element()
    }

    fn map_links(&self, ids: &[String], index: &Manifest, cx: &Context<Self>) -> AnyElement {
        h_flex()
            .flex_wrap()
            .gap_1()
            .children(ids.iter().enumerate().map(|(i, id)| {
                let target = index.maps.iter().position(|map| map.id == *id);
                touch_button(("literature-map-link", i))
                    .outline()
                    .label(target.map_or_else(|| id.clone(), |pos| index.maps[pos].title.clone()))
                    .disabled(target.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(target) = target {
                            this.navigate(false, target, cx);
                        }
                    }))
            }))
            .into_any_element()
    }

    fn edge_links(&self, edge: &Edge, index: &Manifest, cx: &Context<Self>) -> AnyElement {
        h_flex()
            .flex_wrap()
            .gap_1()
            .children(
                [(Kind::Claim, &edge.claims), (Kind::Record, &edge.evidence)]
                    .into_iter()
                    .flat_map(|(kind, ids)| ids.iter().map(move |id| (kind, id)))
                    .enumerate()
                    .map(|(i, (kind, id))| {
                        let entry = index
                            .entries
                            .iter()
                            .position(|entry| entry.kind == kind && entry.id == *id);
                        touch_button(("literature-map-evidence", i))
                            .outline()
                            .label(
                                entry.map_or_else(
                                    || id.clone(),
                                    |pos| index.entries[pos].title.clone(),
                                ),
                            )
                            .disabled(entry.is_none())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(entry) = entry {
                                    this.navigation.visible = false;
                                    this.select(entry, window, cx);
                                }
                            }))
                    }),
            )
            .into_any_element()
    }

    fn choose_node(&mut self, node: &str, cx: &mut Context<Self>) {
        self.navigation.node =
            (self.navigation.node.as_deref() != Some(node)).then(|| node.to_owned());
        self.navigation.update_map_entries();
        self.filter();
        cx.notify();
    }

    fn graph(&self, map: &Map, index: &Manifest, cx: &Context<Self>) -> AnyElement {
        let region_targets = |region: &Region| {
            let mut targets = region.maps.clone();
            if index.maps.iter().any(|d| d.id == region.jump) && !targets.contains(&region.jump) {
                targets.push(region.jump.clone());
            }
            targets
        };
        let node_label = |id: &str| {
            map.nodes
                .iter()
                .find(|node| node.id == id)
                .map_or_else(|| id.to_owned(), |node| node.label.clone())
        };
        v_flex()
            .gap_2()
            .children(
                (!map.region_of.is_empty())
                    .then(|| self.map_links(std::slice::from_ref(&map.region_of), index, cx)),
            )
            .child(
                self.button("literature-map-filter", "literature-map-filter")
                    .selected(self.navigation.map_filter)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigation.map_filter = !this.navigation.map_filter;
                        this.filter();
                        cx.notify();
                    })),
            )
            .children(self.visual_graph(map, index, cx))
            .children(map.regions.iter().enumerate().map(|(i, region)| {
                v_flex()
                    .id(("literature-region", i))
                    .gap_1()
                    .child(div().font_semibold().child(region.label.clone()))
                    .child(self.map_links(&region_targets(region), index, cx))
            }))
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .children(map.nodes.iter().enumerate().map(|(i, node)| {
                        let id = node.id.clone();
                        touch_button(("literature-map-node-list", i))
                            .ghost()
                            .label(node.label.clone())
                            .selected(self.navigation.node.as_deref() == Some(&node.id))
                            .on_click(cx.listener(move |this, _, _, cx| this.choose_node(&id, cx)))
                    })),
            )
            .children(
                map.nodes
                    .iter()
                    .filter(|node| self.navigation.node.as_deref() == Some(&node.id))
                    .map(|node| {
                        v_flex()
                            .gap_1()
                            .child(div().font_semibold().child(node.label.clone()))
                            .child(div().child(node.sub.clone()))
                            .child(div().child(node.desc.clone()))
                            .children(
                                map.regions
                                    .iter()
                                    .filter(|r| !node.region.is_empty() && r.id == node.region)
                                    .map(|r| self.map_links(&region_targets(r), index, cx)),
                            )
                    }),
            )
            .children(
                map.edges
                    .iter()
                    .enumerate()
                    .filter(|(_, edge)| {
                        self.navigation
                            .node
                            .as_ref()
                            .is_none_or(|node| edge.from == *node || edge.to == *node)
                    })
                    .map(|(i, edge)| {
                        let status = if edge.status.is_empty() {
                            if edge.claims.is_empty() && edge.evidence.is_empty() {
                                self.locale.text("literature-map-unconfirmed")
                            } else {
                                ""
                            }
                        } else {
                            &edge.status
                        };
                        v_flex()
                            .id(("literature-map-edge", i))
                            .gap_1()
                            .p_2()
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(div().font_semibold().child(format!(
                                "{} → {}  {}",
                                node_label(&edge.from),
                                node_label(&edge.to),
                                edge.label
                            )))
                            .child(
                                div().text_sm().child(
                                    [edge.id.as_str(), &edge.kind, &edge.basis, status]
                                        .into_iter()
                                        .filter(|value| !value.is_empty())
                                        .collect::<Vec<_>>()
                                        .join(" · "),
                                ),
                            )
                            .child(self.edge_links(edge, index, cx))
                            .child(self.map_links(&edge.maps, index, cx))
                    }),
            )
            .into_any_element()
    }

    fn visual_graph(
        &self,
        map: &Map,
        manifest: &Manifest,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let valid = |xy: [f32; 2]| xy.iter().all(|v| v.is_finite() && v.abs() <= 1e9);
        let nodes: std::collections::HashMap<&str, [f32; 2]> = map
            .nodes
            .iter()
            .filter_map(|node| {
                node.xy
                    .filter(|xy| valid(*xy))
                    .map(|xy| (node.id.as_str(), xy))
            })
            .collect();
        let regions: Vec<_> = map
            .regions
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let (xy, size) = (r.xy?, r.size?);
                let end = [xy[0] + size[0], xy[1] + size[1]];
                (valid(xy) && valid(end) && size[0] > 0. && size[1] > 0.).then_some((i, r, xy, end))
            })
            .collect();
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for xy in nodes
            .values()
            .copied()
            .chain(regions.iter().flat_map(|(_, _, a, b)| [*a, *b]))
        {
            for axis in 0..2 {
                min[axis] = min[axis].min(xy[axis]);
                max[axis] = max[axis].max(xy[axis]);
            }
        }
        if !min[0].is_finite() {
            return None;
        }
        let width = (f32::from(self.width) * if self.width >= px(690.) { 0.57 } else { 0.84 })
            .clamp(230., 760.);
        let height = 300.;
        let scale = ((width - 110.) / (max[0] - min[0]).max(1.))
            .min((height - 76.) / (max[1] - min[1]).max(1.));
        let position = |xy: [f32; 2]| {
            point(
                px(54. + (xy[0] - min[0]) * scale),
                px(38. + (xy[1] - min[1]) * scale),
            )
        };
        let lines: Vec<_> = map
            .edges
            .iter()
            .filter_map(|edge| {
                Some((
                    position(*nodes.get(edge.from.as_str())?),
                    position(*nodes.get(edge.to.as_str())?),
                ))
            })
            .collect();
        let line_color = cx.theme().muted_foreground;
        Some(
            div()
                .id("literature-graph")
                .relative()
                .flex_none()
                .w(px(width))
                .h(px(height))
                .border_1()
                .border_color(cx.theme().border)
                .children(regions.iter().map(|(i, region, a, b)| {
                    let (start, end) = (position(*a), position(*b));
                    let target = region
                        .maps
                        .iter()
                        .chain(std::iter::once(&region.jump))
                        .find_map(|id| manifest.maps.iter().position(|d| d.id == *id));
                    div()
                        .absolute()
                        .left(start.x)
                        .top(start.y)
                        .w((end.x - start.x).max(px(8.)))
                        .h((end.y - start.y).max(px(8.)))
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(
                            div().absolute().top(px(-32.)).left_0().child(
                                touch_button(format!("literature-map-region-{i}"))
                                    .outline()
                                    .label(region.label.clone())
                                    .disabled(target.is_none())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(target) = target {
                                            this.navigate(false, target, cx);
                                        }
                                    })),
                            ),
                        )
                }))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            for &(from, to) in &lines {
                                let from = bounds.origin + from;
                                let to = bounds.origin + to;
                                let dx = f32::from(to.x - from.x);
                                let dy = f32::from(to.y - from.y);
                                let len = dx.hypot(dy);
                                if len < 2. {
                                    continue;
                                }
                                let (ux, uy) = (dx / len, dy / len);
                                let tip = to - point(px(ux * 26.), px(uy * 26.));
                                let mut path = PathBuilder::stroke(px(1.5));
                                path.move_to(from);
                                path.line_to(tip);
                                path.move_to(
                                    tip - point(px(ux * 8. + uy * 4.), px(uy * 8. - ux * 4.)),
                                );
                                path.line_to(tip);
                                path.line_to(
                                    tip - point(px(ux * 8. - uy * 4.), px(uy * 8. + ux * 4.)),
                                );
                                if let Ok(path) = path.build() {
                                    window.paint_path(path, line_color);
                                }
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .children(map.nodes.iter().enumerate().filter_map(|(i, node)| {
                    let anchor = position(*nodes.get(node.id.as_str())?);
                    let id = node.id.clone();
                    Some(
                        div()
                            .absolute()
                            .left(anchor.x - px(46.))
                            .top(anchor.y - px(18.))
                            .w(px(92.))
                            .child(
                                touch_button(format!("literature-graph-node-{i}"))
                                    .outline()
                                    .w_full()
                                    .label(node.label.clone())
                                    .tooltip(node.label.clone())
                                    .selected(self.navigation.node.as_deref() == Some(&node.id))
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.choose_node(&id, cx)
                                        }),
                                    ),
                            ),
                    )
                }))
                .into_any_element(),
        )
    }

    pub(super) fn navigation_panel(
        &self,
        index: &Manifest,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        self.navigation.visible.then(|| {
            v_flex()
                .id("literature-navigation-panel")
                .overflow_y_scroll()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .gap_2()
                .p_3()
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(index.maps.iter().enumerate().map(|(i, map)| {
                            touch_button(format!("literature-map-{i}"))
                                .ghost()
                                .label(map.title.clone())
                                .selected(
                                    self.navigation.map == Some(i)
                                        && self.navigation.route.is_none(),
                                )
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.navigate(false, i, cx)),
                                )
                        }))
                        .children(index.routes.iter().enumerate().map(|(i, route)| {
                            touch_button(format!("literature-route-{i}"))
                                .outline()
                                .label(route.title.clone())
                                .selected(self.navigation.route == Some(i))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.navigate(true, i, cx)),
                                )
                        })),
                )
                .children(
                    match (
                        self.navigation.route,
                        &self.navigation.sections,
                        &self.navigation.graph,
                    ) {
                        (Some(_), Load::Ready(route), _) => {
                            Some(self.route_panel(route, index, cx))
                        }
                        (None, _, Load::Ready(map)) => Some(self.graph(map, index, cx)),
                        (Some(_), Load::Unavailable, _) | (None, _, Load::Unavailable) => Some(
                            self.status("literature-nav-unavailable", "literature-unavailable", cx),
                        ),
                        _ if self.navigation.route.is_some() || self.navigation.map.is_some() => {
                            Some(self.status("literature-nav-loading", "literature-loading", cx))
                        }
                        _ => None,
                    },
                )
                .into_any_element()
        })
    }

    fn route_panel(&self, route: &Route, index: &Manifest, cx: &Context<Self>) -> AnyElement {
        v_flex()
            .gap_3()
            .child(
                self.button("literature-read-sections", "literature-read-sections")
                    .disabled(
                        self.navigation.selected_sections.is_empty()
                            || self.navigation.reading_task.is_some(),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Load::Ready(route) = &this.navigation.sections {
                            let sections =
                                route.ordered_sections(&this.navigation.selected_sections);
                            this.compose(sections, window, cx);
                        }
                    })),
            )
            .children(route.sections.iter().enumerate().map(|(i, section)| {
                let ids = if section.diagram.is_empty() {
                    vec![]
                } else {
                    vec![section.diagram.clone()]
                };
                v_flex()
                    .id(("literature-route-section", i))
                    .gap_1()
                    .child(div().font_semibold().child(section_title(&section)))
                    .child(div().child(section.lead.clone()))
                    .child(self.map_links(&ids, index, cx))
                    .child(div().text_sm().child(section.claims.join(" · ")))
                    .child(div().child(section.after.clone()))
                    .child(
                        self.button(
                            format!("literature-read-section-{i}"),
                            "literature-read-section",
                        )
                        .selected(self.navigation.selected_sections.contains(&i))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.navigation.selected_sections.insert(i) {
                                this.navigation.selected_sections.remove(&i);
                            }
                            cx.notify();
                        })),
                    )
            }))
            .into_any_element()
    }

    pub(super) fn reading_button(&self, cx: &Context<Self>) -> Button {
        self.button("literature-read-selection", "literature-read-selection")
            .disabled(self.navigation.reading_task.is_some())
            .on_click(cx.listener(|this, _, window, cx| this.compose(Vec::new(), window, cx)))
    }

    fn compose(&mut self, sections: Vec<Section>, window: &mut Window, cx: &mut Context<Self>) {
        let Load::Ready((_, current)) = &self.manifest else {
            return;
        };
        let single_entry = sections.is_empty();
        let claims: std::collections::HashMap<_, _> = current
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.kind == Kind::Claim)
            .map(|(ordinal, entry)| (entry.id.as_str(), ordinal))
            .collect();
        let mut parts = Vec::new();
        for section in sections {
            let entries = section
                .claims
                .iter()
                .filter_map(|id| {
                    let Some(&ordinal) = claims.get(id.as_str()) else {
                        return Some((id.clone(), None));
                    };
                    let entry = &current.entries[ordinal];
                    (self.matching(ordinal)
                        && self.class.is_none_or(|class| Some(class) == entry.class)
                        && self.review.is_none_or(|review| review == entry.review))
                    .then(|| (id.clone(), Some((ordinal, Kind::Claim))))
                })
                .collect::<Vec<_>>();
            parts.push((Some(section), entries));
        }
        if single_entry {
            let Some(ordinal) = self.selected else { return };
            let entry = &current.entries[ordinal];
            parts.push((None, vec![(entry.id.clone(), Some((ordinal, entry.kind)))]));
        }
        let selection = single_entry.then(|| self.selection_snapshot(cx)).flatten();
        if single_entry
            && selection.is_none()
            && self.body.as_ref().is_some_and(|body| {
                let range = body.read(cx).selected_range();
                range.start != range.end
            })
        {
            self.navigation.reading_notice = Some("literature-passage-stale");
            cx.notify();
            return;
        }
        let (address, file, generation, locale) = (
            self.address,
            self.file.clone(),
            current.generation.clone(),
            self.locale,
        );
        self.navigation.reading_notice = None;
        self.navigation.reading_task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = timely(async {
                ensure!(
                    resolve(address, file.locator.clone()).await? == file,
                    "Index moved"
                );
                let (location, current) = manifest(address, &file).await?;
                ensure!(current.generation == generation, "Index changed");
                let passage = if let Some(selection) = selection {
                    let checked = selection.resolve(address, &file).await?;
                    Some(checked.reference_data())
                } else {
                    None
                };
                let mut text = format!(
                    "{}\n{} · {}\n",
                    current.title, file.locator.relative_path, generation
                );
                for (section, entries) in parts {
                    if let Some(section) = &section {
                        text.push_str(&format!("\n{}\n{}\n", section_title(section), section.lead));
                        if !section.diagram.is_empty() {
                            text.push_str(&format!(
                                "{} · {}\n",
                                locale.text("literature-navigation"),
                                section.diagram
                            ));
                        }
                        if entries.is_empty() {
                            text.push_str(locale.text("literature-empty"));
                            text.push('\n');
                        }
                    }
                    for (id, entry) in entries {
                        let Some((ordinal, kind)) = entry else {
                            text.push_str(&format!(
                                "\n[{id}] {}\n",
                                locale.text("literature-reference-unavailable")
                            ));
                            continue;
                        };
                        let entry = current
                            .entries
                            .get(ordinal)
                            .filter(|entry| entry.id == id && entry.kind == kind)
                            .ok_or_else(|| anyhow::anyhow!("Index entry changed"))?;
                        let detail = detail(
                            address,
                            location.detail(&generation, ordinal),
                            &entry.id,
                            kind,
                        )
                        .await?;
                        text.push('\n');
                        if let Some(passage) = &passage {
                            text.push_str(&format!(
                                "{} · {}–{}\n",
                                locale.text("literature-location"),
                                passage["start_line"],
                                passage["end_line"]
                            ));
                        }
                        text.push_str(&reading::excerpt(
                            locale,
                            &location,
                            entry,
                            detail,
                            passage.as_ref().and_then(|p| p["passage"].as_str()),
                        ));
                        ensure!(text.len() <= MAX_DOCUMENT_VIEW_BYTES, "Reading limit");
                    }
                    if let Some(section) = &section {
                        text.push_str(&format!("\n{}\n", section.after));
                    }
                    ensure!(text.len() <= MAX_DOCUMENT_VIEW_BYTES, "Reading limit");
                }
                ensure!(
                    manifest(address, &file).await?.1.generation == generation,
                    "Index changed"
                );
                Ok(text)
            })
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.navigation.reading_task = None;
                if !this.is_active(cx) {
                    return;
                }
                match result {
                    Ok(text) => {
                        let appended = this
                            .client
                            .update(cx, |client, cx| client.append_reading(text, window, cx))
                            .unwrap_or(false);
                        if !appended {
                            this.navigation.reading_notice = Some("literature-reading-limit");
                        }
                    }
                    Err(_) => {
                        this.navigation.reading_notice = Some("literature-reading-unavailable")
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn section_title(section: &Section) -> String {
    if section.title.is_empty() {
        section.id.clone()
    } else {
        section.title.clone()
    }
}

fn index_has_routes_only(view: &Literature) -> bool {
    matches!(&view.manifest, Load::Ready((_, index)) if index.maps.is_empty())
}
