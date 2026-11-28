fn main() {
    println!("cargo:rerun-if-env-changed=FUZUKUE_PDF_FONT_DIR");
    println!("cargo:rustc-check-cfg=cfg(pdf_japanese_fonts)");
    if std::env::var_os("FUZUKUE_PDF_FONT_DIR").is_some() {
        println!("cargo:rustc-cfg=pdf_japanese_fonts");
    }
}
