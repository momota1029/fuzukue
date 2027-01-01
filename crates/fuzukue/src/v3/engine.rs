//! Long-lived native components. Only transport jobs cross to background threads.
use super::paper;
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use fuzukue_v3::{
    layout::{Composer, Host},
    wire::Remote,
    Files, Reply, Request,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub struct AppEngine {
    host: Option<Host>,
}
#[derive(Default, Deserialize)]
pub struct Frame {
    #[serde(default)]
    pub tools: Vec<Value>,
    pub state: Vec<String>,
    pub revision: u64,
    pub screen: Vec<Node>,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    Workspace {
        children: Vec<Node>,
    },
    Inbox {
        id: String,
        title: String,
        children: Vec<Node>,
    },
    Column {
        children: Vec<Node>,
    },
    Row {
        children: Vec<Node>,
    },
    Text {
        text: String,
    },
    Button {
        id: String,
        title: String,
    },
    Editor {
        id: String,
        value: String,
        action: Option<String>,
    },
}
impl Node {
    pub fn children(&self) -> &[Node] {
        match self {
            Self::Row { children }
            | Self::Column { children }
            | Self::Workspace { children }
            | Self::Inbox { children, .. } => children,
            _ => &[],
        }
    }
}
impl AppEngine {
    pub fn run(&mut self, r: Value) -> Result<Frame> {
        let mut host = match self.host.take() {
            Some(h) => h,
            None => Host::launch("FUZUKUE_YUMARK_APP", &["desk-v3"])?,
        };
        let res = host.request(r)?;
        self.host = Some(host);
        if let Some(e) = res.get("error") {
            bail!("{e}")
        }
        let frame: Frame = serde_json::from_value(res)?;
        ensure!(
            frame
                .screen
                .iter()
                .any(|n| matches!(n, Node::Workspace { .. })),
            tr!("v3-workspace-missing")
        );
        Ok(frame)
    }
}

pub struct Renderer {
    pub index: Arc<crate::waypoints::Index>,
    indexed: Option<u64>,
    transport: Remote,
    composer: Composer,
    pub canvas: paper::Canvas,
    images: HashMap<String, Vec<u8>>,
    last: Option<(String, bool)>,
    source_key: String,
    displayed: Option<(u64, Arc<str>, bool)>,
}
pub struct Draw {
    pub width_px: Option<u32>,
    pub tone: paper::Tone,
    pub file: String,
    pub source: String,
    pub inputs: Files,
    pub page: usize,
    pub remote: bool,
    pub revision: String,
}
impl Renderer {
    pub fn new(transport: Remote) -> Self {
        Self {
            transport,
            index: Default::default(),
            indexed: None,
            composer: Default::default(),
            canvas: Default::default(),
            images: Default::default(),
            last: None,
            source_key: String::new(),
            displayed: None,
        }
    }
    pub fn draw(&mut self, r: &Draw) -> Result<paper::Page> {
        self.displayed = None;
        let key = (r.file.clone(), r.remote);
        if self.last.take().as_ref() != Some(&key) {
            self.canvas = Default::default();
            self.images.clear();
        }
        self.canvas.tone = r.tone;
        self.canvas.set_width(r.width_px);
        let previous = self.canvas.base(r.page);
        let view = if r.remote {
            self.transport.prepare_preview(r.source.len());
            let Reply::View(view) = self.transport.call(Request::View {
                file: r.file.clone(),
                base: r.revision.clone(),
                page: r.page,
                previous,
                current: None,
            })?
            else {
                bail!("invalid view")
            };
            view
        } else {
            self.composer
                .view(&r.file, &r.source, &r.inputs, r.page, previous)?
        };
        let source = Arc::<str>::from(r.source.as_str());
        let revision = view.revision;
        let cached = view.cached;
        let searchable = !r.remote && view.frame["navigation"]["version"] == 1;
        let page = self.paint(&r.file, source.clone(), view)?;
        if self.indexed != Some(revision) {
            self.indexed = Some(revision);
            self.index = Arc::default();
            if searchable {
                let parts: Result<Vec<_>> = (0..page.count)
                    .step_by(48)
                    .map(|first| {
                        let value = self.composer.navigation_current(
                            revision,
                            first,
                            (first + 48).min(page.count),
                        )?;
                        Ok(serde_json::from_value(value)?)
                    })
                    .collect();
                if let Ok(parts) = parts {
                    self.index = Arc::new(
                        crate::waypoints::Index::new(
                            parts,
                            fuzukue_v3::stamp(&r.source),
                            page.count,
                            page.width_pt,
                            page.height_pt,
                        )
                        .manuscript(&r.source),
                    );
                }
            }
        }
        self.last = Some(key);
        self.displayed = Some((revision, source, cached));
        self.source_key.clone_from(&r.revision);
        Ok(page)
    }

    pub fn locate(&mut self, cursor: usize) -> Result<Option<fuzukue_v3::PreviewSite>> {
        let (revision, source, _) = self.displayed.as_ref().context("missing preview")?;
        let (file, remote) = self.last.as_ref().context("missing preview file")?;
        let offset = paper::preview_offset(source, cursor).context("invalid source position")?;
        if !remote {
            return self.composer.locate_current(*revision, offset);
        }
        match self.transport.call(Request::Locate {
            file: file.clone(),
            base: self.source_key.clone(),
            current: *revision,
            offset,
        })? {
            Reply::Located { site } => Ok(site),
            Reply::ViewExpired => {
                self.displayed = None;
                self.last = None;
                bail!("preview session expired")
            }
            _ => bail!("invalid location reply"),
        }
    }

    pub fn adjacent(&mut self, revision: u64, index: usize, width: u32) -> Result<paper::Page> {
        let (accepted, source, cached) = self.displayed.clone().context("missing preview")?;
        ensure!(accepted == revision, "outdated preview");
        let (file, remote) = self.last.clone().context("missing preview file")?;
        let previous = self.canvas.base(index);
        let view = if remote {
            match self.transport.call(Request::View {
                file: file.clone(),
                base: self.source_key.clone(),
                page: index,
                previous,
                current: cached.then_some(revision),
            })? {
                Reply::View(view) => view,
                Reply::ViewExpired => {
                    // A reconnect discarded the compositor and its outline
                    // cache. Only a checked new view can restart the stream.
                    self.displayed = None;
                    self.last = None;
                    bail!("preview session expired")
                }
                _ => bail!("invalid view"),
            }
        } else {
            self.composer.view_current(revision, index, previous)?
        };
        ensure!(
            view.page == index
                && view.revision == revision
                && (previous.is_some() || view.frame["patch"] == false),
            "outdated page"
        );
        self.canvas.set_width(Some(width));
        self.paint(&file, source, view)
    }

    pub fn has_preview(&self) -> bool {
        self.displayed.is_some()
    }

    fn paint(
        &mut self,
        file: &str,
        source: Arc<str>,
        view: fuzukue_v3::View,
    ) -> Result<paper::Page> {
        for name in paper::image_names(&view.frame)? {
            if !self.images.contains_key(&name) {
                let Reply::Image { bytes } = self.transport.call(Request::Image {
                    file: file.to_owned(),
                    name: name.clone(),
                })?
                else {
                    bail!(tr!("v3-image-missing"))
                };
                ensure!(
                    self.images.values().map(Vec::len).sum::<usize>() < 64 * 1024 * 1024,
                    tr!("v3-image-cache-limit")
                );
                self.images.insert(
                    name,
                    STANDARD.decode(bytes).context(tr!("v3-image-download"))?,
                );
            }
        }
        smol::block_on(self.canvas.draw_shared(
            view.revision,
            view.page,
            fuzukue_v3::leaf(file),
            source,
            &view.info,
            view.frame,
            &self.images,
        ))
    }

    pub fn place(&mut self, ticket: paper::Placement) -> Result<paper::Raster> {
        // A prefetched neighbour can own the last raster display list.
        if self.canvas.base(ticket.page) != Some(ticket.revision) {
            self.adjacent(
                ticket.revision,
                ticket.page,
                self.canvas.width_px().unwrap_or(1200),
            )?;
        }
        let (file, remote) = self.last.as_ref().context("missing slide preview")?;
        ensure!(
            self.canvas.base(ticket.page) == Some(ticket.revision),
            "outdated slide preview"
        );
        let view = if *remote {
            let Reply::View(view) = self.transport.call(Request::Place {
                file: file.clone(),
                base: self.source_key.clone(),
                revision: ticket.revision,
                page: ticket.page,
                panel: ticket.panel,
                x: ticket.x,
                y: ticket.y,
            })?
            else {
                bail!("invalid placement reply")
            };
            view
        } else {
            self.composer.place_current(
                ticket.revision,
                ticket.page,
                ticket.panel,
                ticket.x,
                ticket.y,
            )?
        };
        ensure!(
            view.revision == ticket.revision && view.page == ticket.page,
            "outdated placement reply"
        );
        smol::block_on(self.canvas.preview(ticket, &view.info, view.frame))
    }
}
pub fn resume(source: &str, state: &[String]) -> Value {
    json!({"op":"resume","source":source,"state":state})
}
