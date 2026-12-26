//! The equation and code panes use the desktop parser and sampler. Input
//! and output share TEXT with the spline tools, but keep the last good
//! graph for pointer traces and zoom during an incomplete edit.
use super::geometry::{Drawing, Object, Pt, Style};
use super::graph::{scalar, Graph, Grip, Limits, COLORS, LABEL_COLOR};
use super::{OUTPUT, RESULT, TEXT};
use std::cell::RefCell;
use std::fmt::Write;

thread_local! {
    static PREVIEW: RefCell<Option<Graph>> = const { RefCell::new(None) };
    // Refreshing PREVIEW must not move the start of an ongoing gesture.
    static GRIP: RefCell<Option<Grip>> = const { RefCell::new(None) };
}

type Failure = (u8, usize, usize);
const INVALID: Failure = (0, 0, 0);
const UNSUPPORTED: Failure = (10, 0, 0);

fn equations(input: &str, preview: bool) -> Result<Drawing, Failure> {
    // The numeric header contains page size, origin, frame size, switches
    // and six (color,width) pairs. Each editable scalar stays on its own
    // line so π / 2 works in a field exactly as it does in an equation.
    let mut lines = input.splitn(9, '\n');
    let header = lines.next().ok_or(INVALID)?;
    let fields = header
        .split_ascii_whitespace()
        .map(str::parse::<i32>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| INVALID)?;
    if fields.len() != 8 + 2 * COLORS.len() {
        return Err(INVALID);
    }
    let [w, h, x, y, dw, dh, axes, grid] = fields[..8] else {
        unreachable!()
    };
    if !(2000..=100000).contains(&w)
        || !(1000..=100000).contains(&h)
        || !(0..=w).contains(&x)
        || !(0..=h).contains(&y)
        || !(1000..=w - x).contains(&dw)
        || !(500..=h - y).contains(&dh)
    {
        return Err(INVALID);
    }
    let mut number = || lines.next().and_then(scalar).unwrap_or(f64::NAN);
    let params = [number(), number(), number()];
    let limits = Limits([number(), number(), number(), number()]);
    let text = lines.next().ok_or(INVALID)?;
    let mut graph = if preview {
        let mut g = PREVIEW
            .with_borrow(|last| last.as_ref().map(|g| g.while_typing(text, limits, params)))
            .ok_or(INVALID)?;
        g.axes = axes != 0;
        g.grid = grid != 0;
        g
    } else {
        Graph::new(text, limits, params, axes != 0, grid != 0)
            .map_err(|e| (e.problem as u8, e.line, e.column))?
    };
    let style = |i: usize| {
        let color = fields[8 + 2 * i] as u32;
        let width = fields[9 + 2 * i];
        if color > 0xffffff || !(1..=1000).contains(&width) {
            return Err(INVALID);
        }
        Ok(Style {
            color,
            width,
            fill: None,
        })
    };
    for (i, s) in graph.extra.iter_mut().enumerate() {
        *s = style(i + 1)?;
    }
    let size = Pt(w, h);
    let object = graph.object(Pt(x, y), Pt(x + dw, y + dh), style(0)?);
    if !object.valid(size) {
        return Err(INVALID);
    }
    Ok(Drawing {
        size,
        objects: vec![object],
    })
}

fn render(drawing: Drawing, original: Option<&str>) -> Result<String, Failure> {
    let [object] = &drawing.objects[..] else {
        return Err(UNSUPPORTED);
    };
    let Object {
        graph: Some(g),
        style,
        ..
    } = object
    else {
        return Err(UNSUPPORTED);
    };
    let (at, end) = object.corners();
    let Pt(w, h) = drawing.size;
    let Pt(dw, dh) = end - at;
    let geometry = g.geometry(Pt(dw, dh), *style);
    let [a, b, c] = g.params;
    let [x0, x1, y0, y1] = g.limits.0;
    // NUL separates the blocks. No NUL can occur in the validated grammar.
    let mut data = format!(
        "{w} {h} {} {} {dw} {dh} {} {} {} {} {LABEL_COLOR}\0{a} {b} {c} {x0} {x1} {y0} {y1}\0",
        at.0, at.1, g.axes as u8, g.grid as u8, geometry.visible as u8, geometry.font
    );
    for i in 0..g.rows.len() {
        let s = g.style(i, *style);
        let _ = write!(data, "{} {} ", s.color, s.width);
    }
    data.push('\0');
    data.push_str(&g.text());
    data.push('\0');
    if let Some(raw) = original {
        data.push_str(raw);
    } else {
        data.push_str(&drawing.code("\n"));
    }
    data.push('\0');
    for stroke in geometry.strokes {
        let _ = write!(data, "{} {} ", stroke.color, stroke.width);
        for (start, [x, y]) in stroke.points {
            let _ = write!(data, "{}{x:.4} {y:.4}", if start { 'M' } else { 'L' });
        }
        data.push('\n');
    }
    data.push('\0');
    for ([x, y], text) in geometry.labels {
        let _ = writeln!(data, "{x} {y} {text}");
    }
    PREVIEW.with_borrow_mut(|v| *v = Some((**g).clone()));
    Ok(data)
}

