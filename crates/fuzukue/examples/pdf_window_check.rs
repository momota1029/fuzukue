//! Exercise the native PDF pane and read pixels from its layer-backed Metal window.

#[cfg(target_os = "macos")]
mod fixtures;

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use anyhow::Context as _;
    use gpui_kit::{AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};
    use gpui_pdf::{PdfStyle, PdfView};

    let png = std::env::args_os().nth(1).context("supply the capture PNG path")?;
    let fixture = tempfile::tempdir()?;
    let fixture_path = fixture.path().join("colors.pdf");
    std::fs::write(&fixture_path, fixtures::colored_pdf(200, 100))?;
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(30));
        eprintln!("PDF window check timed out waiting for the native event loop");
        std::process::exit(1);
    });

    let result = Rc::new(RefCell::new(None));
    let completed = result.clone();
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Default::default(), size(px(720.), px(540.)),
            ))),
            ..Default::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("fuzukue PDF window check");
            cx.new(|cx| PdfView::new(fixture_path, Rc::new(PdfStyle::default), Rc::new(|| 1.0), cx))
        }).expect("open native PDF window");
        cx.activate(true);
        cx.spawn(async move |cx| {
            let capture = async {
                for _ in 0..100 {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    let image = cx.update(|cx| window.update(cx, |_, window, cx| {
                        let viewer = view.read(cx);
                        if let Some(error) = viewer.load_error() {
                            anyhow::bail!("{error}");
                        }
                        if !viewer.page_ready(0) {
                            return Ok(None);
                        }
                        let image = window.render_to_image().context("read the Metal window frame")?;
                        Ok::<_, anyhow::Error>(Some((image, window.scale_factor())))
                    }))??;
                    if let Some((image, scale)) = image {
                        let magenta = image.pixels().filter(|pixel| pixel[0] > 180 && pixel[1] < 70 && pixel[2] > 140).count();
                        let cyan = image.pixels().filter(|pixel| pixel[0] < 70 && pixel[1] > 140 && pixel[2] > 180).count();
                        image.save(&png)?;
                        if magenta > 500 && cyan > 500 {
                            println!("Native PDF window: scale {scale:.2}, {magenta} magenta and {cyan} cyan pixels");
                            return Ok(());
                        }
                    }
                }
                anyhow::bail!("expected two distinct PDF color blocks in the native window")
            }.await;
            *completed.borrow_mut() = Some(capture);
            cx.update(|cx| cx.quit());
        }).detach();
    });
    result.into_inner().context("PDF window closed before verification")?
}

#[cfg(not(target_os = "macos"))]
fn main() {}
