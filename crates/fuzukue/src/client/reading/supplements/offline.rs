//! Shared by the focused tests and the two-process headless scenario.
//! Construct real HTTP responses in memory, with no listening socket or DNS.
use super::*;
use fuzukue_server_protocol::DocumentLocator;

const PAPER: &[u8] = include_bytes!("../../../../../../tests/fixtures/paper/glasswing.pdf");
const S1: &str = include_str!("../../../../../../tests/fixtures/paper/S1.pdf");

fn archive(name: &str) -> Result<Vec<u8>> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer.start_file(
        name,
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )?;
    writer.write_all(b"A,B\n11,24\n")?;
    Ok(writer.finish()?.into_inner())
}

#[cfg_attr(test, test)]
pub(crate) fn publisher_regression() -> Result<()> {
    let profile = tempfile::tempdir()?;
    let root = profile.path();
    let source = Source {
        locator: DocumentLocator {
            toryo_id: "fixture".into(),
            root_id: "papers".into(),
            relative_path: "glasswing.pdf".into(),
        },
        sha256: hash(PAPER),
    };
    let mut lib = Library::load(root, &source)?;
    ensure!(!lib.absent);
    let doc = gpui_pdf::parse(Arc::new(PAPER.to_vec())).map_err(|_| anyhow::anyhow!("paper"))?;
    let mut found = discover(&doc);
    ensure!(found.len() == 1 && found[0].origin == Origin::Paper(1));
    let selected = found.remove(0);
    lib.edit(root, |l| {
        l.add(selected.clone());
        l.add(manual("https://publisher.invalid/unselected.zip").unwrap());
    })?;
    ensure!(lib.attempts.is_empty());
    let metadata=candidates(r#"{"url":"https://publisher.invalid/article","supplementaryMaterial":[{"contentUrl":"https://publisher.invalid/data.zip"},{"url":"https://localhost/file.pdf"}]}"#).unwrap();
    ensure!(
        metadata.len() == 1
            && metadata[0].origin == Origin::Publisher
            && metadata[0].name.ends_with("data.zip")
    );
    ensure!(lib
        .retrieve_with(root, metadata[0].clone(), |_, _| panic!("not selected"))
        .is_err());
    let mut requests = vec![];
    lib.retrieve_with(root, selected.clone(), |url, _| {
        requests.push(url.path().to_owned());
        Ok(match url.path() {
            "/supplement/S1.pdf" => "HTTP/1.1 302 Found\r\nLocation: /public/S1.pdf\r\n\r\n"
                .parse()
                .unwrap(),
            "/public/S1.pdf" => {
                format!("HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\n\r\n{S1}")
                    .parse()
                    .unwrap()
            }
            _ => panic!("unselected candidate"),
        })
    })?;
    ensure!(
        requests == ["/supplement/S1.pdf", "/public/S1.pdf"]
            && lib.items.len() == 1
            && lib.attempts[0].hops.len() == 2
    );
    let target = lib.items[0].target(1).unwrap();
    ensure!(lib.read(root, &target)?.1 == S1.as_bytes());
    for (response, expected) in [
        (
            "404 Missing\r\nContent-Type: text/html\r\n\r\nGone",
            Failure::Unavailable,
        ),
        ("403 Denied\r\n\r\n", Failure::Unavailable),
        (
            "200 OK\r\nContent-Type: text/html\r\n\r\nSign in",
            Failure::Html,
        ),
        (
            "200 OK\r\nContent-Type: application/pdf\r\n\r\n<html>Denied",
            Failure::Html,
        ),
        (
            "200 OK\r\nContent-Type: application/pdf\r\n\r\n%PDF-1.4 truncated",
            Failure::Invalid,
        ),
        ("200 OK\r\nContent-Length: 33554433\r\n\r\n", Failure::Limit),
        (
            "302 Found\r\nLocation: http://publisher.invalid/a\r\n\r\n",
            Failure::Blocked,
        ),
        (
            "302 Found\r\nLocation: https://127.0.0.1/private\r\n\r\n",
            Failure::Blocked,
        ),
        (
            "302 Found\r\nLocation: //other.invalid/a\r\n\r\n",
            Failure::Blocked,
        ),
        (
            "302 Found\r\nLocation: /file?access=secret\r\n\r\n",
            Failure::Blocked,
        ),
        (
            "302 Found\r\nLocation: /supplement/S1.pdf\r\n\r\n",
            Failure::Blocked,
        ),
    ] {
        lib.retrieve_with(root, selected.clone(), |url, _| {
            assert_eq!(url.as_str(), selected.name);
            Ok(format!("HTTP/1.1 {response}").parse().unwrap())
        })?;
        ensure!(
            lib.attempts.last().unwrap().result == Err(expected)
                && lib.items.len() == 1
                && !lib.absent
        );
    }
    let mut redirects = 0;
    lib.retrieve_with(root, selected.clone(), |_, _| {
        redirects += 1;
        Ok(
            format!("HTTP/1.1 307 Redirect\r\nLocation: /loop{redirects}\r\n\r\n")
                .parse()
                .unwrap(),
        )
    })?;
    ensure!(redirects == 4 && lib.attempts.last().unwrap().result == Err(Failure::Blocked));
    lib.retrieve_with(root, selected.clone(), |_, _| Err(Failure::Network))?;
    ensure!(lib.attempts.last().unwrap().result == Err(Failure::Network));
    for denied in [
        "https://user@example.invalid/supplement.pdf",
        "https://site.invalid/data?private=x",
        "file:///supplement.pdf",
        "https://127.1/",
        "https://x.invalid:8443/data",
    ] {
        ensure!(manual(denied).is_err());
    }
    ensure!(!fetch::public("::ffff:127.0.0.1".parse()?) && !fetch::public("10.0.0.1".parse()?));
    let mut png = Cursor::new(vec![]);
    image::RgbImage::new(32, 16).write_to(&mut png, image::ImageFormat::Png)?;
    let image = root.join("panel-B.png");
    fs::write(&image, png.get_ref())?;
    lib.import(root, &image)?;
    lib.import(root, &image)?;
    ensure!(lib.items.len() == 2 && lib.items[1].target(1).unwrap().part == Part::Image);
    let zip = root.join("observations.zip");
    fs::write(&zip, archive("table-S2.csv")?)?;
    lib.import(root, &zip)?;
    ensure!(lib.items.len() == 3 && lib.items[2].target(1).unwrap().part == Part::Member(1));
    ensure!(inspect(&archive("../outside")?, "application/zip") == Err(Failure::Invalid));
    ensure!(!root.join("table-S2.csv").exists());
    let position = gpui_pdf::ReadingPosition {
        page: 0,
        x: 0.2,
        y: 0.43,
        zoom: Some(1.35),
        fit_page: false,
    };
    let paper = Bookmark {
        position: position.into(),
        mark: Some(Anchor::Area {
            page: 1,
            rect: [0.5, 0.4, 0.3, 0.2],
        }),
    };
    lib.edit(root, |l| {
        l.back = Some(paper.clone());
        l.register("Fig. 2B".into(), paper.clone(), None);
        l.figures[0].explain = true;
        for (i, label) in ["Fig. 2B", "Fig. 2B", "Table S2"].iter().enumerate() {
            l.register(label.to_string(), paper.clone(), l.items[i].target(1));
        }
        l.register("Fig. 2A".into(), paper.clone(), None);
    })?;
    let mut saved = Library::load(root, &source)?;
    ensure!(
        saved.back == Some(paper)
            && saved.figures == lib.figures
            && saved.attempts.len() == lib.attempts.len()
    );
    ensure!(saved.figures.iter().filter(|l| l.explain).count() == 1 && saved.items.len() == 3);
    ensure!(
        saved.figures.len() == 3
            && saved.figures[0].targets.len() == 2
            && saved.figures[2].targets.is_empty()
    );
    let other = Source {
        sha256: hash(b"changed"),
        ..source.clone()
    };
    let mut another = Library::load(root, &other)?;
    ensure!(another.items.is_empty() && another.back.is_none() && !another.absent);
    another.edit(root, |l| l.absent = true)?;
    ensure!(Library::load(root, &other)?.absent);
    let bytes = directory(root, &source)?.join(&target.sha256);
    fs::write(&bytes, b"changed")?;
    ensure!(saved.read(root, &target).is_err());
    saved.retrieve_with(root, selected, |_, _| {
        Ok(ureq::Response::new(200, "OK", S1).unwrap())
    })?;
    ensure!(
        saved.attempts.last().unwrap().result == Err(Failure::Storage)
            && fs::read(bytes)? == b"changed"
    );
    Ok(())
}
