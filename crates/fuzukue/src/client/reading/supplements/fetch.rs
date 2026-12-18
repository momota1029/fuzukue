//! One user-selected public HTTPS resource. Each hop gets a fresh, proxy-free
//! client with no ambient cookies, authentication or automatic redirects.
use super::{Failure, Hop, LIMIT};
use std::{
    io::{self, Read},
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::mpsc,
    time::{Duration, Instant},
};
use url::{Host, Url};

pub(super) fn permitted(raw: &str) -> Result<Url, Failure> {
    let blocked = Failure::Blocked;
    if raw.len() > 2048
        || raw.contains(['\\', '?', '#'])
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || !raw.starts_with("https://")
        || raw[8..].split('/').next().unwrap_or("").contains('@')
    {
        return Err(blocked);
    }
    let url = Url::parse(raw).map_err(|_| blocked)?;
    if url.as_str().len() > 2048
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(blocked);
    }
    let Some(Host::Domain(name)) = url.host() else {
        return Err(blocked);
    };
    if !name.contains('.')
        || name.split('.').any(|s| s.is_empty())
        || [".local", ".internal", ".localhost", ".home.arpa", ".onion"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
    {
        return Err(blocked);
    }
    Ok(url)
}

pub(super) fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !matches!(
            v.octets(),
            [0 | 10 | 127, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, ..]
                | [192, 88, 99, ..]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, ..]
                | [203, 0, 113, ..]
                | [224..=255, ..]
        ),
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..=0x3fff).contains(&a)
                && a != 0x2002
                && a != 0x3fff
                && !(a == 0x2001 && (b <= 0x1ff || b == 0xdb8))
        }
    }
}

// Return only the vetted addresses to the connector, never a second lookup.
// Bound the caller's wait even on hosts whose OS resolver stalls.
fn resolve(name: &str, timeout: Duration) -> io::Result<Vec<SocketAddr>> {
    let (tx, rx) = mpsc::sync_channel(1);
    let name = name.to_string();
    std::thread::Builder::new().spawn(move || {
        let _ = tx.send(
            name.to_socket_addrs()
                .map(|list| list.take(17).collect::<Vec<_>>()),
        );
    })?;
    let addresses = rx
        .recv_timeout(timeout.min(Duration::from_secs(4)))
        .map_err(|_| io::ErrorKind::TimedOut)??;
    if addresses.is_empty()
        || addresses.len() > 16
        || !addresses.iter().all(|a| a.port() == 443 && public(a.ip()))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(addresses)
}

pub(super) fn request(url: &Url, remaining: Duration) -> Result<ureq::Response, Failure> {
    let agent = ureq::AgentBuilder::new()
        .https_only(true)
        .redirects(0)
        .try_proxy_from_env(false)
        .resolver(move |name: &str| resolve(name, remaining))
        .timeout(remaining)
        .timeout_connect(remaining.min(Duration::from_secs(6)))
        .timeout_read(remaining.min(Duration::from_secs(6)))
        .build();
    match agent
        .get(url.as_str())
        .set("Accept-Encoding", "identity")
        .call()
    {
        Ok(response) | Err(ureq::Error::Status(_, response)) => Ok(response),
        Err(_) => Err(Failure::Network),
    }
}

pub(super) fn get(
    raw: &str,
    hops: &mut Vec<Hop>,
    mut send: impl FnMut(&Url, Duration) -> Result<ureq::Response, Failure>,
) -> Result<Vec<u8>, Failure> {
    use Failure::*;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut url = permitted(raw)?;
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(Network)?;
        let response = send(&url, remaining)?;
        let status = response.status();
        let mime = response
            .header("Content-Type")
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_ascii_lowercase();
        hops.push(Hop {
            url: url.to_string(),
            status,
            mime: mime.chars().take(96).collect(),
        });
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hops.len() > 3 || response.all("Location").len() != 1 {
                return Err(Blocked);
            }
            let raw = response.header("Location").ok_or(Blocked)?;
            if raw.contains(['@', '\\']) || raw.len() > 2048 {
                return Err(Blocked);
            }
            let next = url.join(raw).map_err(|_| Blocked)?;
            if next.origin() != url.origin() || hops.iter().any(|h| h.url == next.as_str()) {
                return Err(Blocked);
            }
            url = permitted(next.as_str())?;
            continue;
        }
        if status != 200 {
            return Err(Unavailable);
        }
        if matches!(mime.as_str(), "text/html" | "application/xhtml+xml") {
            return Err(Html);
        }
        if mime.len() > 96
            || response.all("Content-Type").len() > 1
            || response.has("Content-Range")
            || response.all("Transfer-Encoding").len() > 1
            || response
                .header("Transfer-Encoding")
                .is_some_and(|s| !s.eq_ignore_ascii_case("chunked"))
            || response.has("Content-Encoding")
            || response.all("Content-Length").len() > 1
            || (response.has("Transfer-Encoding") && response.has("Content-Length"))
        {
            return Err(Invalid);
        }
        let length = response
            .header("Content-Length")
            .map(|s| s.parse::<u64>())
            .transpose()
            .map_err(|_| Invalid)?;
        if length.is_some_and(|n| n > LIMIT) {
            return Err(Limit);
        }
        let mut bytes = vec![];
        response
            .into_reader()
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Network)?;
        if bytes.len() as u64 > LIMIT {
            return Err(Limit);
        }
        if length.is_some_and(|n| n != bytes.len() as u64) || bytes.is_empty() {
            return Err(Invalid);
        }
        if Instant::now() > deadline {
            return Err(Network);
        }
        return Ok(bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_special_addresses_and_credential_urls() {
        for ip in [
            "127.0.0.1",
            "169.254.169.254",
            "10.2.3.4",
            "192.168.0.2",
            "100.70.1.2",
            "198.18.0.2",
            "::1",
            "::ffff:1.2.3.4",
            "fe80::1",
            "2001:db8::1",
            "fc00::1",
            "2002:7f00::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for url in [
            "file:///tmp/a",
            "http://test.invalid",
            "https://127.1",
            "https://[::1]",
            "https://x.local/supp",
            "https://user:test@x.invalid",
            "https://test.invalid:8443",
            "https://test.invalid/?key=s",
        ] {
            assert!(permitted(url).is_err(), "{url}");
        }
    }
}
