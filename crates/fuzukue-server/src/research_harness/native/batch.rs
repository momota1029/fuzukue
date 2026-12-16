//! Validate the entire list before the first read. Dispatch directly to
//! existing parsers so each operation retains its normal path checks.
use super::run;
use anyhow::{ensure, Context, Result};
use std::ffi::{OsStr, OsString};

pub(super) fn read_batch(args: &[OsString]) -> Result<i32> {
    let groups: Vec<_> = args.split(|arg| arg == OsStr::new("::")).collect();
    ensure!(
        (1..=32).contains(&groups.len()),
        "expected at most 32 reads"
    );
    let mut labels = Vec::with_capacity(groups.len());
    for group in &groups {
        let fields: Vec<_> = group
            .iter()
            .map(|v| v.to_str().context("expected UTF-8 arguments"))
            .collect::<Result<_>>()?;
        let [family, "--root", dir, command, rest @ ..] = fields.as_slice() else {
            anyhow::bail!("read-batch requires FAMILY --root DIR COMMAND [ARGS] for each read");
        };
        ensure!(!dir.is_empty() && !dir.starts_with('-'), "invalid root");
        // Keep this an explicit list. In particular no external builders,
        // execution, anchoring, export, output paths, nested batches or watch.
        let allowed = match (*family, *command) {
            (
                "method",
                "check" | "status" | "list" | "search" | "show" | "fingerprints" | "impact"
                | "closure" | "graph",
            ) => true,
            ("literature", "grounding") => !rest.is_empty(),
            ("literature", "excerpt") => matches!(rest, []|["show",_]),
            // Sibling indexes require explicit selection outside a read batch.
            ("literature", "workflow") => match rest {
                ["list"] => true,
                ["plan", name] => {
                    !name.is_empty() && !name.starts_with('-') && !name.contains(['/', '\\'])
                }
                _ => false,
            },
            ("literature", "comments") => rest.is_empty(),
            ("literature", "sketch") => matches!(rest, ["--check"]),
            ("literature", "classification") => matches!(rest, ["--summary"]),
            ("writing", "check" | "status" | "inspect" | "fingerprints" | "impact") => true,
            (
                "literature",
                "check" | "status" | "search" | "show" | "queue" | "compare" | "ledger"
                | "fingerprints" | "impact" | "closure",
            ) => true,
            ("book", "structure" | "preflight" | "course-structure") => true,
            ("slide", "check" | "map") => true,
            _ => false,
        };
        ensure!(allowed, "unsupported read operation");
        for arg in rest {
            ensure!(
                !arg.starts_with('-')
                    || matches!(*arg, "--route" | "--kind" | "--info" | "--json" | "--limit")
                    || (*family == "literature"
                        && matches!(
                            (*command, *arg),
                            ("sketch", "--check") | ("classification", "--summary")
                        ))
                    || (*family == "slide"
                        && matches!((*command, *arg), ("check", "--html") | ("map", "--tex"))),
                "unsupported read option"
            );
        }
        labels.push((*family, *command));
    }
    let mut status = 0;
    for (i, (group, (family, command))) in groups.into_iter().zip(labels).enumerate() {
        println!("== {} {family} {command} ==", i + 1);
        status = status.max(run(group).with_context(|| format!("read {} failed", i + 1))?);
    }
    Ok(status)
}
