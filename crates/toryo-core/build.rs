#[path = "../fuzukue/assets/app-icon/windows/embed.rs"]
mod app_icon;

fn main() {
    app_icon::embed_windows_icon(std::path::Path::new("../fuzukue/assets/app-icon/windows"));
}
