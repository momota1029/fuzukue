//! Small offline WebAssembly interface to the same curve construction,
//! picking and literal Yulang parser as the native drawing board.
// These modules are shared with the desktop app, including its other tools.
#[allow(dead_code)]
#[path = "../../../crates/fuzukue/src/v3/view/drawing/editing.rs"]
mod editing;
#[allow(dead_code)]
#[path = "../../../crates/fuzukue/src/v3/view/drawing/geometry.rs"]
mod geometry;
#[allow(dead_code)]
#[path = "../../../crates/fuzukue/src/v3/view/drawing/graph.rs"]
mod graph;
mod plot;
#[allow(dead_code)]
#[path = "../../../crates/fuzukue/src/v3/view/drawing/source.rs"]
mod source;
#[path = "../../../crates/fuzukue/src/v3/view/drawing/through.rs"]
mod through;
#[path = "../../../crates/fuzukue/src/v3/view/drawing/transform.rs"]
mod transform;
use geometry::{Drawing, Pt, Tool};
use kurbo::{BezPath, ParamCurve, PathSeg};
use std::cell::RefCell;

thread_local! {
    static INPUT: RefCell<Vec<Pt>> = RefCell::default();
    static SHARP: RefCell<Vec<usize>> = RefCell::default();
    static PATHS: RefCell<Vec<BezPath>> = RefCell::default();
    static OUTPUT: RefCell<Vec<f64>> = RefCell::default();
    static TEXT: RefCell<Vec<u8>> = RefCell::default();
    static RESULT: RefCell<Vec<i32>> = RefCell::default();
}

#[no_mangle]
pub extern "C" fn reset_paths() {
    PATHS.with_borrow_mut(Vec::clear);
}

#[no_mangle]
pub extern "C" fn push(x: i32, y: i32, corner: bool) {
    INPUT.with_borrow_mut(|points| {
        if corner {
            SHARP.with_borrow_mut(|indices| indices.push(points.len()));
        }
        points.push(Pt(x, y));
    });
}

// The output starts with the number of consecutive cubic records.
// A straight span is represented as a cubic for the SVG renderer only.
#[no_mangle]
pub extern "C" fn draw(closed: bool, tension: u8) -> *const f64 {
    let path = INPUT.with_borrow_mut(|points| {
        SHARP.with_borrow_mut(|corners| {
            let path = through::path(points, closed, tension, corners);
            points.clear();
            corners.clear();
            path
        })
    });
    let ptr = OUTPUT.with_borrow_mut(|buffer| {
        buffer.clear();
        buffer.push(0.);
        for c in path.segments() {
            let controls = match c {
                PathSeg::Cubic(b) => [b.p0, b.p1, b.p2, b.p3],
                _ => [c.start(), c.eval(1. / 3.), c.eval(2. / 3.), c.end()],
            };
            for p in controls {
                buffer.extend([p.x, p.y])
            }
        }
        buffer[0] = ((buffer.len() - 1) / 8) as f64;
        buffer.as_ptr()
    });
    PATHS.with_borrow_mut(|paths| paths.push(path));
    ptr
}

#[no_mangle]
pub extern "C" fn fits(i: usize, width: i32, w: i32, h: i32) -> bool {
    PATHS.with_borrow(|paths| {
        paths.get(i).is_some_and(|path| {
            let (a, b) = geometry::stroke_bounds(path, width);
            let size = Pt(w, h);
            !path.is_empty() && size.contains(a) && size.contains(b)
        })
    })
}

#[no_mangle]
pub extern "C" fn nearest(i: usize, x: i32, y: i32, radius: f32) -> *const i32 {
    let hit = PATHS.with_borrow(|paths| through::nearest(paths.get(i)?, Pt(x, y), radius));
    if let Some((index, Pt(a, b))) = hit {
        RESULT.with_borrow_mut(|buffer| {
            buffer.clear();
            buffer.extend([index as i32, a, b]);
            buffer.as_ptr()
        })
    } else {
        std::ptr::null()
    }
}

#[no_mangle]
pub extern "C" fn reserve(len: usize) -> *mut u8 {
    // Rewriting uses two consecutive commands (template and new geometry).
    if len > 8_000_000 {
        return std::ptr::null_mut();
    }
    TEXT.with_borrow_mut(|buf| {
        buf.resize(len, 0);
        buf.as_mut_ptr()
    })
}

// Read direct spline calls only. Nothing in the supplied text is executed.
// Negative returns give the error line. A zero denotes unsupported content.
#[no_mangle]
pub extern "C" fn parse(start: usize, end: usize) -> i32 {
    TEXT.with_borrow(|text| {
        let Ok(text) = std::str::from_utf8(text) else {
            return 0;
        };
        let (drawing, map) = match Drawing::mapped(text) {
            Ok(d) => d,
            Err(line) => return -(line as i32),
        };
        if drawing.objects.is_empty() {
            return 0;
        }
        RESULT.with_borrow_mut(|buffer| {
            buffer.clear();
            let sel = map
                .point_at(start..end)
                .and_then(|s| Some((s.object? as i32, s.single()? as i32)))
                .unwrap_or((-1, -1));
            buffer.extend([0, drawing.size.0, drawing.size.1, sel.0, sel.1]);
            for o in &drawing.objects {
                let Tool::Through { closed, tension } = o.tool else {
                    return 0;
                };
                buffer.extend([
                    o.points.len() as i32,
                    i32::from(closed),
                    i32::from(tension),
                    o.style.width,
                    o.style.color as i32,
                    o.style.fill.map_or(-1, |c| c as i32),
                ]);
                for (k, Pt(x, y)) in o.points.iter().enumerate() {
                    buffer.extend([*x, *y, i32::from(o.sharp.contains(&k))]);
                }
            }
            buffer[0] = buffer.len() as i32;
            buffer.as_ptr() as i32
        })
    })
}

