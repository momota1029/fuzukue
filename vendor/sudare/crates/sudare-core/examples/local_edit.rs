use std::{hint::black_box, time::Instant};

use sudare_core::{Snapshot, SourceEdit, SourceRange};

const PARAGRAPH: &str = "日本語の本文 e\u{301} と記号 $a^2+b^2=c^2$ と \\textbf{太字} を含む段落 ABCDEFGHIJKLMNOPQRSTUVWXYZ。\r\n\r\n";

fn main() {
    println!("bytes,tokens,parse_ms,local_edit_ms");
    for count in [10, 100, 1_000, 4_000] {
        let source = PARAGRAPH.repeat(count);
        let start = count / 2 * PARAGRAPH.len() + PARAGRAPH.find('A').unwrap();
        let mut snapshot = Snapshot::parse(source.clone());
        let mut parse = Vec::new();
        let mut edit = Vec::new();
        for iteration in 0..32 {
            let input = source.clone();
            let begin = Instant::now();
            let full = black_box(Snapshot::parse(input));
            let parse_time = begin.elapsed();
            drop(full);

            let replacement = if iteration % 2 == 0 { "a" } else { "A" }.to_owned();
            let change = SourceEdit {
                range: SourceRange::new(start, start + 1),
                replacement,
            };
            let begin = Instant::now();
            snapshot.apply_edit(black_box(&change)).unwrap();
            let edit_time = begin.elapsed();
            if iteration >= 7 {
                parse.push(parse_time);
                edit.push(edit_time);
            }
        }
        parse.sort_unstable();
        edit.sort_unstable();
        println!(
            "{},{},{:.6},{:.6}",
            source.len(),
            snapshot.tokens().len(),
            parse[parse.len() / 2].as_secs_f64() * 1_000.0,
            edit[edit.len() / 2].as_secs_f64() * 1_000.0,
        );
    }
}
