//! Scope hints use workspace aliases. The server schedules using real paths.
use super::*;

pub(super) fn overlaps(
    roots: &[String],
    paths: &[String],
    other: &[String],
    areas: &[String],
) -> bool {
    roots.iter().any(|left| {
        other.iter().any(|right| {
            if left.eq_ignore_ascii_case(right) {
                fuzukue_v3::office::overlap(paths, areas)
            } else {
                fuzukue_v3::office::overlap(std::slice::from_ref(left), std::slice::from_ref(right))
            }
        })
    })
}

fn active(job: &Job) -> bool {
    matches!(
        job.status,
        Status::Running | Status::Queued | Status::Blocked | Status::Held
    )
}

impl Desk {
    pub(super) fn office_scope(
        &self,
        roots: &[String],
        paths: &[String],
        id: &str,
        drafts: impl Iterator<Item = String>,
    ) -> Div {
        let busy = self
            .office
            .board
            .jobs
            .iter()
            .filter(|job| job.id != id && active(job))
            .filter(|job| overlaps(roots, paths, &job.workspaces, &job.paths))
            .map(|job| {
                compact(
                    jobs::subject(
                        job,
                        if job.title.is_empty() {
                            &job.message
                        } else {
                            &job.title
                        },
                    ),
                    30,
                )
            });
        let conflict = drafts.chain(busy).collect::<Vec<_>>().join(" · ");
        let area = if paths.is_empty() {
            tr!("v3-office-unscoped").to_owned()
        } else {
            paths.join(", ")
        };
        h_flex()
            .gap_3()
            .flex_wrap()
            .child(hint(format!("{}   {area}", tr!("v3-office-scope"))).text_color(rgb(GREEN)))
            .when(!conflict.is_empty(), |d| {
                d.child(hint(tr!("v3-office-overlap", names = conflict)).text_color(rgb(WARN)))
            })
    }

    pub(super) fn team_progress(&self, job: &Job) -> Option<Div> {
        let roots = &job.workspaces;
        let multi = job.workers.len() > 1;
        let mut lines = v_flex().gap_1();
        let mut visible = !roots.is_empty() || !job.paths.is_empty() || multi;
        if visible {
            let mut row = h_flex().gap_3().flex_wrap();
            if !roots.is_empty() {
                row = row.child(hint(format!(
                    "{}  {}",
                    tr!("v3-dev-continue"),
                    roots.join(", ")
                )));
            }
            if !roots.is_empty() || !job.paths.is_empty() {
                let checked = if active(job) { roots.as_slice() } else { &[] };
                row =
                    row.child(self.office_scope(checked, &job.paths, &job.id, std::iter::empty()));
            }
            if multi {
                let count = job.workers.iter().filter(|w| w.report.is_some()).count();
                row = row.child(hint(format!(
                    "{}  {count} / {}",
                    tr!("v3-office-reports"),
                    job.workers.len()
                )));
            }
            lines = lines.child(row);
        }
        for (i, worker) in job.workers.iter().enumerate() {
            let task = jobs::subject(job, &worker.task);
            let distinct =
                task != jobs::subject(job, &job.message) && task != jobs::subject(job, &job.title);
            let paths = !worker.paths.is_empty() && worker.paths != job.paths;
            let report = worker.report.as_deref().filter(|text| {
                !text.trim().is_empty()
                    && text.trim() != job.detail.trim()
                    && text.trim() != worker.task.trim()
            });
            // The job header already names a single worker and its status.
            if !multi && !worker.failed && !distinct && !paths && report.is_none() {
                continue;
            }
            visible = true;
            let mut row = h_flex().gap_2().flex_wrap();
            if multi || worker.failed {
                let (label, color) = if worker.failed {
                    (tr!("v3-office-failed"), WARN)
                } else if worker.report.is_some() {
                    (tr!("v3-done"), GREEN)
                } else if !active(job) {
                    (tr!("v3-office-cancelled"), MUTED)
                } else if worker.started {
                    (tr!("v3-working"), GREEN)
                } else {
                    (tr!("v3-office-queued"), MUTED)
                };
                row = row.child(
                    div()
                        .text_color(rgb(color))
                        .font_semibold()
                        .child(format!("{}  {label}", i + 1)),
                );
            }
            if multi {
                row = row.child(hint(if worker.model.is_empty() {
                    job.model.clone()
                } else {
                    worker.model.clone()
                }));
            }
            if worker.fast {
                row = row.child(hint("Fast"));
            }
            if !worker.effort.is_empty() {
                row = row.child(hint(models::effort_label(&worker.effort)));
            }
            if distinct || multi {
                row = row.child(hint(compact(task, 140)));
            }
            if paths {
                row = row.child(hint(worker.paths.join(", ")).text_color(rgb(GREEN)));
            }
            if let Some(text) = report {
                row = row.child(hint(compact(text, 200)));
            }
            lines = lines.child(row);
        }
        visible.then(|| lines.px_2().py_1().bg(rgb(0xf5f8f7)).rounded_md())
    }

    pub(super) fn progress_page(&self, cx: &Cx) -> Div {
        let page = v_flex().child(
            card()
                .child(
                    div()
                        .font_semibold()
                        .text_lg()
                        .child(tr!("v3-office-progress")),
                )
                .child(hint(tr!("v3-office-progress-help"))),
        );
        self.office_job_rows(page, jobs::Filter::All, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_workspaces_or_disjoint_files_do_not_overlap() {
        let root = ["desktop".to_owned()];
        let src = ["src".to_owned()];
        let rs = ["src/lib.rs".to_owned()];
        let docs = ["docs".to_owned()];
        assert!(overlaps(&root, &src, &root, &rs));
        assert!(overlaps(&root, &[], &root, &rs));
        assert!(!overlaps(&root, &docs, &root, &rs));
        assert!(!overlaps(&root, &src, &["other".to_owned()], &rs));
    }
}
