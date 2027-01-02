//! Shared styles are expanded into native, editable DrawingML objects.
use super::*;
use figures::Paint;
fn brush(p: Option<u32>) -> String {
    p.map(fill).unwrap_or_else(|| "<a:noFill/>".into())
}
fn line(p: &Paint, tag: &str, head: &str) -> String {
    let dashed = if p.dash { "dash" } else { "solid" };
    let ink = brush(p.stroke.filter(|_| p.line > 0));
    format!(
        r#"<a:{tag} w="{}">{ink}<a:prstDash val="{dashed}"/>{head}</a:{tag}>"#,
        p.line * 12700
    )
}
impl Deck {
    pub(super) fn figure(
        &mut self,
        out: &mut SlideXml,
        id: usize,
        s: &str,
        all: &[Object],
        o: &Object,
        f: &Figure,
    ) {
        let p = &f.paint;
        if let Some(w) = &f.wire {
            let [a, b] = w.points;
            let r = BoxPt::rect(a, b);
            let mut refs = String::new();
            let mut heads = String::new();
            for k in 0..2 {
                if let Some(j) = w.names[k]
                    .as_ref()
                    .and_then(|n| all.iter().position(|o| o.name() == Some(n.as_str())))
                {
                    let r = all[j].rect;
                    let (x, y) = w.points[k];
                    let idx = if x == r.x {
                        1
                    } else if x == r.x + r.w {
                        3
                    } else if y == r.y {
                        0
                    } else {
                        2
                    };
                    refs += &format!(
                        r#"<a:{} id="{}" idx="{idx}"/>"#,
                        ["stCxn", "endCxn"][k],
                        j + 3
                    );
                }
                let cap = match w.heads[k].as_str() {
                    "bar" => {
                        self.warn(tr!("deck-diamond"));
                        "diamond"
                    }
                    "arrow" => "triangle",
                    _ => "none",
                };
                heads += &format!(r#"<a:{} type="{cap}"/>"#, ["headEnd", "tailEnd"][k])
            }
            out.parts += &format!(
                r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="{id}" name="Line {id}"/><p:cNvCxnSpPr>{refs}</p:cNvCxnSpPr><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm flipH="{}" flipV="{}">{}</a:xfrm><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom>{}</p:spPr></p:cxnSp>"#,
                (a.0 > b.0) as u8,
                (a.1 > b.1) as u8,
                coords(r),
                line(p, "ln", &heads)
            );
            self.wires += 1;
        } else if let Some(t) = &f.table {
            let grid = t
                .widths
                .iter()
                .map(|w| format!(r#"<a:gridCol w="{}"/>"#, w * 12700))
                .collect::<String>();
            let mut data = String::new();
            for (i, row) in t.rows.iter().enumerate() {
                data += &format!(r#"<a:tr h="{}">"#, t.heights[i] * 12700);
                for (k, c) in row.cells.iter().enumerate() {
                    let attr = match c.span {
                        0 => r#" hMerge="1""#.to_string(),
                        1 => String::new(),
                        n => format!(r#" gridSpan="{n}""#),
                    };
                    let align = match &*t.align[k] {
                        "l" => "left",
                        "r" => "right",
                        _ => "center",
                    };
                    let (open, close) = figures::wrap(&c.paint);
                    let content =
                        Content::parse(s, &format!("{open}{}{close}", &s[c.text.clone()]));
                    if content.unknown || content.math {
                        self.warn(tr!("deck-table-format-loss"))
                    }
                    // Native table row heights are minimums. Override the host's
                    // paragraph defaults, including for empty merged cells.
                    let pt = content
                        .runs
                        .iter()
                        .map(|r| r.face.pt)
                        .max()
                        .unwrap_or(c.paint.size);
                    let paragraph = format!(
                        r#"<a:lnSpc><a:spcPts val="{}"/></a:lnSpc><a:spcBef><a:spcPts val="0"/></a:spcBef><a:spcAft><a:spcPts val="0"/></a:spcAft><a:buNone/>"#,
                        pt * 110
                    );
                    let text = self
                        .runs(out, &content.runs, align)
                        .replace("<a:buNone/>", &paragraph);
                    let mut edges = String::new();
                    for tag in ["lnL", "lnR", "lnT", "lnB"] {
                        let mut edge = c.paint.clone();
                        if tag == "lnT" && edge.above {
                            edge.stroke = Some(0x173755);
                            edge.line = 2
                        }
                        edges += &line(&edge, tag, "");
                    }
                    data += &format!(
                        r#"<a:tc{attr}><a:txBody><a:bodyPr/><a:lstStyle/>{text}</a:txBody><a:tcPr marL="25400" marR="25400" marT="0" marB="0" anchor="ctr">{edges}{}</a:tcPr></a:tc>"#,
                        brush(c.paint.fill)
                    );
                }
                data += "</a:tr>"
            }
            out.parts += &format!(
                r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{id}" name="Table {id}"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm>{}</p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr/><a:tblGrid>{grid}</a:tblGrid>{data}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
                coords(o.rect)
            );
            self.tables += 1;
        } else {
            let geom = match f.shape.as_str() {
                "circle" | "ellipse" => "ellipse",
                "round" => "roundRect",
                "arrow" => "rightArrow",
                "triangle" => "triangle",
                _ => "rect",
            };
            let (a, b) = figures::wrap(p);
            let content = Content::parse(s, &format!("{a}{}{b}", o.content(s)));
            if content.unknown {
                self.warn(tr!("deck-shape-style-loss"))
            }
            let (anchor, alignment, tx) = if f.shape.is_empty() {
                ("t", "left", " txBox=\"1\"")
            } else {
                ("ctr", "center", "")
            };
            let para = self.runs(out, &content.runs, alignment);
            let name = esc(o.name().unwrap_or(tr!("deck-shape")));
            out.parts += &format!(
                r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr{tx}/><p:nvPr/></p:nvSpPr><p:spPr>{}<a:prstGeom prst="{geom}"><a:avLst/></a:prstGeom>{}{}</p:spPr><p:txBody><a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0" anchor="{anchor}"><a:noAutofit/></a:bodyPr><a:lstStyle/>{para}</p:txBody></p:sp>"#,
                trans(o.rect, 0),
                brush(p.fill),
                line(p, "ln", "")
            );
            if !o.body.is_empty() {
                self.texts += 1
            }
        }
    }
}
