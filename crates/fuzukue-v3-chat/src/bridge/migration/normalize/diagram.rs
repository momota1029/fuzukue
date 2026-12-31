//! Small, non-executing TikZ subset. Emit native vector objects for named
//! boxes and links. Keep formula-bearing labels in the editable legend.
use super::*;
use std::fmt::Write;
mod exported;
mod label;
pub(super) use exported::panel;

pub(super) fn before_panel(s: &str) -> bool {
    let mut rest = s.trim_start();
    if let Some((name, tail)) = command(rest) {
        if slide_spacing::SIZE_NAMES.contains(&name) {
            rest = tail.trim_start();
        }
    }
    rest.starts_with(r"\resizebox{\ifdim\width>\linewidth\linewidth\else\width\fi}{!}")
}

struct Node<'a> {
    name: &'a str,
    body: &'a str,
    x: i32,
    y: i32,
}
struct Edge<'a> {
    from: usize,
    to: usize,
    label: &'a str,
    dashed: bool,
}

fn key(text: &str) -> Option<(&str, &str)> {
    let (id, t) = text.trim_start().strip_prefix('(')?.split_once(')')?;
    if id.is_empty() || id.len() > 15 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    Some((id, t))
}

struct Diagram<'a> {
    nodes: Vec<Node<'a>>,
    edges: Vec<Edge<'a>>,
}
impl<'a> Diagram<'a> {
    fn read(text: &'a str) -> Option<Self> {
        let raw = text
            .strip_prefix(r"\begin{tikzpicture}")?
            .strip_suffix(r"\end{tikzpicture}")?;
        let mut nodes: Vec<Node> = vec![];
        let mut edges = vec![];
        for step in skip_option(raw)
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if nodes.len() > 8 || edges.len() > 12 {
                return None;
            }
            let (cmd, t) = command(step)?;
            let (options, t) = option(t).unwrap_or(("", t));
            let (name, t) = key(t)?;
            let index = |key: &str| nodes.iter().position(|n| n.name == key);
            match cmd {
                "node" => {
                    if index(name).is_some() {
                        return None;
                    }
                    let (body, rest) = group(t)?;
                    if !rest.is_empty() || body.contains(r"\begin") {
                        return None;
                    }
                    let mut pos = None;
                    if nodes.is_empty() {
                        pos = Some((0, 0));
                    }
                    for opt in options.split(',') {
                        if let Some((direction, relation)) = opt.trim().split_once('=') {
                            let (dx, dy) = match direction {
                                "right" => (1, 0),
                                "below" => (0, 1),
                                "left" => (-1, 0),
                                "above" => (0, -1),
                                _ => continue,
                            };
                            let other = nodes.get(index(relation.rsplit_once("of ")?.1.trim())?)?;
                            pos = Some((other.x + dx, other.y + dy));
                        }
                    }
                    let (x, y) = pos?;
                    if nodes.iter().any(|n| n.x == x && n.y == y) {
                        return None;
                    }
                    nodes.push(Node { name, body, x, y });
                }
                "draw" => {
                    let from = index(name)?;
                    let t = t.trim_start();
                    let t = if let Some(t) = t.strip_prefix("to") {
                        skip_option(t)
                    } else {
                        t.strip_prefix("--")?
                    };
                    let (label, t) = if let Some(t) = t.trim_start().strip_prefix("node") {
                        group(skip_option(t))?
                    } else {
                        ("", t)
                    };
                    let (name, rest) = key(t)?;
                    if !rest.is_empty() {
                        return None;
                    }
                    let to = index(name)?;
                    if from == to {
                        return None;
                    }
                    edges.push(Edge {
                        from,
                        to,
                        label,
                        dashed: options.contains("dashed"),
                    });
                }
                _ => return None,
            }
        }
        (nodes.len() >= 2 && !edges.is_empty()).then_some(Self { nodes, edges })
    }

    fn drawing(&self) -> String {
        let x0 = self.nodes.iter().map(|n| n.x).min().unwrap();
        let y0 = self.nodes.iter().map(|n| n.y).min().unwrap();
        let cols = self.nodes.iter().map(|n| n.x).max().unwrap() - x0 + 1;
        let rows = self.nodes.iter().map(|n| n.y).max().unwrap() - y0 + 1;
        let cell = 9200.min(36000 / cols);
        let mut code = format!("\\drawing({}, {}, {{\n", cell * cols, rows * 3500);
        for (i, node) in self.nodes.iter().enumerate() {
            let x = (node.x - x0) * cell + cell / 2;
            let y = (node.y - y0) * 3500 + 1750;
            let _ = writeln!(
                code,
                "    my vertex{i} = box_node(pt({x},{y}), {}, 2050, \"{}\")",
                cell * 2 / 3,
                node.name
            );
        }
        for edge in &self.edges {
            let style = if edge.dashed {
                "dash=280,gap=180,bend=-1800,"
            } else {
                ""
            };
            let _ = writeln!(
                code,
                "    connect({style}vertex{}, vertex{}, \"\")",
                edge.from, edge.to
            );
        }
        code.push_str("})");
        code
    }
}

