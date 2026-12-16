use super::{crc32, inflate::inflate};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{ImageFormat, ImageReader, Limits};
use std::io::Cursor;

pub(super) struct Picture {
    pub ext: &'static str,
    pub bytes: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
    pub alpha: Vec<u8>,
}

fn dimensions(w: u32, h: u32, pixels: &mut u64) -> Result<(usize, usize)> {
    ensure!(
        (1..=8192).contains(&w) && (1..=8192).contains(&h),
        "invalid image dimensions (max 8192 per side)"
    );
    let count = u64::from(w) * u64::from(h);
    *pixels += count;
    ensure!(
        count <= 8_000_000 && *pixels <= 24_000_000,
        "image pixel budget exceeded"
    );
    Ok((w as usize, h as usize))
}

pub(super) fn decode(src: &str, pixels: &mut u64) -> Result<Picture> {
    let (header, data) = src
        .split_once(',')
        .context("expected embedded PNG or JPEG")?;
    ensure!(
        data.len() <= 12 * 1024 * 1024,
        "base64 image exceeds 12 MiB"
    );
    let bytes = STANDARD.decode(data).context("invalid base64 image")?;
    match header {
        "data:image/jpeg;base64" => {
            ensure!(
                bytes.starts_with(&[255, 216]) && bytes.ends_with(&[255, 217]),
                "invalid JPEG"
            );
            let reader = || ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Jpeg);
            let (w, h) = reader().into_dimensions()?;
            let (width, height) = dimensions(w, h, pixels)?;
            let mut decoder = reader();
            let mut limits = Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(64 * 1024 * 1024);
            decoder.limits(limits);
            let rgb = decoder.decode()?.into_rgb8().into_raw();
            ensure!(
                rgb.len() == width * height * 3,
                "inconsistent JPEG dimensions"
            );
            Ok(Picture {
                ext: "jpeg",
                bytes,
                width,
                height,
                rgb,
                alpha: vec![],
            })
        }
        "data:image/png;base64" => png(&bytes, pixels),
        _ => bail!("expected embedded PNG or JPEG"),
    }
}

