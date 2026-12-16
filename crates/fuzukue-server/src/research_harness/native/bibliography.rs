//! Explicit single-page bibliography download. Never called from check, watch,
//! preview, worker setup or batch reads. Send only explicit searches or IDs.
//! No automatic pagination, API credentials, retries, or full text.
use super::*;
use anyhow::ensure;
use fuzukue_cards::literature;
use serde_json::json;
use std::io::Read;
use std::time::Duration;

pub(super) const HELP: &str = "fetch crossref|openalex|pubmed|pmc --query TEXT --out NAME [--limit 1..100] [--online]\nfetch pubmed|pmc --ids ID[,ID...] --out NAME [--online]";
const LIMIT: u64 = 4 * 1024 * 1024;

fn endpoint(provider: &str, query: &str, limit: usize) -> Result<url::Url> {
    ensure!(
        !query.trim().is_empty() && query.len() <= 1024 && !query.chars().any(char::is_control),
        "invalid bibliography query"
    );
    ensure!((1..=100).contains(&limit), "expected 1 to 100 results");
    let (host, search, count, fields) = match provider {
        "crossref" => (
            "https://api.crossref.org/works",
            "query.bibliographic",
            "rows",
            "DOI,title,issued,license",
        ),
        "openalex" => (
            "https://api.openalex.org/works",
            "search",
            "per_page",
            "id,display_name,doi,publication_year,open_access,best_oa_location,primary_location",
        ),
        "pubmed" | "pmc" => {
            let mut url = eutils(provider, "esearch.fcgi")?;
            let term = if provider == "pmc" {
                format!("({query}) AND open access[filter]")
            } else {
                query.to_owned()
            };
            url.query_pairs_mut()
                .append_pair("term", &term)
                .append_pair("retmax", &limit.to_string());
            return Ok(url);
        }
        _ => bail!("expected crossref, openalex, pubmed or pmc"),
    };
    let mut endpoint = url::Url::parse(host)?;
    endpoint
        .query_pairs_mut()
        .append_pair(search, query)
        .append_pair(count, &limit.to_string())
        .append_pair("select", fields);
    Ok(endpoint)
}

fn download(endpoint: &url::Url) -> Result<Vec<u8>> {
    // Neither URL (query) nor server response (untrusted) belongs in errors.
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .https_only(true)
        .timeout_connect(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .build();
    let response = match agent
        .get(endpoint.as_str())
        .set("Accept", "application/json")
        .set(
            "User-Agent",
            concat!("Fuzukue-Bibliography/", env!("CARGO_PKG_VERSION")),
        )
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::Status(status, _)) => bail!("bibliography service returned HTTP {status}"),
        Err(_) => bail!("bibliography service unavailable"),
    };
    ensure!(
        response.status() == 200
            && response
                .content_type()
                .eq_ignore_ascii_case("application/json"),
        "expected JSON from bibliography service"
    );
    let mut raw = Vec::new();
    response
        .into_reader()
        .take(LIMIT + 1)
        .read_to_end(&mut raw)
        .map_err(|_| anyhow::anyhow!("incomplete bibliography response"))?;
    ensure!(
        raw.len() as u64 <= LIMIT,
        "bibliography response exceeds 4 MiB"
    );
    Ok(raw)
}

fn eutils(provider: &str, operation: &str) -> Result<url::Url> {
    let mut endpoint =
        url::Url::parse("https://eutils.ncbi.nlm.nih.gov/entrez/eutils/")?.join(operation)?;
    endpoint
        .query_pairs_mut()
        .append_pair("db", provider)
        .append_pair("retmode", "json")
        .append_pair("tool", "fuzukue");
    Ok(endpoint)
}

fn explicit_ids(provider: &str, raw: &str) -> Result<Vec<String>> {
    ensure!(raw.len() <= 2400, "too many IDs");
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for id in raw.split(',') {
        let id = if provider == "pmc" {
            id.strip_prefix("PMC").unwrap_or(id)
        } else {
            id
        };
        ensure!(
            (1..=20).contains(&id.len())
                && !id.starts_with('0')
                && id.bytes().all(|b| b.is_ascii_digit())
                && seen.insert(id)
                && ids.len() < 100,
            "expected 1 to 100 distinct numeric IDs"
        );
        ids.push(id.to_owned());
    }
    Ok(ids)
}

fn request(get: &mut impl FnMut(&url::Url) -> Result<Vec<u8>>, url: &url::Url) -> Result<String> {
    let bytes = get(url)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "bibliography response exceeds 4 MiB"
    );
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("expected UTF-8 bibliography"))
}

