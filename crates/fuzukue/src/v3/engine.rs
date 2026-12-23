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
    transport: Remote,
    composer: Composer,
    pub canvas: paper::Canvas,
    images: HashMap<String, Vec<u8>>,
    last: Option<(String, bool)>,
    source_key: String,
}
pub struct Draw {
    pub width_px: Option<u32>,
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
            composer: Default::default(),
            canvas: Default::default(),
            images: Default::default(),
            last: None,
            source_key: String::new(),
        }
    }
    pub fn draw(&mut self, r: &Draw) -> Result<paper::Page> {
        let key = (r.file.clone(), r.remote);
        if self.last.take().as_ref() != Some(&key) {
            self.canvas = Default::default();
            self.images.clear();
        }
        self.canvas.set_width(r.width_px);
        let previous = self.canvas.base(r.page);
        let view = if r.remote {
            self.transport.prepare_preview(r.source.len());
            let Reply::View(view) = self.transport.call(Request::View {
                file: r.file.clone(),
                base: r.revision.clone(),
                page: r.page,
                previous,
            })?
            else {
                bail!("invalid view")
            };
            view
        } else {
            self.composer
                .view(&r.file, &r.source, &r.inputs, r.page, previous)?
        };
        for name in paper::image_names(&view.frame)? {
            if !self.images.contains_key(&name) {
                let Reply::Image { bytes } = self.transport.call(Request::Image {
                    file: r.file.clone(),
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
        let page = smol::block_on(self.canvas.draw(
            view.revision,
            view.page,
            fuzukue_v3::leaf(&r.file),
            &r.source,
            &view.info,
            view.frame,
            &self.images,
        ))?;
        self.last = Some(key);
        self.source_key.clone_from(&r.revision);
        Ok(page)
    }

    pub fn place(
        &mut self,
        ticket: paper::Placement,
    ) -> Result<std::sync::Arc<gpui_kit::RenderImage>> {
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
