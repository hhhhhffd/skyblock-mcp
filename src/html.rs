//! HTML to compact plain text, for wiki and forum pages.

/// Plain text of an HTML fragment: headings as `== x ==`, table rows as `a | b`.
pub fn to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 4);
    let mut rest = html;
    let mut math = Math::default();
    while let Some(start) = rest.find('<') {
        push_text(&mut out, &rest[..start]);
        rest = &rest[start..];
        let closing = if rest.starts_with("<!--") {
            "-->"
        } else if rest.starts_with("<style") {
            "</style>"
        } else if rest.starts_with("<script") {
            "</script>"
        } else if rest.starts_with("<span") && tag_of(rest).contains("invslot-stacksize") {
            // A count drawn over an item icon: without the icon, digits that run together.
            "</span>"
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
            math.tag(&name, closes, tag.ends_with('/'), &mut out);
            if let Some(title) = attribute(tag, "data-minetip-title") {
                push_tooltip(
                    &mut out,
                    &title,
                    attribute(tag, "data-minetip-text").as_deref(),
                );
            }
            // Gray stars mark the ones an upgrade table has not reached.
            let gray_stars = name == "span" && !closes && tag.contains("color-gray");
            if gray_stars {
                let text = &rest[end + 1..];
                let length = text.len() - text.trim_start_matches('✪').len();
                if length > 0 {
                    out.push_str(&"☆".repeat(length / '✪'.len_utf8()));
                    rest = &text[length..];
                    continue;
                }
            }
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

/// The first tag of `html`, without the angle brackets' content after it.
fn tag_of(html: &str) -> &str {
    html.split_once('>').map_or(html, |(tag, _)| tag)
}

/// The decoded value of a `name="value"` attribute.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let (_, rest) = tag.split_once(&format!(" {name}=\""))?;
    let (value, _) = rest.split_once('"')?;
    Some(decode_entities(value))
}

/// Item tooltips of the wiki's inventory pictures carry data (rewards, requirements) that exists
/// nowhere in the text. `/` separates lines and `&x` is a color code.
fn push_tooltip(out: &mut String, title: &str, text: Option<&str>) {
    let plain = |value: &str| {
        let mut chars = value.chars();
        let mut plain = String::new();
        while let Some(c) = chars.next() {
            match c {
                '&' => {
                    chars.next();
                }
                '\\' => plain.extend(chars.next()),
                '/' => plain.push_str("; "),
                other => plain.push(other),
            }
        }
        plain
            .split(';')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("; ")
            .replace(":;", ":")
    };
    let title = plain(title);
    if title.is_empty() {
        return;
    }
    out.push('\n');
    out.push_str(&title);
    if let Some(text) = text.map(plain).filter(|t| !t.is_empty()) {
        out.push_str(": ");
        out.push_str(&text);
    }
    out.push('\n');
}

/// Writes MathML structure that plain text would lose: `(a)/(b)`, `x^(n)`.
#[derive(Default)]
struct Math {
    /// Open elements inside `<math>`: name and how many children have closed.
    open: Vec<(String, usize)>,
}

impl Math {
    fn tag(&mut self, name: &str, closes: bool, empty: bool, out: &mut String) {
        if empty || (self.open.is_empty() && name != "math") {
            return;
        }
        if !closes {
            match name {
                "mfrac" => out.push('('),
                "msqrt" => out.push_str("sqrt("),
                _ => {}
            }
            self.open.push((name.to_string(), 0));
            return;
        }
        self.open.pop();
        if matches!(name, "mfrac" | "msqrt") {
            out.push(')');
        }
        if let Some((parent, children)) = self.open.last_mut() {
            *children += 1;
            if *children == 1 {
                match parent.as_str() {
                    "mfrac" => out.push_str(")/("),
                    "msup" => out.push('^'),
                    "msub" => out.push('_'),
                    _ => {}
                }
            }
        }
    }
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
    fn keeps_fractions_tooltips_and_star_tiers() {
        let math = "<math><mrow><mn>1</mn><mo>+</mo><mfrac><mrow><mtext>CW</mtext></mrow><mn>100</mn></mfrac></mrow></math>";
        assert_eq!(to_text(math), "1+(CW)/(100)");
        let slot = r#"<span data-minetip-title="&amp;cLevel IX" data-minetip-text="&amp;7Rewards:/  &amp;8+&amp;a5 XP"><span class="invslot-stacksize">9</span></span>"#;
        assert_eq!(to_text(slot), "Level IX: Rewards: +5 XP");
        let stars = r#"<span class="color-gold">✪</span><span class="x color-gray">✪✪</span>"#;
        assert_eq!(to_text(stars), "✪☆☆");
    }

    #[test]
    fn turns_html_into_text() {
        let html = "<style>x{}</style><h2><span>Drops</span></h2><table><tr><th>Item</th>\n<th>Chance</th></tr><tr><td><a href=\"/w/X\">Bone</a></td><td>5&#37; &amp; more</td></tr></table><!-- c -->";
        assert_eq!(
            to_text(html),
            "== Drops ==\nItem | Chance\nBone | 5% & more"
        );
    }
}