// Keep the selected directory open across the network wait. Both staging and
// linking use this descriptor, never a path obtained from the response.
fn publish(
    root: &Path,
    dir: &rustix::fd::OwnedFd,
    config: [u8; 32],
    file: &str,
    bytes: &[u8],
) -> Result<()> {
    use rustix::fs::{self as at, AtFlags, Mode, OFlags};
    let temp = format!(".fetch-{:032x}.tmp", rand::random::<u128>());
    let mut staged = File::from(at::openat(
        dir,
        &temp,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let result = (|| -> Result<()> {
        staged.write_all(bytes)?;
        staged.sync_all()?;
        let old = at::fstat(dir)?;
        let now = at::fstat(crate::confined_fs::open_root(root)?)?;
        ensure!(
            (old.st_dev, old.st_ino) == (now.st_dev, now.st_ino)
                && config == literature::Harness::fetch_fingerprint(root)?,
            "destination changed during fetch"
        );
        let original = at::fstat(&staged)?;
        let linked = at::statat(dir, &temp, AtFlags::SYMLINK_NOFOLLOW)?;
        ensure!(
            (original.st_dev, original.st_ino) == (linked.st_dev, linked.st_ino),
            "temporary file changed"
        );
        at::linkat(dir, &temp, dir, file, AtFlags::empty())?;
        Ok(())
    })();
    let cleaned = at::unlinkat(dir, &temp, AtFlags::empty());
    result?;
    cleaned?;
    Ok(())
}

pub(super) fn run(root: Option<&Path>, args: &[&str]) -> Result<i32> {
    run_with(root, args, download)
}

fn run_with(
    root: Option<&Path>,
    args: &[&str],
    mut get: impl FnMut(&url::Url) -> Result<Vec<u8>>,
) -> Result<i32> {
    let spec = Spec::new(
        HELP,
        1,
        1,
        &["--query", "--ids", "--limit", "--out"],
        &["--online"],
    );
    let Some(args) = spec.parse(args)? else {
        println!("{HELP}\nDefault is offline. --online sends the selection and creates NAME.json under the explicit root.");
        return Ok(0);
    };
    let provider = args.pos[0];
    let ncbi = matches!(provider, "pubmed" | "pmc");
    let query = args.get("--query");
    let (search, ids, limit) = match (query, args.get("--ids")) {
        (Some(query), None) => {
            let limit = args.get("--limit").unwrap_or("10").parse::<usize>()?;
            (Some(endpoint(provider, query, limit)?), vec![], limit)
        }
        (None, Some(raw)) if ncbi && args.get("--limit").is_none() => {
            let ids = explicit_ids(provider, raw)?;
            let n = ids.len();
            (None, ids, n)
        }
        _ => bail!("expected --query with optional --limit, or --ids alone for pubmed or pmc"),
    };
    let name = args.get("--out").context("missing --out")?;
    ensure!(
        (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "expected an output name without directory or extension"
    );
    let root = root.context("fetch requires an explicit --root")?;
    let file = format!("{name}.json");
    let dir = crate::confined_fs::open_root(root)?;
    let config = literature::Harness::fetch_fingerprint(root)?;
    ensure!(
        matches!(fs::symlink_metadata(root.join(&file)),Err(ref e) if e.kind()==io::ErrorKind::NotFound),
        "output exists or is inaccessible"
    );
    if !args.flags.contains("--online") {
        println!(
            "{}",
            json!({"online":false,"provider":provider,"limit":limit,
            "query_bytes":query.map_or(0,str::len),"max_requests":if ncbi && search.is_some(){2}else{1},"file":file})
        );
        return Ok(0);
    }
    let adapter = format!("--{provider}");
    let invalid = |_| anyhow::anyhow!("missing or invalid bibliography results");
    let (bytes, hits) = if ncbi {
        let ids = if let Some(url) = search {
            let raw = request(&mut get, &url)?;
            let ids = literature::parse_search_ids(root, &raw, limit).map_err(invalid)?;
            std::thread::sleep(Duration::from_millis(350));
            ids
        } else {
            ids
        };
        let mut url = eutils(provider, "esummary.fcgi")?;
        url.query_pairs_mut().append_pair("id", &ids.join(","));
        let raw = request(&mut get, &url)?;
        let projected =
            literature::project_summaries(root, &adapter, &raw, &ids).map_err(invalid)?;
        (projected, ids.len())
    } else {
        let raw = request(&mut get, &search.context("missing query")?)?;
        let hits = literature::validate_response(root, &adapter, &raw).map_err(invalid)?;
        ensure!(hits <= limit, "unexpected number of results");
        (raw.into_bytes(), hits)
    };
    publish(root, &dir, config, &file, &bytes)?;
    println!(
        "{}",
        json!({"online":true,"provider":provider,"hits":hits,"file":file,"sha256":hash(&bytes)})
    );
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_by_default_then_one_bounded_importable_page() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        fs::write(root.join("harness.toml"), "[project]\ntitle = 'Test'\n")?;
        let args = [
            "openalex",
            "--query",
            "月&api_key=X",
            "--limit",
            "1",
            "--out",
            "example",
            "--online",
        ];
        let file = root.join("example.json");
        run_with(Some(&root), &args[..7], |_| panic!("offline"))?;
        assert!(!file.exists());
        for raw in [
            r#"{"results":[{"id":"W1"},{"id":"W2"}]}"#,
            r#"{"results":[]}"#,
            r#"{"results":[{"id":"W1","id":"W2"}]}"#,
        ] {
            assert!(run_with(Some(&root), &args, |_| Ok(raw.as_bytes().to_vec())).is_err());
            assert!(!file.exists());
        }
        let raw = br#"{"results":[{"id":"W123"}]}"#;
        run_with(Some(&root), &args, |url| {
            assert_eq!(url.host_str(), Some("api.openalex.org"));
            assert_eq!(url.query_pairs().count(), 3);
            assert_eq!(url.query_pairs().next().unwrap().1, args[2]);
            Ok(raw.to_vec())
        })?;
        assert!(run_with(Some(&root), &args, |_| panic!("occupied")).is_err());
        assert_eq!(fs::read(&file)?, raw);
        assert!(run_with(
            Some(&root),
            &["crossref", "--query", "x", "--out", "../x", "--online"],
            |_| panic!()
        )
        .is_err());
        assert!(endpoint("https://other.invalid", "x", 1).is_err());
        assert!(endpoint("openalex", "x", 101).is_err());
        Ok(())
    }

    #[test]
    fn summaries_project_only_requested_metadata_and_keep_the_requested_order() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        fs::write(root.join("harness.toml"), "name = 'geometry'")?;
        fs::create_dir(root.join("pool"))?;
        fs::create_dir(root.join("pool/records"))?;
        fs::write(root.join("pool/records/broken.yaml"), "[[")?;
        assert!(literature::Harness::load(&root).is_err());
        let args = ["pmc", "--ids", "PMC8,13", "--out", "example", "--online"];
        let path = root.join("example.json");
        run_with(Some(&root), &args[..5], |_| panic!("offline"))?;
        assert!(!path.exists());
        let mut calls = 0;
        run_with(Some(&root), &args, |url| {
            calls += 1;
            assert_eq!(url.host_str(), Some("eutils.ncbi.nlm.nih.gov"));
            assert!(url.path().ends_with("/esummary.fcgi"));
            let pairs = url.query_pairs().collect::<BTreeMap<_, _>>();
            assert_eq!(pairs["id"], "8,13");
            assert_eq!(pairs["db"], "pmc");
            assert_eq!(pairs.len(), 4);
            Ok(serde_json::to_vec(&json!({"result":{"uids":["13","8"],
                "8":{"uid":"8","title":"Geometry","authors":[{"name":"A","extra":"discard"}],
                    "articleids":[{"idtype":"pmid","value":"21","other":"discard"}],"body":"discard"},
                "13":{"uid":"13","title":"Algebra"},"ignored":"discard"},"other":"discard"}))?)
        })?;
        assert_eq!(calls, 1);
        let raw = fs::read_to_string(path)?;
        assert!(!raw.contains("discard"));
        let response: serde_json::Value = serde_json::from_str(&raw)?;
        assert_eq!(response["result"]["uids"], json!(["8", "13"]));
        assert_eq!(response["result"]["8"]["authors"], json!(["A"]));
        assert_eq!(response["result"]["8"]["articleids"][0]["value"], "21");
        assert_eq!(
            literature::project_summaries(
                &root,
                "--pmc",
                &raw,
                &["8".to_owned(), "13".to_owned()]
            )?,
            raw.as_bytes()
        );
        Ok(())
    }

    #[test]
    fn bounded_search_sends_only_validated_ids_to_the_fixed_summary_service() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        fs::write(root.join("harness.toml"), "name = 'geometry'")?;
        let args = [
            "pubmed",
            "--query",
            "algebra&key=abc",
            "--limit",
            "1",
            "--out",
            "math",
            "--online",
        ];
        let mut calls = 0;
        for raw in [
            r#"{"esearchresult":{"idlist":[]}}"#,
            r#"{"esearchresult":{"idlist":["1","2"]}}"#,
            r#"{"esearchresult":{"idlist":["1"],"idlist":["2"]}}"#,
            r#"{"esearchresult":{"errorlist":{},"idlist":["1"]}}"#,
            r#"{"esearchresult":{"idlist":["1&term=x"]}}"#,
        ] {
            let err = run_with(Some(&root), &args, |url| {
                assert!(url.path().ends_with("/esearch.fcgi"));
                Ok(raw.as_bytes().to_vec())
            })
            .unwrap_err();
            assert!(!format!("{err:#}").contains("abc"));
        }
        run_with(Some(&root), &args, |url| {
            calls += 1;
            assert_eq!(url.host_str(), Some("eutils.ncbi.nlm.nih.gov"));
            let pairs = url.query_pairs().collect::<BTreeMap<_, _>>();
            assert_eq!(pairs["db"], "pubmed");
            if calls == 1 {
                assert_eq!(pairs["term"], args[2]);
                assert_eq!(pairs["retmax"], "1");
                assert_eq!(pairs.len(), 5);
                Ok(br#"{"esearchresult":{"idlist":["1"]}}"#.to_vec())
            } else {
                assert_eq!(pairs["id"], "1");
                assert_eq!(pairs.len(), 4);
                Ok(br#"{"result":{"uids":["1"],"1":{"uid":"1","title":"Geometry"}}}"#.to_vec())
            }
        })?;
        assert_eq!(calls, 2);
        assert!(root.join("math.json").exists());
        Ok(())
    }

    #[test]
    fn summaries_reject_mismatched_or_ambiguous_ids_and_changed_destinations() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?.join("corpus");
        fs::create_dir(&root)?;
        let config = root.join("harness.toml");
        fs::write(&config, "name = 'geometry'")?;
        let args = ["pubmed", "--ids", "1", "--out", "example", "--online"];
        let path = root.join("example.json");
        for invalid in ["1,01", "1,1", "0", "", "3&term=x", "PMC1", "3,"] {
            assert!(run_with(
                Some(&root),
                &["pubmed", "--ids", invalid, "--out", "example", "--online"],
                |_| panic!()
            )
            .is_err());
        }
        for raw in [
            r#"{"result":{"uids":["2"],"2":{}}}"#,
            r#"{"result":{"uids":["1"],"1":{}}}"#,
            r#"{"result":{"uids":["1"],"1":{"title":"Missing UID"}}}"#,
            r#"{"result":{"uids":["1"],"1":{"uid":"2"}}}"#,
            r#"{"result":{"uids":["1"],"1":{"error":"missing"}}}"#,
            r#"{"result":{"uids":["1"],"1":{"uid":"1","uid":"1"}}}"#,
            r#"{"result":{"uids":["1","1"],"1":{"uid":"1"}}}"#,
            r#"{"result":{"uids":["1"],"1":{"uid":"1","articleids":[{"idtype":"pmid","value":"2"}]}}}"#,
        ] {
            assert!(run_with(Some(&root), &args, |_| Ok(raw.as_bytes().to_vec())).is_err());
            assert!(!path.exists());
        }
        let good = br#"{"result":{"uids":["1"],"1":{"uid":"1","title":"Math"}}}"#;
        assert!(run_with(Some(&root), &args, |_| {
            fs::write(&config, "name = 'modified'")?;
            Ok(good.to_vec())
        })
        .is_err());
        assert!(!path.exists());
        let moved = root.with_file_name("old");
        assert!(run_with(Some(&root), &args, |_| {
            fs::rename(&root, &moved)?;
            fs::create_dir(&root)?;
            fs::copy(moved.join("harness.toml"), &config)?;
            Ok(good.to_vec())
        })
        .is_err());
        assert_eq!(fs::read_dir(moved)?.count(), 1);
        assert!(!path.exists());
        assert!(run_with(Some(&root), &args, |_| {
            fs::write(&path, "keep")?;
            Ok(good.to_vec())
        })
        .is_err());
        assert_eq!(fs::read_to_string(&path)?, "keep");
        assert_eq!(fs::read_dir(root)?.count(), 2);
        Ok(())
    }
}
