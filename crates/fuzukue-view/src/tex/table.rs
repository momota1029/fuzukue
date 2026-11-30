use super::{Flow, Inline, Input, Reader, Run, Spanned};

#[derive(Debug, Clone, Copy)]
pub(super) enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug)]
pub(super) struct Table {
    pub columns: Vec<Align>,
    pub rows: Vec<Row>,
    pub captions: Vec<Vec<Run>>,
}

#[derive(Debug)]
pub(super) struct Row {
    pub rule_above: bool,
    pub cells: Vec<Cell>,
}

#[derive(Debug)]
pub(super) struct Cell {
    pub span: usize,
    pub content: Vec<Run>,
}

impl Reader<'_> {
    pub(super) fn table(&self, input: &mut Input<'_>, name: &str) -> Flow {
        let base = name.trim_end_matches('*');
        if name == "tabular*" || base == "tabularx" {
            input.arg('{'); // Allocated width.
        }
        input.arg('['); // Vertical alignment or longtable placement.
        let mut table = Table {
            columns: Vec::new(),
            rows: Vec::new(),
            captions: Vec::new(),
        };
        if let Some(spec) = input.arg('{') {
            columns(spec, &mut table.columns);
        }

        let mut row = Row { rule_above: false, cells: Vec::new() };
        let mut start = input.pos;
        let mut depth = 0usize;
        let mut inline_math = None;
        let mut closed = false;
        while !input.rest().is_empty() {
            let at = *input;
            if depth == 0 && inline_math.is_none() && input.environment_end(name) {
                self.finish_table_row(&mut table, &mut row, cell_input(at, start), base);
                closed = true;
                break;
            }
            if input.take("%") {
                input.comment();
                continue;
            }
            if let Some(code) = input.code_at_start() {
                input.pos = code.range.end;
                continue;
            }
            if let Some(command) = input.control() {
                match command {
                    "(" | "[" if inline_math.is_none() => inline_math = Some(command),
                    ")" if inline_math == Some("(") => inline_math = None,
                    "]" if inline_math == Some("[") => inline_math = None,
                    "begin" if input.arg('{').is_some() => depth += 1,
                    "end" if depth != 0 && input.arg('{').is_some() => depth -= 1,
                    _ if depth != 0 || inline_math.is_some() => {}
                    "\\" | "tabularnewline" | "cr" => {
                        self.finish_table_row(&mut table, &mut row, cell_input(at, start), base);
                        input.take("*");
                        input.arg('[');
                        start = input.pos;
                    }
                    "caption" if row.cells.is_empty() => {
                        input.take("*");
                        input.arg('[');
                        if let Some(caption) = input.arg('{') {
                            table.captions.push(self.runs(caption));
                            start = input.pos;
                        }
                    }
                    "hline" | "toprule" | "midrule" | "bottomrule" | "cline" | "cmidrule"
                    | "hhline" | "hdashline" | "addlinespace" | "specialrule" | "morecmidrules"
                    | "endfirsthead" | "endhead" | "endfoot" | "endlastfoot"
                        if row.cells.is_empty() && empty(cell_input(at, start)) =>
                    {
                        input.arg('[');
                        match command {
                            "cmidrule" => {
                                input.spaces();
                                if input.take("(") {
                                    if let Some(end) = input.rest().find(')') {
                                        input.pos += end + 1;
                                    }
                                }
                                input.arg('{');
                            }
                            "cline" | "hhline" => { input.arg('{'); }
                            "specialrule" => {
                                for _ in 0..3 {
                                    input.arg('{');
                                }
                            }
                            _ => {}
                        }
                        row.rule_above |= !matches!(command, "addlinespace" | "morecmidrules");
                        start = input.pos;
                    }
                    _ => {}
                }
            } else if input.take("$") {
                let delimiter = if input.take("$") { "$$" } else { "$" };
                if inline_math == Some(delimiter) {
                    inline_math = None;
                } else if inline_math.is_none() {
                    inline_math = Some(delimiter);
                }
            } else if depth == 0 && inline_math.is_none() && input.take("&") {
                row.cells.push(self.table_cell(cell_input(at, start), base));
                start = input.pos;
            } else if input.arg_at_start() {
                // Braced content may contain ampersands and row breaks.
            } else {
                input.char();
            }
        }
        if !closed {
            self.finish_table_row(&mut table, &mut row, cell_input(*input, start), base);
        }
        let width = table.rows.iter().map(|row| row.cells.iter().map(|cell| cell.span).sum())
            .max().unwrap_or(0);
        table.columns.resize(width.max(table.columns.len()), Align::Left);
        Flow::Table(table)
    }

    fn finish_table_row(&self, table: &mut Table, row: &mut Row, cell: Input<'_>, base: &str) {
        if row.cells.is_empty() && empty(cell) {
            return;
        }
        row.cells.push(self.table_cell(cell, base));
        table.rows.push(std::mem::replace(row, Row { rule_above: false, cells: Vec::new() }));
    }

    fn table_cell(&self, mut cell: Input<'_>, base: &str) -> Cell {
        cell.skip_ignored();
        let mut span = 1;
        let mut content = cell;
        match cell.control() {
            Some("multicolumn") => {
                if let Some(count) = cell.arg('{').and_then(|n| n.rest().trim().parse::<usize>().ok()) {
                    cell.arg('{');
                    if let Some(value) = cell.arg('{') {
                        span = count.clamp(1, 256);
                        content = value;
                    }
                }
            }
            Some("multirow") => {
                cell.arg('[');
                cell.arg('{');
                cell.arg('[');
                cell.arg('{');
                cell.arg('[');
                if let Some(value) = cell.arg('{') {
                    content = value;
                }
            }
            _ => {}
        }
        let content = if base == "array" && !content.rest().contains('$') {
            let tex = content.rest().trim();
            if tex.is_empty() {
                Vec::new()
            } else {
                vec![Spanned { value: Inline::Math(self.expand_math(tex)), source: content.pos..content.end }]
            }
        } else {
            self.runs(content)
        };
        Cell { span, content }
    }
}