impl Document {
    pub(super) fn diagram(&mut self, text: &str, depth: usize) -> Result<bool> {
        if let Some(js) = self.layout.dimensions() {
            let source = &self.text[..self.preamble_end];
            if let Some(code) = plot::chart(js, source, text) {
                self.paragraph();
                self.emit(code);
                self.paragraph();
                self.notes.insert(
                    "pgfplots の式と座標を編集可能なグラフに変換。目盛り・凡例とラベル位置は近似"
                        .into(),
                );
                return Ok(true);
            }
            // Only explicit TeX lengths bypass magnification. In particular,
            // \notestrue and geometry's truedimen leave TikZ units alone.
            let has_true_length = |s: &str| {
                s.match_indices("true").any(|(at, _)| {
                    let tail = s[at + 4..].trim_start();
                    s[..at]
                        .trim_end()
                        .ends_with(|c: char| c.is_ascii_digit() || c == '.')
                        && ["cm", "mm", "pt", "bp", "in", "ex"]
                            .iter()
                            .any(|u| tail.starts_with(u))
                })
            };
            let (units, scale) = if has_true_length(text) || has_true_length(source) {
                (js, 1.)
            } else {
                (&js.unmagnified(), js.mag())
            };
            if let Some(graph) = scene::nodes::Graph::parse(units, source, text)
                .or_else(|| scene::coordinates::graph(units, source, text))
            {
                graph.write(self, depth, scale)?;
                self.notes
                    .insert("図の座標とラベルを編集できる図に変換。曲線と矢印の先端は近似".into());
                return Ok(true);
            }
        }
        if let Some(drawing) = plot::drawing(text, &self.text[..self.preamble_end]) {
            self.paragraph();
            self.emit(drawing);
            self.paragraph();
            self.notes
                .insert("TikZ の座標図をベクトル化。円弧は折れ線で近似".into());
            return Ok(true);
        }
        let screen = self.layout.screen;
        let fg = self
            .layout
            .theme
            .as_ref()
            .map_or(if screen.classic { [0; 3] } else { [23, 50, 77] }, |t| t.fg);
        let area = self.picture_width.map(|width| (width, 14500.)).or_else(|| {
            let frame = self.frame_pictures?;
            let (left, right) = screen.precise_margins();
            let height = if frame.below_columns {
                frame.height
            } else if screen.classic && !text.contains("overlay") {
                // A free-standing picture has the entire text measure.
                // Reserve room for the title, footer and frame skips, then
                // share the remaining height between stacked pictures.
                ((screen.height - 6. * screen.em()) * 7227. / 72. / f64::from(frame.count))
                    .max(3650.)
            } else {
                return None;
            };
            Some((screen.width - left - right, height))
        });
        if let Some(drawing) = scene::drawing(
            text,
            &self.text[..self.preamble_end],
            fg,
            &self.text,
            self.slides,
            self.frame_pictures.map(|p| p.height),
            area.map(|(width, height)| scene::Column {
                width,
                height,
                class: screen.size as u8,
                em: scene::node_size(text).map_or_else(
                    || self.slide_spacing.em(),
                    |name| self.slide_spacing.em_for(name),
                ),
                ja_scale: if self.layout.theme.as_ref().is_some_and(|t| t.ipa()) {
                    1.
                } else {
                    0.962216
                },
            }),
        ) {
            self.paragraph();
            if self.layout.measured_frame() && drawing.starts_with(r"\place(") {
                self.emit(drawing.replacen(r"\place(", r"\overlay(", 1));
            } else {
                self.emit(drawing);
            }
            self.paragraph();
            self.notes.insert("TikZ の座標・接続を作図命令に変換。図中の数式は文字と上下付き文字で近似。角丸・曲線・ラベル位置を確認".into());
            return Ok(true);
        }
        if self.slides {
            return Ok(false);
        }
        let Some(graph) = Diagram::read(text) else {
            return Ok(false);
        };
        self.paragraph();
        self.emit(graph.drawing());
        self.paragraph();
        for (i, node) in graph.nodes.iter().enumerate() {
            if i > 0 {
                self.text.push('　');
            }
            self.text.push_str(node.name);
            self.text.push('　');
            self.render(&node.body.replace(r"\\", " "), depth + 1)?;
        }
        for edge in graph.edges.iter().filter(|edge| !edge.label.is_empty()) {
            self.paragraph();
            self.text.push_str(&format!(
                "{} → {}　",
                graph.nodes[edge.from].name, graph.nodes[edge.to].name
            ));
            self.render(edge.label, depth + 1)?;
        }
        self.paragraph();
        self.notes
            .insert("TikZ の接続図を再配置。各頂点の本文と数式は図の下の凡例に移動".into());
        Ok(true)
    }
}