fn be(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn png(bytes: &[u8], pixels: &mut u64) -> Result<Picture> {
    ensure!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "invalid PNG signature"
    );
    let mut clean = bytes[..8].to_vec();
    let mut rest = &bytes[8..];
    let mut header = None;
    let mut palette = &[][..];
    let mut trns = &[][..];
    let mut data = Vec::new();
    let mut started = false;
    let mut ended = false;
    let mut chunks = 0;
    loop {
        chunks += 1;
        ensure!(
            chunks <= 65536 && rest.len() >= 12,
            "missing PNG chunk or too many chunks"
        );
        let n = be(rest) as usize;
        ensure!(n <= rest.len() - 12, "truncated PNG chunk");
        let (chunk, next) = rest.split_at(n + 12);
        rest = next;
        let kind = &chunk[4..8];
        let body = &chunk[8..8 + n];
        ensure!(
            kind.iter().all(u8::is_ascii_alphabetic)
                && crc32(&chunk[4..8 + n]) == be(&chunk[8 + n..]),
            "invalid PNG chunk or CRC"
        );
        ensure!(header.is_some() || kind == b"IHDR", "missing PNG header");
        if started && kind != b"IDAT" {
            ended = true;
        }
        match kind {
            b"IHDR" => {
                ensure!(
                    header.is_none() && n == 13 && body[10..12] == [0, 0] && body[12] <= 1,
                    "invalid PNG header"
                );
                header = Some(body);
            }
            b"PLTE" => {
                ensure!(
                    !started
                        && palette.is_empty()
                        && trns.is_empty()
                        && n > 0
                        && n <= 768
                        && n % 3 == 0,
                    "invalid palette"
                );
                palette = body;
            }
            b"tRNS" => {
                ensure!(
                    !started && trns.is_empty() && n > 0,
                    "invalid PNG transparency"
                );
                trns = body;
            }
            b"IDAT" => {
                ensure!(!ended, "disjoint PNG data");
                started = true;
                data.extend_from_slice(body);
            }
            b"IEND" => {
                ensure!(n == 0 && rest.is_empty() && started, "invalid PNG end");
                clean.extend_from_slice(chunk);
                break;
            }
            b"acTL" | b"fcTL" | b"fdAT" => bail!("animated PNG unsupported"),
            // Strip ancillary metadata, including potentially compressed profiles/text.
            _ if kind[0].is_ascii_lowercase() => continue,
            _ => bail!("unsupported critical PNG chunk"),
        }
        clean.extend_from_slice(chunk);
    }
    let hdr = header.context("missing PNG header")?;
    let (width, height) = dimensions(be(hdr), be(&hdr[4..]), pixels)?;
    let depth = hdr[8] as usize;
    let color = hdr[9];
    let channels = match (color, depth) {
        (0, 1 | 2 | 4 | 8 | 16) if palette.is_empty() && matches!(trns.len(), 0 | 2) => 1,
        (2, 8 | 16) if matches!(trns.len(), 0 | 6) => 3,
        (3, 1 | 2 | 4 | 8)
            if !palette.is_empty()
                && palette.len() / 3 <= 1 << depth
                && trns.len() <= palette.len() / 3 =>
        {
            1
        }
        (4, 8 | 16) if trns.is_empty() && palette.is_empty() => 2,
        (6, 8 | 16) if trns.is_empty() => 4,
        _ => bail!("invalid PNG color type, depth or transparency"),
    };
    let bpp = channels * depth;
    // Adam7 passes: start x/y and column/row strides.
    let passes: &[(usize, usize, usize, usize)] = if hdr[12] == 0 {
        &[(0, 0, 1, 1)]
    } else {
        &[
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ]
    };
    let row_size = |x, dx| (width.saturating_sub(x).div_ceil(dx) * bpp).div_ceil(8);
    let size = passes
        .iter()
        .filter(|&&(x, _, _, _)| x < width)
        .map(|&(x, y, dx, dy)| (1 + row_size(x, dx)) * height.saturating_sub(y).div_ceil(dy))
        .sum();
    let raw = inflate(&data, size)?;
    let mut rows = raw.as_slice();
    let mut rgb = vec![0; width * height * 3];
    let mut alpha = vec![255; width * height];
    for &(x0, y0, dx, dy) in passes {
        if x0 >= width {
            continue;
        }
        let len = row_size(x0, dx);
        let mut prev = vec![0; len];
        let mut row = prev.clone();
        for y in (y0..height).step_by(dy) {
            let filter = rows[0];
            row.copy_from_slice(&rows[1..=len]);
            rows = &rows[len + 1..];
            unfilter(filter, &mut row, &prev, bpp.div_ceil(8))?;
            for (i, x) in (x0..width).step_by(dx).enumerate() {
                let sample = |c: usize| -> u16 {
                    let bit = (i * channels + c) * depth;
                    let k = bit / 8;
                    if depth == 16 {
                        u16::from_be_bytes([row[k], row[k + 1]])
                    } else {
                        u16::from(row[k] >> (8 - depth - bit % 8)) & ((1 << depth) - 1)
                    }
                };
                let byte = |c| ((u32::from(sample(c)) * 255) / ((1u32 << depth) - 1)) as u8;
                let transparent = || {
                    !trns.is_empty()
                        && trns
                            .chunks_exact(2)
                            .enumerate()
                            .all(|(c, v)| sample(c) == u16::from_be_bytes([v[0], v[1]]))
                };
                let (pixel, a) = match color {
                    0 => ([byte(0); 3], if transparent() { 0 } else { 255 }),
                    2 => (
                        [byte(0), byte(1), byte(2)],
                        if transparent() { 0 } else { 255 },
                    ),
                    3 => {
                        let j = sample(0) as usize;
                        ensure!(3 * j + 2 < palette.len(), "invalid palette index");
                        (
                            [palette[3 * j], palette[3 * j + 1], palette[3 * j + 2]],
                            trns.get(j).copied().unwrap_or(255),
                        )
                    }
                    4 => ([byte(0); 3], byte(1)),
                    _ => ([byte(0), byte(1), byte(2)], byte(3)),
                };
                let p = y * width + x;
                rgb[p * 3..p * 3 + 3].copy_from_slice(&pixel);
                alpha[p] = a;
            }
            std::mem::swap(&mut prev, &mut row);
        }
    }
    if alpha.iter().all(|&a| a == 255) {
        alpha = vec![];
    }
    Ok(Picture {
        ext: "png",
        bytes: clean,
        width,
        height,
        rgb,
        alpha,
    })
}

fn unfilter(filter: u8, row: &mut [u8], prev: &[u8], step: usize) -> Result<()> {
    for i in 0..row.len() {
        let a = if i >= step { row[i - step] } else { 0 };
        let b = prev[i];
        let c = if i >= step { prev[i - step] } else { 0 };
        let predict = match filter {
            0 => 0,
            1 => a,
            2 => b,
            3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
            4 => {
                let p = i32::from(a) + i32::from(b) - i32::from(c);
                [a, b, c]
                    .into_iter()
                    .min_by_key(|&v| (p - i32::from(v)).abs())
                    .unwrap_or(0)
            }
            _ => bail!("invalid PNG row filter"),
        };
        row[i] = row[i].wrapping_add(predict);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn deck_export_png_row_filters() {
    // Each filtered row should reconstruct [20, 45, 70] above [10, 30, 50].
    let prev = [10, 30, 50];
    for (filter, mut row) in [
        [20, 45, 70],
        [20, 25, 25],
        [10, 15, 20],
        [15, 20, 23],
        [10, 15, 20],
    ]
    .into_iter()
    .enumerate()
    {
        unfilter(filter as u8, &mut row, &prev, 1).unwrap();
        assert_eq!(row, [20, 45, 70]);
    }
    assert!(unfilter(5, &mut [0], &[0], 1).is_err());
}
