//! End-to-end timings on generated text using the real desktop editor.

use gpui_kit::base::input::RopeExt as _;

use super::{math_editor, pause, AsyncApp, Context, Instant, Result, Runner, Window, Workbench};
use anyhow::{ensure, Context as _};

pub(super) fn open_source(
    view: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
    path: &str,
    text: &str,
) {
    // Inject the generated source through the ordinary load-completion path.
    let protocol = view.protocol;
    view.protocol = protocol.min(fuzukue_proto::TEX_EDITOR_PROTOCOL - 1);
    view.open_source_file(path.into(), None, window, cx);
    view.protocol = protocol;
    let id = view.source.active_id().expect("opened source tab");
    view.complete_source_load_for_shot(id, text, window, cx);
    view.source.tex.line_open = true;
}

impl Runner {
    pub(super) async fn benchmark_sudare_editor(
        &self,
        cx: &mut AsyncApp,
        bytes: usize,
        markdown: bool,
        typing_samples: [&str; 2],
    ) -> Result<()> {
        ensure!(
            (100 * 1024..=10 * 1024 * 1024).contains(&bytes),
            "invalid benchmark size"
        );
        let (source, formulas) = synthetic_document(bytes, markdown);
        self.frame(cx)?;
        let baseline_rss = memory_kib("VmRSS:");
        let baseline_peak = memory_kib("VmHWM:");

        let start = Instant::now();
        let path = if markdown {
            "sudare-benchmark.md"
        } else {
            "sudare-benchmark.tex"
        };
        self.update(cx, |view, window, cx| {
            open_source(view, window, cx, path, &source)
        })?;
        let load_ms = milliseconds(start);
        self.frame(cx)?;
        let open_ms = milliseconds(start);
        let mut first_math_ms = None;
        let (index_ms, rows) = loop {
            let (ready, has_formula, rows) = self.update(cx, |view, _, cx| {
                let input = math_editor(view)
                    .context("benchmark source editor missing")?
                    .read(cx);
                Ok::<_, anyhow::Error>((
                    input.source_presentation_is_indexed(),
                    !input.visible_source_span_bounds().is_empty(),
                    input.text().lines_len(),
                ))
            })??;
            if has_formula {
                first_math_ms.get_or_insert_with(|| milliseconds(start));
            }
            if ready && first_math_ms.is_some() {
                break (milliseconds(start), rows);
            }
            ensure!(
                start.elapsed().as_secs() < 300,
                "viewport indexing did not finish: ready={ready}, has_formula={has_formula}"
            );
            pause(cx, 10).await;
            self.frame(cx)?;
        };
        let indexed_rss = memory_kib("VmRSS:");

        let mut scroll = Vec::new();
        for sample in 1..=32 {
            let row = ((sample * 17) % 33) * (rows - 1) / 33;
            let start = Instant::now();
            self.update(cx, |view, _, cx| {
                math_editor(view)
                    .unwrap()
                    .update(cx, |input, cx| input.center_on_line(row, cx));
            })?;
            self.frame(cx)?;
            scroll.push(milliseconds(start));
            let visibly_rendered = self.update(cx, |view, _, cx| {
                !math_editor(view)
                    .unwrap()
                    .read(cx)
                    .visible_source_span_bounds()
                    .is_empty()
            })?;
            ensure!(
                visibly_rendered,
                "no formula rendered at benchmark scroll row {row}"
            );
        }

        self.update(cx, |view, window, cx| {
            math_editor(view).unwrap().update(cx, |input, cx| {
                let row = rows * 3 / 5;
                let start = input.text().line_start_offset(row);
                input.set_selected_range(start..start, cx);
                input.center_on_line(row, cx);
                input.focus(window, cx);
            })
        })?;
        self.frame(cx)?;
        let mut typing = Vec::new();
        for text in typing_samples.into_iter().cycle().take(24) {
            let start = Instant::now();
            self.type_text(cx, text)?;
            self.frame(cx)?;
            typing.push(milliseconds(start));
        }
        eprintln!(
            "SUDARE_EDITOR_BENCH {}",
            serde_json::json!({
                "syntax": if markdown { "markdown" } else { "latex" },
                "bytes": bytes, "formulas": formulas, "buffer_rows": rows,
                "load_ms": load_ms, "open_ms": open_ms, "first_math_ms": first_math_ms, "index_ms": index_ms,
                "scroll": timing_summary(scroll), "typing": timing_summary(typing),
                "baseline_rss_kib": baseline_rss, "indexed_rss_kib": indexed_rss,
                "baseline_peak_kib": baseline_peak, "peak_rss_kib": memory_kib("VmHWM:"),
            })
        );
        Ok(())
    }
}

fn milliseconds(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}

fn timing_summary(mut samples: Vec<f64>) -> serde_json::Value {
    samples.sort_by(f64::total_cmp);
    serde_json::json!({
        "samples": samples.len(),
        "p50_ms": samples[samples.len().div_ceil(2) - 1],
        "p95_ms": samples[(samples.len() * 95).div_ceil(100) - 1],
        "max_ms": samples[samples.len() - 1],
    })
}

fn memory_kib(field: &str) -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix(field))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn synthetic_document(bytes: usize, markdown: bool) -> (String, usize) {
    use std::fmt::Write as _;

    const PROSE: &str = "The argument is local to the interval. The next iteration refines the bound and compares it with the value from the previous step.";
    let mut source = String::with_capacity(bytes);
    let suffix = if markdown { "" } else { "\\end{document}\n" };
    if !markdown {
        source.push_str("\\documentclass{article}\n\\begin{document}\n\n");
    }
    let mut formulas = 0;
    for index in 0.. {
        let mut paragraph = String::new();
        let mut count = 2;
        if index % 8 == 0 {
            let marker = if markdown {
                "## Calculation"
            } else {
                "\\section{Calculation}"
            };
            writeln!(&mut paragraph, "{marker}\n").unwrap();
        }
        let topic = if markdown {
            "**inductive**"
        } else {
            "\\textbf{inductive}"
        };
        let equation = match index % 3 {
            0 => r"x_i^2+\theta",
            1 => r"\frac{a_i+1}{2+b_i}",
            _ => r"\sum_{k=1}^n k^2",
        };
        writeln!(&mut paragraph,
            "Step {index} of the {topic} estimate uses ${equation}$ and $a_{index}=b_{index}^2$. {PROSE}\n",
        ).unwrap();
        if index % 8 == 0 {
            paragraph.push_str("$$\n\\frac{a+b}{c}=1+\\sum_{k=1}^{n} k^2\n$$\n\n");
            count += 1;
        }
        if source.len() + paragraph.len() + suffix.len() > bytes {
            break;
        }
        source.push_str(&paragraph);
        formulas += count;
    }
    // Printable prose padding keeps the declared byte size exact.
    let padding = bytes - source.len() - suffix.len();
    if padding > 0 {
        source.extend(
            PROSE
                .as_bytes()
                .iter()
                .copied()
                .cycle()
                .take(padding - 1)
                .map(char::from),
        );
        source.push('\n');
    }
    source.push_str(suffix);
    (source, formulas)
}