fn process(input: &str, code: bool) -> Result<String, Failure> {
    if code {
        let scene = Drawing::read(input).map_err(|line| (0, line, 0))?;
        render(scene, Some(input))
    } else {
        render(equations(input, false)?, None)
    }
}

#[no_mangle]
pub extern "C" fn plot(code: bool, preview: bool) -> *const i32 {
    TEXT.with_borrow_mut(|buf| {
        let result = std::str::from_utf8(buf).map_err(|_| INVALID).and_then(|s| {
            if preview && !code {
                // A recovery preview can never provide copyable source.
                render(equations(s, true)?, Some(""))
            } else {
                process(s, code)
            }
        });
        RESULT.with_borrow_mut(|out| {
            out.clear();
            match result {
                Ok(data) => {
                    *buf = data.into_bytes();
                    out.extend([1, buf.as_ptr() as i32, buf.len() as i32, 0]);
                }
                Err((kind, row, col)) => out.extend([0, i32::from(kind), row as i32, col as i32]),
            }
            out.as_ptr()
        })
    })
}

fn numbers<const N: usize>(values: [f64; N]) -> *const f64 {
    OUTPUT.with_borrow_mut(|out| {
        out.clear();
        out.extend(values);
        out.as_ptr()
    })
}

#[no_mangle]
pub extern "C" fn plot_bind(start: usize, end: usize) -> *const f64 {
    TEXT.with_borrow(|bytes| {
        PREVIEW.with_borrow(|scene| {
            let (Some(g), Ok(line)) = (scene, std::str::from_utf8(bytes)) else {
                return std::ptr::null();
            };
            let Some(b) = g.bind_number(line, start..end) else {
                return std::ptr::null();
            };
            numbers([
                b.field as f64,
                b.value,
                line[..b.range.start].encode_utf16().count() as f64,
                line[..b.range.end].encode_utf16().count() as f64,
                u8::from(b.replacement.starts_with(' ')) as f64,
                u8::from(b.replacement.ends_with(' ')) as f64,
            ])
        })
    })
}

#[no_mangle]
pub extern "C" fn plot_unused() -> i32 {
    PREVIEW.with_borrow(|g| {
        g.as_ref()
            .and_then(Graph::unused_parameter)
            .map_or(-1, |i| i as i32)
    })
}

#[no_mangle]
pub extern "C" fn plot_uses(row: usize, field: usize) -> bool {
    PREVIEW.with_borrow(|g| g.as_ref().is_some_and(|g| g.uses_field(row, field)))
}

#[no_mangle]
pub extern "C" fn plot_fix(field: usize, first: u32) -> *const i32 {
    TEXT.with_borrow_mut(|bytes| {
        let fixed = PREVIEW.with_borrow(|scene| {
            let (value, line) = std::str::from_utf8(bytes).ok()?.split_once('\n')?;
            let g = scene.as_ref()?;
            let text = g.fix_field(line, field, value)?;
            let ink = g
                .comparison_ink(first, &text)
                .map_or(-1, |color| color as i32);
            Some((text, ink))
        });
        let Some((next, ink)) = fixed else {
            return std::ptr::null();
        };
        *bytes = next.into_bytes();
        RESULT.with_borrow_mut(|out| {
            out.clear();
            out.extend([bytes.as_ptr() as i32, bytes.len() as i32, ink]);
            out.as_ptr()
        })
    })
}

