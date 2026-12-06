use super::*;

// HTTP transports immutable files. The publication signature authenticates their content.
pub(super) fn open(feed: &Path, relative: &Path) -> Result<Box<dyn Read>> {
    if let Some(url) = feed
        .to_str()
        .filter(|value| value.starts_with("https://") || value.starts_with("http://"))
    {
        let mut url = url::Url::parse(url)?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            bail!("the update feed URL must be a directory URL");
        }
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|_| anyhow::anyhow!("invalid feed URL"))?;
            segments.pop_if_empty();
            for component in relative {
                segments.push(component.to_str().context("invalid artifact path")?);
            }
        }
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(std::time::Duration::from_secs(300))
            .build();
        let response = agent
            .get(url.as_str())
            .call()
            .map_err(|_| anyhow::anyhow!("could not fetch update file {}", relative.display()))?;
        return Ok(response.into_reader());
    }
    let path = feed.join(relative);
    let file = fs::File::open(&path).with_context(|| format!("open {}", path.display()))?;
    if !file.metadata()?.is_file() {
        bail!("update source is not a regular file: {}", path.display());
    }
    Ok(Box::new(file))
}