// Preserve whitespace in direct calls after graphical edits. TEXT starts
// with the validated template and then the current, canonical command.
#[no_mangle]
pub extern "C" fn rewrite(offset: usize) -> *const i32 {
    TEXT.with_borrow_mut(|buf| {
        let Ok(text) = std::str::from_utf8(buf) else {
            return std::ptr::null();
        };
        let Some(raw) = text.get(..offset) else {
            return std::ptr::null();
        };
        let Ok(drawing) = Drawing::read(&text[offset..]) else {
            return std::ptr::null();
        };
        let out = drawing.rewrite(raw, "\n");
        *buf = out.into_bytes();
        RESULT.with_borrow_mut(|result| {
            result.clear();
            result.extend([buf.as_ptr() as i32, buf.len() as i32]);
            result.as_ptr()
        })
    })
}

#[no_mangle]
pub extern "C" fn point_range(i: usize, k: i32, series: bool) -> *const i32 {
    TEXT.with_borrow(|buf| {
        let Ok(text) = std::str::from_utf8(buf) else {
            return std::ptr::null();
        };
        let Ok((_, map)) = Drawing::mapped(text) else {
            return std::ptr::null();
        };
        let range = if series {
            map.series(i, k as usize)
        } else if k < 0 {
            map.command(i)
        } else {
            map.range(&editing::Selection::knot(i, k as usize))
        };
        let Some(r) = range else {
            return std::ptr::null();
        };
        RESULT.with_borrow_mut(|result| {
            result.clear();
            result.extend([
                text[..r.start].encode_utf16().count() as i32,
                text[..r.end].encode_utf16().count() as i32,
            ]);
            result.as_ptr()
        })
    })
}

// TEXT contains the unchanged diagram and the visible replacement. Return
// errors relative to that replacement, even for a line deep in a diagram.
#[no_mangle]
pub extern "C" fn splice(offset: usize, i: usize, k: i32, series: bool) -> i32 {
    TEXT.with_borrow_mut(|buf| {
        let Ok(text) = std::str::from_utf8(buf) else {
            return 0;
        };
        let Some(raw) = text.get(..offset) else {
            return 0;
        };
        let Ok((old, map)) = Drawing::mapped(raw) else {
            return 0;
        };
        let selection = if k < 0 {
            editing::Selection::whole(i)
        } else {
            editing::Selection::knot(i, k as usize)
        };
        let part = if series {
            source::Fragment::series(raw.to_owned(), &old, &map, i, k as usize)
        } else {
            source::Fragment::new(raw.to_owned(), &old, &map, &selection)
        };
        let Some(part) = part else {
            return 0;
        };
        match part.splice(&text[offset..]) {
            Ok((out, _, _)) => {
                *buf = out.into_bytes();
                RESULT.with_borrow_mut(|result| {
                    result.clear();
                    result.extend([buf.as_ptr() as i32, buf.len() as i32]);
                    result.as_ptr() as i32
                })
            }
            Err(line) => -(line as i32),
        }
    })
}

// Transform the selected points only. The caller passes them in selection
// order with push(). The geometric operations are the same as on the board.
#[no_mangle]
pub extern "C" fn transform(
    command: i32,
    ax: i32,
    ay: i32,
    x: i32,
    y: i32,
    flags: u32,
    width: i32,
    height: i32,
    radius: f32,
) -> *const i32 {
    use transform::{Frame, Grip, Transform};
    let mut o = geometry::Object::new(
        Tool::THROUGH,
        Pt::default(),
        geometry::Style::default(),
        String::new(),
    );
    INPUT.with_borrow_mut(|points| std::mem::swap(&mut o.points, points));
    INPUT.with_borrow_mut(Vec::clear);
    SHARP.with_borrow_mut(Vec::clear);
    let Some(frame) = Frame::new(&o, &[]) else {
        return std::ptr::null();
    };
    let start = Pt(ax, ay);
    let size = Pt(width, height);
    RESULT.with_borrow_mut(|out| {
        out.clear();
        if command < 0 {
            let (base, turn) = frame.lever(radius, size);
            let grip = match frame.hit(start, radius, size) {
                Some(Grip::Corner(i)) => i as i32,
                Some(Grip::Turn) => 4,
                Some(Grip::Body) => 5,
                None => -1,
            };
            out.extend([
                frame.lo.0, frame.lo.1, frame.hi.0, frame.hi.1, base.0, base.1, turn.1, grip,
            ]);
        } else {
            let change = match command {
                6 | 7 => Transform::Mirror(command == 6),
                8 | 9 => Transform::Rotate(if command == 8 { -90. } else { 90. }),
                _ => {
                    let grip = match command {
                        0..=3 => Grip::Corner(command as usize),
                        4 => Grip::Turn,
                        _ => Grip::Body,
                    };
                    frame.gesture(grip, start, Pt(x, y), flags & 1 != 0, flags & 2 != 0)
                }
            };
            out.push(if let Transform::Rotate(deg) = change {
                (deg * 10.).round() as i32
            } else {
                0
            });
            for Pt(x, y) in frame.apply(&o, &[], change).points {
                out.extend([x, y]);
            }
        }
        out.as_ptr()
    })
}