#[no_mangle]
pub extern "C" fn plot_grip(
    field: usize,
    preferred: usize,
    u: f64,
    v: f64,
    w: f64,
    h: f64,
    radius: f64,
) -> *const f64 {
    let grip = PREVIEW.with_borrow(|scene| {
        scene
            .as_ref()?
            .grip(field, preferred, [u, v], [w, h], radius)
    });
    GRIP.replace(grip);
    let Some(g) = grip else {
        return std::ptr::null();
    };
    let [dx, dy] = g.direction().unwrap_or([0.; 2]);
    numbers([
        g.row as f64,
        g.at[0],
        g.at[1],
        dx,
        dy,
        g.origin,
        u8::from(g.used) as f64,
    ])
}

#[no_mangle]
pub extern "C" fn plot_pull(du: f64, dv: f64, snap: bool) -> *const f64 {
    GRIP.with_borrow(|grip| {
        let Some(g) = grip else {
            return std::ptr::null();
        };
        let Some(value) = g.pull([du, dv], snap) else {
            return std::ptr::null();
        };
        let [u, v] = g.position(value);
        numbers([value, u, v])
    })
}

#[no_mangle]
pub extern "C" fn math_key() -> *const i32 {
    TEXT.with_borrow_mut(|buf| {
        let Some((value, caret)) = std::str::from_utf8(buf)
            .ok()
            .and_then(|s| s.split_once('\n'))
            .and_then(|(k, selection)| super::graph::math_key(k, selection))
        else {
            return std::ptr::null();
        };
        let caret = value[..caret].encode_utf16().count();
        *buf = value.into_bytes();
        RESULT.with_borrow_mut(|out| {
            out.clear();
            out.extend([buf.as_ptr() as i32, buf.len() as i32, caret as i32]);
            out.as_ptr()
        })
    })
}

#[no_mangle]
pub extern "C" fn plot_hit(u: f64, v: f64, w: f64, h: f64, radius: f64) -> i32 {
    PREVIEW.with_borrow(|scene| {
        scene
            .as_ref()
            .and_then(|g| g.hit([u, v], [w, h], radius))
            .map_or(-1, |i| i as i32)
    })
}

#[no_mangle]
pub extern "C" fn trace(row: usize, u: f64, v: f64) -> *const f64 {
    PREVIEW.with_borrow(|scene| {
        let Some(g) = scene else {
            return std::ptr::null();
        };
        let Some([x, y]) = g.trace(row, [u, v]) else {
            return std::ptr::null();
        };
        let [a, b] = g.position([x, y]).unwrap_or([f64::NAN; 2]);
        numbers([x, y, a, b])
    })
}

#[no_mangle]
pub extern "C" fn plot_crossings() -> *const f64 {
    PREVIEW.with_borrow(|scene| {
        let Some(g) = scene else {
            return std::ptr::null();
        };
        let hits = g.crossings();
        OUTPUT.with_borrow_mut(|out| {
            out.clear();
            out.push(hits.len() as f64);
            for p in hits {
                out.extend(p);
                out.extend(g.limits.world(p));
            }
            out.as_ptr()
        })
    })
}

#[no_mangle]
pub extern "C" fn plot_fit(w: i32, h: i32, equal: bool) -> *const f64 {
    PREVIEW.with_borrow(|scene| {
        let Some(g) = scene else {
            return std::ptr::null();
        };
        let size = Pt(w, h);
        let limits = if equal {
            g.limits.equal_scale(size)
        } else {
            g.fit(size)
        };
        numbers(limits.0)
    })
}

#[no_mangle]
pub extern "C" fn navigate(
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
    scale: f64,
    u: f64,
    v: f64,
) -> *const f64 {
    let limits = Limits([x0, x1, y0, y1]);
    let result = if scale == 0. {
        limits.pan([u, v])
    } else {
        limits.zoom(scale, [u, v])
    };
    numbers(result.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn structured_input_round_trips_without_executing_source() {
        let req="20000 10000 0 0 20000 10000 1 1 2386624 80 12796485 80 0 60 0 60 0 60 0 60\nπ/2\n1\n0\n-6\n6\n-3\n3\ny=a sin(b x)+c\nx=y²";
        let encoded = process(req, false).unwrap();
        let parts: Vec<_> = encoded.split('\0').collect();
        assert_eq!(parts.len(), 7);
        assert!(parts[4].contains(r"\x -> a * plot_sin(b * x) + c"));
        assert_eq!(process(parts[4], true).unwrap(), encoded);
        assert!(parts[5].contains(" M"));
        assert!(process(&req.replace("x=y²", "x=a+"), false).is_err());
        assert!(process(&req.replace("π/2", "a"), false).is_err());
        assert!(process(&req.replace("sin(b x)", "builtin::abort"), false).is_err());
    }
}
