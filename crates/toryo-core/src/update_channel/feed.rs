use super::*;
use std::path::PathBuf;

fn http_url(feed: &Path) -> Option<&str> {
    feed.to_str()
        .filter(|value| value.starts_with("https://") || value.starts_with("http://"))
}

fn github_repository(feed: &Path) -> Option<&str> {
    feed.to_str()?.strip_prefix("github:")
}

pub(super) fn locator(feed: &Path) -> Result<PathBuf> {
    if github_repository(feed).is_some() || http_url(feed).is_some() {
        Ok(feed.to_owned())
    } else {
        Ok(std::path::absolute(feed)?)
    }
}

fn github_asset(base: &url::Url, repository: &str, relative: &Path) -> Result<url::Url> {
    let (owner, repo) = repository.split_once('/').context("expected github:OWNER/REPOSITORY")?;
    let valid_name = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    };
    ensure!(valid_name(owner) && valid_name(repo), "invalid GitHub repository name");
    let parts = relative.iter().map(|part| part.to_str().context("invalid GitHub asset path"))
        .collect::<Result<Vec<_>>>()?;
    let mut url = base.clone();
    {
        let mut segments = url.path_segments_mut().map_err(|_| anyhow::anyhow!("invalid GitHub URL"))?;
        segments.pop_if_empty().extend([owner, repo, "releases"]);
        match parts.as_slice() {
            ["channels", channel @ ("stable" | "dogfood"), "manifest.json"] => {
                segments.extend(["latest", "download", &format!("{channel}-channel.json")]);
            }
            ["releases", commit, path @ ..] => {
                revision(commit)?;
                segments.extend(["download", &format!("fuzukue-{commit}")]);
                match path {
                    ["manifest.json"] => { segments.push("manifest.json"); }
                    ["artifacts", role, platform, file]
                        if [role, platform, file].into_iter().all(|part| valid_name(part)) =>
                    {
                        segments.push(&format!("{role}-{platform}-{file}"));
                    }
                    _ => bail!("invalid GitHub release asset path"),
                }
            }
            _ => bail!("invalid GitHub channel asset path"),
        }
    }
    Ok(url)
}

fn download(url: &url::Url, redirects: u32) -> Result<Box<dyn Read>> {
    let response = ureq::AgentBuilder::new()
        .redirects(redirects)
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .get(url.as_str())
        .call()
        .with_context(|| format!("could not fetch update file {}", url.path()))?;
    Ok(Box::new(response.into_reader()))
}

// Transport is shared by notification and installation. Signed metadata authenticates the content.
pub(super) fn open(feed: &Path, relative: &Path) -> Result<Box<dyn Read>> {
    if let Some(repository) = github_repository(feed) {
        let url = github_asset(&url::Url::parse("https://github.com/")?, repository, relative)?;
        return download(&url, 5);
    }
    if let Some(url) = http_url(feed) {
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
        return download(&url, 0);
    }
    let path = feed.join(relative);
    let file = fs::File::open(&path).with_context(|| format!("open {}", path.display()))?;
    if !file.metadata()?.is_file() {
        bail!("update source is not a regular file: {}", path.display());
    }
    Ok(Box::new(file))
}

pub(super) fn open_published(feed: &Path, relative: &Path) -> Result<Box<dyn Read>> {
    if http_url(feed).is_some() || github_repository(feed).is_some() {
        return open(feed, relative);
    }
    let root = fs::canonicalize(feed)?;
    let path = root.join(relative);
    if fs::canonicalize(&path)? != path {
        bail!("update source is outside its published path");
    }
    open(&root, relative)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead as _, BufReader};
    use std::{net::TcpListener, time::Duration};

    #[test]
    fn github_feed_downloads_channel_and_revision_assets() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let base = url::Url::parse(&format!("http://{}/", listener.local_addr()?))?;
        let commit = "ab".repeat(20);
        let feed = Path::new(fuzukue_server_protocol::update::DEFAULT_FEED);
        let repository = github_repository(feed).expect("default release repository");
        let tag = format!("/{repository}/releases/download/fuzukue-{commit}");
        let channel = format!("/{repository}/releases/latest/download/stable-channel.json");
        let requests = [
            (channel, format!(
                "HTTP/1.1 302 Found\r\nLocation: {tag}/stable-channel.json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )),
            (format!("{tag}/stable-channel.json"), response("signed channel")),
            (format!("{tag}/manifest.json"), response("signed manifest")),
            (format!("{tag}/client-linux-x64-fuzukue-client"), response("client")),
        ];
        let server = std::thread::spawn(move || -> Result<()> {
            for (path, response) in requests {
                let (mut stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line)?;
                ensure!(line.starts_with(&format!("GET {path} ")), "unexpected request {line}");
                loop {
                    line.clear();
                    if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                        break;
                    }
                }
                stream.write_all(response.as_bytes())?;
            }
            Ok(())
        });
        for (path, expected) in [
            (PathBuf::from("channels/stable/manifest.json"), "signed channel"),
            (PathBuf::from(format!("releases/{commit}/manifest.json")), "signed manifest"),
            (PathBuf::from(format!("releases/{commit}/artifacts/client/linux-x64/fuzukue-client")), "client"),
        ] {
            let url = github_asset(&base, repository, &path)?;
            let mut actual = String::new();
            download(&url, 5)?.read_to_string(&mut actual)?;
            assert_eq!(actual, expected);
        }
        server.join().expect("mock GitHub server")?;
        assert!(github_asset(&base, "example/../fuzukue", Path::new("channels/stable/manifest.json")).is_err());
        Ok(())
    }

    fn response(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }
}
