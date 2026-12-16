//! Bounded RFC 1950/1951 reader for PNG IDAT. No preset dictionary.
//! The reading crate enables only image's JPEG codec.
use anyhow::{bail, ensure, Context, Result};

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn take(&mut self, n: usize) -> Result<usize> {
        let mut result = 0;
        for i in 0..n {
            let b = self.data.get(self.pos / 8).context("truncated deflate")?;
            result |= (((*b >> (self.pos % 8)) & 1) as usize) << i;
            self.pos += 1;
        }
        Ok(result)
    }
}

// Canonical codes in increasing length, then symbol order.
struct Tree {
    counts: [usize; 16],
    symbols: Vec<usize>,
}
impl Tree {
    fn new(lengths: &[usize], single_ok: bool) -> Result<Self> {
        let mut counts = [0; 16];
        let mut symbols = Vec::new();
        let mut free = 1isize;
        for (len, count) in counts.iter_mut().enumerate().skip(1) {
            for (sym, &n) in lengths.iter().enumerate() {
                if n == len {
                    *count += 1;
                    symbols.push(sym);
                }
            }
            free = 2 * free - *count as isize;
            ensure!(free >= 0, "oversubscribed deflate tree");
        }
        ensure!(
            free == 0 || (single_ok && symbols.len() == counts[1] && symbols.len() <= 1),
            "incomplete deflate tree"
        );
        Ok(Self { counts, symbols })
    }

    fn read(&self, bits: &mut Bits) -> Result<usize> {
        let (mut code, mut base) = (0, 0);
        for &count in &self.counts[1..] {
            code = 2 * code + bits.take(1)?;
            if code < count {
                return Ok(self.symbols[base + code]);
            }
            code -= count;
            base += count;
        }
        bail!("invalid deflate code")
    }
}

fn dynamic(bits: &mut Bits) -> Result<(Tree, Tree)> {
    let nl = bits.take(5)? + 257;
    let nd = bits.take(5)? + 1;
    ensure!(nl <= 286 && nd <= 30, "invalid deflate tree sizes");
    let mut code_lengths = [0; 19];
    for &i in &[
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ][..bits.take(4)? + 4]
    {
        code_lengths[i] = bits.take(3)?;
    }
    let tree = Tree::new(&code_lengths, false)?;
    let mut lengths = Vec::new();
    while lengths.len() < nl + nd {
        let (value, count) = match tree.read(bits)? {
            16 => (
                *lengths.last().context("missing previous code length")?,
                bits.take(2)? + 3,
            ),
            17 => (0, bits.take(3)? + 3),
            18 => (0, bits.take(7)? + 11),
            n => (n, 1),
        };
        lengths.resize(lengths.len() + count, value);
    }
    ensure!(
        lengths.len() == nl + nd && lengths[256] != 0,
        "invalid deflate lengths"
    );
    Ok((
        Tree::new(&lengths[..nl], true)?,
        Tree::new(&lengths[nl..], true)?,
    ))
}

pub(super) fn inflate(data: &[u8], size: usize) -> Result<Vec<u8>> {
    ensure!(
        data.len() >= 6
            && data[0] & 15 == 8
            && data[0] >> 4 <= 7
            && data[1] & 32 == 0
            && u16::from_be_bytes([data[0], data[1]]) % 31 == 0,
        "invalid zlib header"
    );
    let window = 256usize << (data[0] >> 4);
    let mut bits = Bits {
        data: &data[2..data.len() - 4],
        pos: 0,
    };
    let mut out = Vec::with_capacity(size);
    let mut fixed_lengths = [8; 288];
    fixed_lengths[144..256].fill(9);
    fixed_lengths[256..280].fill(7);
    let fixed = (
        Tree::new(&fixed_lengths, false)?,
        Tree::new(&[5; 32], false)?,
    );
    let mut blocks = 0;
    loop {
        blocks += 1;
        ensure!(blocks <= 65536, "too many deflate blocks");
        let last = bits.take(1)? == 1;
        let kind = bits.take(2)?;
        if kind == 0 {
            bits.pos = bits.pos.next_multiple_of(8);
            let n = bits.take(16)?;
            ensure!(
                n ^ bits.take(16)? == 65535 && out.len() + n <= size,
                "invalid stored block"
            );
            let start = bits.pos / 8;
            out.extend_from_slice(
                bits.data
                    .get(start..start + n)
                    .context("short stored block")?,
            );
            bits.pos += 8 * n;
        } else {
            let trees;
            let (literal, distance) = match kind {
                1 => &fixed,
                2 => {
                    trees = dynamic(&mut bits)?;
                    &trees
                }
                _ => bail!("reserved deflate block"),
            };
            loop {
                match literal.read(&mut bits)? {
                    b @ 0..=255 => {
                        ensure!(out.len() < size, "PNG expands beyond dimensions");
                        out.push(b as u8);
                    }
                    256 => break,
                    n @ 257..=285 => {
                        // RFC 1951 §3.2.5. Four lengths and two distances per extra-bit tier.
                        const LENGTH: [usize; 29] = [
                            3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51,
                            59, 67, 83, 99, 115, 131, 163, 195, 227, 258,
                        ];
                        let i = n - 257;
                        let len = LENGTH[i]
                            + bits.take(if i == 28 {
                                0
                            } else {
                                (i / 4).saturating_sub(1)
                            })?;
                        let d = distance.read(&mut bits)?;
                        ensure!(d < 30, "reserved distance");
                        let extra = (d / 2).saturating_sub(1);
                        let back = if d < 4 {
                            d + 1
                        } else {
                            1 + ((2 + (d % 2)) << extra) + bits.take(extra)?
                        };
                        ensure!(
                            back <= out.len() && back <= window && out.len() + len <= size,
                            "invalid PNG back-reference or expansion"
                        );
                        for _ in 0..len {
                            out.push(out[out.len() - back]);
                        }
                    }
                    _ => bail!("reserved length"),
                }
            }
        }
        if last {
            break;
        }
    }
    ensure!(
        bits.pos.div_ceil(8) == bits.data.len() && out.len() == size,
        "wrong PNG stream size"
    );
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &out {
        a = (a + u32::from(v)) % 65521;
        b = (b + a) % 65521;
    }
    ensure!(
        ((b << 16) | a).to_be_bytes() == data[data.len() - 4..],
        "wrong zlib checksum"
    );
    Ok(out)
}