impl Input<'_> {
    fn arg_at_start(&mut self) -> bool {
        self.rest().starts_with('{') && self.arg('{').is_some()
    }
}

fn cell_input(at: Input<'_>, start: usize) -> Input<'_> {
    Input { pos: start, end: at.pos, ..at }
}

fn empty(mut cell: Input<'_>) -> bool {
    while !cell.rest().is_empty() {
        cell.skip_ignored();
        if cell.rest().is_empty() {
            break;
        }
        if !cell.control().is_some_and(|name| super::layout::skip(name, &mut cell)) {
            return false;
        }
    }
    true
}

fn columns(mut spec: Input<'_>, columns: &mut Vec<Align>) {
    while let Some(ch) = spec.char() {
        match ch {
            '>' | '<' | '@' | '!' => { spec.arg('{'); }
            '*' => {
                let count = spec.arg('{').and_then(|n| n.rest().trim().parse::<usize>().ok());
                if let (Some(count), Some(pattern)) = (count, spec.arg('{')) {
                    // Parse the sub-spec once even for repeated columns.
                    let mut repeated = Vec::new();
                    self::columns(pattern, &mut repeated);
                    let available = 256usize.saturating_sub(columns.len());
                    columns.extend(repeated.iter().copied().cycle().take(available.min(count.saturating_mul(repeated.len()))));
                }
            }
            'p' | 'm' | 'b' => {
                spec.arg('{');
                columns.push(Align::Left);
            }
            'c' => columns.push(Align::Center),
            'r' | 'S' => {
                if ch == 'S' { spec.arg('['); }
                columns.push(Align::Right);
            }
            ch if ch.is_ascii_alphabetic() => columns.push(Align::Left),
            _ => {}
        }
        if columns.len() == 256 { break; }
    }
}
