//! TeX text metrics for the Latin Modern optical faces used by jsclasses
//! and Beamer. Shaping still owns clusters, ligatures, fallback and IDs.
//! A glyph's ink often extends a little below its TeX baseline. Using its
//! bounding box as the line depth moves a vertically centred frame.
use super::{Error, Glyphs, Paragraph};
mod widths;
const EM: f64 = 1_048_576.;

fn code(text: &str) -> Option<u8> {
    match text.as_bytes() {
        b"ff" => Some(11),
        b"fi" => Some(12),
        b"fl" => Some(13),
        b"ffi" => Some(14),
        b"ffl" => Some(15),
        // OT1 and Unicode differ at these positions.
        [
            b'"' | b'\'' | b'<' | b'>' | b'\\' | b'^' | b'_' | b'\x60' | b'{' | b'|' | b'}' | b'~',
        ] => None,
        [n @ 32..=126] => Some(*n),
        _ => None,
    }
}
fn metric(face: usize, n: u8) -> Option<[i32; 3]> {
    let row = widths::LATIN.get(face.checked_sub(2)?)?;
    let index = if n < 16 { n - 11 } else { n - 32 + 5 };
    let entry = row[usize::from(index)];
    (entry[0] > 0).then_some(entry)
}

pub(super) fn dimensions(face: usize, size: f32, text: &str) -> Option<(u64, u64)> {
    let [_, up, down] = metric(face, code(text)?)?;
    let scale = |n: i32| (f64::from(n) * f64::from(size) * 1000. / EM).round() as u64;
    Some((scale(up), scale(down)))
}

pub(super) fn advances(
    p: &Paragraph,
    g: &mut Glyphs,
    first: usize,
    face: usize,
    em: f64,
) -> Result<(), Error> {
    let latin = (2..=16).contains(&face);
    let bullet = first == 0 && p.slide_format.is_some_and(|f| f.symbol);
    if !latin && !bullet {
        return Ok(());
    }
    let origin = g.position(first);
    let mut total = 0.;
    for i in first..g.items.len() {
        let range = g.items[i].text_range.clone();
        let text = &p.text[range.clone()];
        let adjacent = i + 1 < g.items.len() && g.items[i + 1].text_range == range
            || i > first && g.items[i - 1].text_range == range;
        let mut advance = f64::from(g.items[i].x_advance);
        if bullet && i == 0 {
            // beamerinnerthemedefault raises the AMS triangle by 1.25pt.
            if let Some(size) = p.runs[0].size {
                g.items[i].y_offset += 1.25 * (72. / 72.27) / size;
            }
            advance = 7. / 9.;
        } else if !adjacent
            && let Some(c) = code(text)
            && let Some([width, ..]) = metric(face, c)
        {
            let kern = g
                .items
                .get(i + 1)
                .and_then(|next| code(&p.text[next.text_range.clone()]))
                .map_or(0, |right| widths::kern(face, c, right));
            advance = f64::from(width + kern) / EM;
        }
        g.items[i].x_advance = advance as f32;
        total += advance * em;
        g.ends[i] = origin
            .checked_add(total.round() as u64)
            .ok_or(Error::Overflow)?;
    }
    Ok(())
}
