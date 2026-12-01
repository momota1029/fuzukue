use std::fmt::Write as _;

/// Two distinctly colored blocks on a synthetic one-page PDF.
pub fn colored_pdf(width: u32, height: u32) -> Vec<u8> {
    let stream = "0.90 0.02 0.75 rg\n10 10 80 80 re f\n0.02 0.75 0.90 rg\n110 10 80 80 re f\n";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << >> /Contents 4 0 R >>"),
        format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut xref = String::from("xref\n0 5\n0000000000 65535 f\r\n");
    for (index, object) in objects.iter().enumerate() {
        write!(xref, "{:010} 00000 n\r\n", pdf.len()).unwrap();
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1).unwrap();
    }
    let xref_offset = pdf.len();
    write!(pdf, "{xref}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n").unwrap();
    pdf.into_bytes()
}
