//! A sequence of equal-width minipages and connectors has editable
//! structure. Only use the shorthand when the actual arguments agree.
use super::*;

fn stages(body: &str, arguments: usize) -> bool {
    let width = match arguments {
        4 => "0.43",
        6 => "0.27",
        8 => "0.195",
        _ => return false,
    };
    let mut expected = r"\noindent".to_string();
    for i in 0..arguments / 2 {
        if i > 0 {
            expected.push_str(r"\hfill\flowarrow\hfill");
        }
        expected.push_str(&format!(
            r"\flowbox[{width}\linewidth]{{#{}}}{{#{}}}",
            2 * i + 1,
            2 * i + 2
        ));
    }
    expected.push_str(r"\par");
    body.split_whitespace().collect::<String>() == expected
}

impl Document {
    fn flow_block(&mut self, name: &str, text: &str, depth: usize) -> Result<()> {
        if !text.trim().is_empty() {
            self.paragraph();
            self.emit(format!(r"\{name}{{"));
            self.paragraph();
            self.render(text, depth + 1)?;
            self.paragraph();
            self.emit("}");
            self.paragraph();
        }
        Ok(())
    }

    pub(super) fn flow_command(
        &mut self,
        cmd: &str,
        body: &str,
        args: &[&str],
        depth: usize,
    ) -> Result<bool> {
        if body.contains(r"\flowbox") && stages(body, args.len()) {
            self.paragraph();
            self.emit(r"\pipeline{");
            self.paragraph();
            for pair in args.chunks_exact(2) {
                self.emit(r"\stage[");
                self.render_title(pair[0], depth + 1)?;
                self.emit("]{");
                self.paragraph();
                self.render(pair[1], depth + 1)?;
                self.paragraph();
                self.emit("}");
                self.paragraph();
            }
            self.emit("}");
            self.paragraph();
            return Ok(true);
        }
        let (main, next) = match (cmd, args) {
            ("srctag", [source]) if body.contains(r"\flowsize{source}") => {
                self.flow_block("srctag", source, depth)?;
                return Ok(true);
            }
            ("closing", [next, main]) if body.contains(r"\flowsize{closing}") => (*main, *next),
            ("nextq", [main, next]) if body.trim() == r"\closing[#2]{#1}" => (*main, *next),
            _ => return Ok(false),
        };
        self.flow_block("closing", main, depth)?;
        if !next.trim().is_empty() {
            self.emit(r"\question[");
            self.render_title(next, depth + 1)?;
            self.emit("]");
            self.paragraph();
        }
        Ok(true)
    }
}

#[test]
fn box_pair_requires_the_original_argument_order() {
    let spec = r"\noindent\flowbox[0.43\linewidth]{#1}{#2}\hfill\flowarrow\hfill\flowbox[0.43\linewidth]{#3}{#4}\par";
    assert!(stages(spec, 4));
    assert!(!stages(spec, 6));
    assert!(!stages(&spec.replace("#2", "#1"), 4));
}
