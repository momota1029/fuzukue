use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use gpui_kit::{AppContext as _, AsyncApp, px};

use super::Runner;

impl Runner {
    pub(super) async fn verify_github(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "title-github")?;
        self.click(cx, "github-report-menu")?;
        self.wait_github_control(cx, "github-report-send").await?;
        self.assert_visible(cx, "github-report-title-input", true)?;
        self.assert_visible(cx, "github-report-body-input", true)?;
        self.capture(cx, "fuzukue-client-github-report-preview.png")?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "github-report-dialog", false)?;

        self.click(cx, "title-github")?;
        self.click(cx, "github-issue-threads")?;
        self.wait_github_control(cx, "github-issue-example/fuzukue-72")
            .await?;
        self.wait_github_control(cx, "github-intake-example/fuzukue")
            .await?;
        self.wait_github_control(cx, "github-intake-example/other")
            .await?;
        self.capture(cx, "fuzukue-client-github-intake.png")?;
        self.click(cx, "github-issue-example/fuzukue-72")?;
        self.wait_github_control(cx, "github-open-reply").await?;
        self.click(cx, "github-open-reply")?;
        self.wait_github_control(cx, "github-send-reply").await?;
        self.capture(cx, "fuzukue-client-github-issue-thread.png")?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "github-issue-detail", false)?;
        self.wait_github_control(cx, "github-inbox-review-true-101")
            .await?;
        self.wait_github_control(cx, "github-inbox-link-101").await?;
        self.capture(cx, "fuzukue-client-github-inbox.png")?;
        self.click(cx, "github-inbox-review-true-101")?;
        self.wait_github_control(cx, "github-inbox-forward").await?;
        self.wait_github_control(cx, "github-inbox-browser").await?;
        self.capture(cx, "fuzukue-client-github-review.png")?;
        self.key(cx, "escape")?;
        Ok(())
    }

    async fn wait_github_control(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        for _ in 0..100 {
            if self.assert_visible(cx, id, true).is_ok() {
                return cx.update_window(self.handle, |_, window, cx| {
                    window.draw(cx).clear(cx);
                    let bounds = window
                        .shot_element_bounds(id)
                        .with_context(|| format!("Missing {id}"))?;
                    ensure!(
                        bounds.size.height >= px(44.) && bounds.size.width >= px(44.),
                        "{id} is smaller than 44 px"
                    );
                    Ok(())
                })?;
            }
            smol::Timer::after(Duration::from_millis(30)).await;
        }
        anyhow::bail!("Missing GitHub control {id}")
    }
}
