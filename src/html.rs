//! HTML to compact plain text, for wiki and forum pages.

/// Plain text of an HTML fragment: headings as `== x ==`, table rows as `a | b`.
pub fn to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 4);
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        push_text(&mut out, &rest[..start]);
        rest = &rest[start..];
        let closing = if rest.starts_with("<!--") {
            "-->"
        } else if rest.starts_with("<style") {
            "</style>"
        } else if rest.starts_with("<script") {
            "</script>"
        } else {
            ">"
        };
        let Some(end) = rest.find(closing) else {
            rest = "";
            break;
        };
        if closing == ">" {
            let tag = &rest[1..end];
            let name: String = tag
                .trim_start_matches('/')
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            let closes = tag.starts_with('/');
            match name.as_str() {
                "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let marks = "=".repeat(usize::from(name.as_bytes()[1] - b'0'));
                    if closes {
                        out.push_str(&format!(" {marks}\n"));
                    } else {
                        out.push_str(&format!("\n{marks} "));
                    }
                }
                "tr" | "p" | "div" | "ul" | "table" | "br" => out.push('\n'),
                "li" if !closes => out.push_str("\n* "),
                "td" | "th" if !closes => out.push_str(" | "),
                _ => {}
            }
        }
        rest = &rest[end + closing.len()..];
    }
    push_text(&mut out, rest);
    // Empty table cells and blank lines carry nothing.
    out.lines()
        .map(|line| {
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            let cells: Vec<&str> = line
                .split('|')
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .collect();
            cells.join(" | ")
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Appends HTML text content; line breaks in the source are just spacing.
fn push_text(out: &mut String, text: &str) {
    out.push_str(&decode_entities(&text.replace('\n', " ")));
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let decoded = rest.find(';').filter(|&end| end <= 10).and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "nbsp" => ' ',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_html_into_text() {
        let html = "<style>x{}</style><h2><span>Drops</span></h2><table><tr><th>Item</th>\n<th>Chance</th></tr><tr><td><a href=\"/w/X\">Bone</a></td><td>5&#37; &amp; more</td></tr></table><!-- c -->";
        assert_eq!(
            to_text(html),
            "== Drops ==\nItem | Chance\nBone | 5% & more"
        );
    }
}
