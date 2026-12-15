//! Table content to Markdown.
//!
//! MinerU returns tables as Markdown pipe tables (passed through unchanged) or as HTML with
//! `rowspan`/`colspan`. A small scanner expands the HTML into a grid, repeating a spanned cell's
//! text in every grid cell it covers, and renders it as a pipe table whose first row is the header.
//! Content that is not a parseable table is kept as text with its tags stripped.

/// Spans beyond these are clamped so hostile or corrupt markup cannot allocate without bound.
const MAX_SPAN: usize = 64;
const MAX_ROWS: usize = 2000;

/// Markdown for a table block's `content`.
pub(super) fn to_markdown(content: &str) -> String {
    let trimmed = content.trim();
    if !trimmed.to_ascii_lowercase().contains("<table") {
        return trimmed.to_owned();
    }
    let rows = parse_rows(trimmed);
    let grid = expand(&rows);
    if grid.is_empty() {
        return collapse(&strip_tags(trimmed));
    }
    render(&grid)
}

#[derive(Debug)]
struct Cell {
    text: String,
    rowspan: usize,
    colspan: usize,
}

/// Rows of cells in document order. Only text inside `<td>`/`<th>` is kept.
fn parse_rows(html: &str) -> Vec<Vec<Cell>> {
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    let mut open: Option<Cell> = None;
    let mut depth = 0usize;
    let mut rest = html;
    while !rest.is_empty() {
        let Some(start) = rest.find('<') else {
            push_text(&mut open, rest);
            break;
        };
        push_text(&mut open, &rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            push_text(&mut open, &rest[start..]);
            break;
        };
        let tag = &after[..end];
        rest = &after[end + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match (name.as_str(), closing) {
            ("table", false) => depth += 1,
            ("table", true) => depth = depth.saturating_sub(1),
            // Nested tables are flattened into their cell's text.
            ("tr", false) if depth <= 1 => {
                close_cell(&mut open, &mut rows);
                rows.push(Vec::new());
            }
            ("tr", true) if depth <= 1 => close_cell(&mut open, &mut rows),
            ("td" | "th", false) if depth <= 1 => {
                close_cell(&mut open, &mut rows);
                if rows.is_empty() {
                    rows.push(Vec::new());
                }
                open = Some(Cell {
                    text: String::new(),
                    rowspan: span(tag, "rowspan"),
                    colspan: span(tag, "colspan"),
                });
            }
            ("td" | "th", true) if depth <= 1 => close_cell(&mut open, &mut rows),
            ("br" | "p" | "div", _) => push_text(&mut open, " "),
            _ => {}
        }
    }
    close_cell(&mut open, &mut rows);
    rows
}

fn push_text(open: &mut Option<Cell>, text: &str) {
    if let Some(cell) = open {
        cell.text.push_str(&decode(text));
    }
}

fn close_cell(open: &mut Option<Cell>, rows: &mut [Vec<Cell>]) {
    if let (Some(cell), Some(row)) = (open.take(), rows.last_mut()) {
        row.push(cell);
    }
}

/// The numeric value of a `rowspan`/`colspan` attribute inside a tag; 1 when absent or invalid.
fn span(tag: &str, attribute: &str) -> usize {
    let lowered = tag.to_ascii_lowercase();
    let Some(position) = lowered.find(attribute) else {
        return 1;
    };
    let value: String = lowered[position + attribute.len()..]
        .trim_start()
        .trim_start_matches('=')
        .trim_start()
        .trim_start_matches(['"', '\''])
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    value.parse::<usize>().ok().filter(|span| *span >= 1).map_or(1, |span| span.min(MAX_SPAN))
}

/// Expands spans into a rectangular grid; a spanned cell repeats its text in every cell it covers.
fn expand(rows: &[Vec<Cell>]) -> Vec<Vec<String>> {
    let height = rows.len().min(MAX_ROWS);
    let mut grid: Vec<Vec<Option<String>>> = vec![Vec::new(); height];
    for (row_index, row) in rows.iter().take(height).enumerate() {
        let mut column = 0;
        for cell in row {
            while grid[row_index].get(column).is_some_and(Option::is_some) {
                column += 1;
            }
            let text = collapse(&cell.text);
            for target in grid.iter_mut().skip(row_index).take(cell.rowspan) {
                if target.len() < column + cell.colspan {
                    target.resize(column + cell.colspan, None);
                }
                for slot in &mut target[column..column + cell.colspan] {
                    *slot = Some(text.clone());
                }
            }
            column += cell.colspan;
        }
    }
    let width = grid.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return Vec::new();
    }
    grid.into_iter()
        .map(|row| {
            let mut cells: Vec<String> = row.into_iter().map(Option::unwrap_or_default).collect();
            cells.resize(width, String::new());
            cells
        })
        .collect()
}

fn render(grid: &[Vec<String>]) -> String {
    let line = |row: &Vec<String>| {
        format!("| {} |", row.iter().map(|cell| cell.replace('|', "\\|")).collect::<Vec<_>>().join(" | "))
    };
    let width = grid.first().map_or(0, Vec::len);
    let separator = format!("| {} |", vec!["---"; width].join(" | "));
    let mut lines = Vec::with_capacity(grid.len() + 1);
    for (index, row) in grid.iter().enumerate() {
        lines.push(line(row));
        if index == 0 {
            lines.push(separator.clone());
        }
    }
    lines.join("\n")
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode(&out)
}

fn decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    text.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_passes_through_unchanged() {
        let table = "| a | b |\n| --- | --- |\n| 1 | 2 |";
        assert_eq!(to_markdown(&format!("  {table}\n")), table);
    }

    #[test]
    fn colspan_and_rowspan_repeat_their_text() {
        let html = "<table><tr><td rowspan=\"2\">Method</td><td colspan=\"2\">Mean</td></tr>\
                    <tr><td>a</td><td>b</td></tr><tr><td>X</td><td>1</td><td>2</td></tr></table>";
        assert_eq!(
            to_markdown(html),
            "| Method | Mean | Mean |\n| --- | --- | --- |\n| Method | a | b |\n| X | 1 | 2 |"
        );
    }

    #[test]
    fn attribute_forms_entities_inline_tags_and_pipes() {
        let html = "<TABLE><TR><TH colspan=2>A &amp; B</TH></TR>\
                    <tr><td>x<br>y</td><td><b>p|q</b></td></tr></TABLE>";
        assert_eq!(to_markdown(html), "| A & B | A & B |\n| --- | --- |\n| x y | p\\|q |");
    }

    #[test]
    fn ragged_rows_are_padded_and_spans_are_clamped() {
        let html = "<table><tr><td>a</td><td>b</td><td>c</td></tr><tr><td colspan=\"100000\">z</td></tr></table>";
        let markdown = to_markdown(html);
        assert!(
            markdown
                .lines()
                .all(|line| line.matches(" | ").count()
                    == markdown.lines().next().map_or(0, |l| l.matches(" | ").count()))
        );
        let open_ended = to_markdown("<table><tr><td rowspan=\"9999\">k</td><td>v</td></tr></table>");
        assert_eq!(open_ended, "| k | v |\n| --- | --- |");
    }

    #[test]
    fn unparseable_html_is_stripped_to_text() {
        assert_eq!(to_markdown("<table><caption>Only a caption</caption></table>"), "Only a caption");
        assert_eq!(to_markdown("<table>broken"), "broken");
    }
}
