//! HTML to compact plain text, for wiki and forum pages.

/// Plain text of an HTML fragment: headings as `== x ==`, table rows as `a | b`.
pub fn to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 4);
    let mut rest = html;
    let mut math = Math::default();
    let mut tables = Tables::default();
    // The title of the open link and where its text starts.
    let mut link: Option<(String, usize)> = None;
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
            if name == "a" {
                if !closes {
                    link = attribute(tag, "title").map(|title| (title, out.len()));
                } else if let Some((title, from)) = link.take() {
                    name_icon(&mut out, from, &title);
                }
            }
            tables.tag(&name, closes, &mut out);
            match name.as_str() {
                "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let marks = "=".repeat(usize::from(name.as_bytes()[1] - b'0'));
                    if closes {
                        out.push_str(&format!(" {marks}\n"));
                    } else {
                        out.push_str(&format!("\n{marks} "));
                    }
                }
                "tr" | "table" => out.push('\n'),
                // A table cell stays on its row's line.
                "p" | "div" | "ul" | "br" => out.push(if tables.in_cell() { ' ' } else { '\n' }),
                "li" if !closes => out.push_str(if tables.in_cell() { " * " } else { "\n* " }),
                _ => {}
            }
        }
        rest = &rest[end + closing.len()..];
    }
    push_text(&mut out, rest);
    let lines = out
        .lines()
        .map(|line| {
            let line: String = line.chars().filter(|c| !is_icon(*c)).collect();
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            let cells: Vec<&str> = line
                .split('|')
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .collect();
            // A row of empty cells alone carries nothing.
            if cells.iter().all(|c| *c == EMPTY_CELL) {
                String::new()
            } else {
                cells.join(" | ")
            }
        })
        .filter(|line| !line.is_empty())
        .collect();
    sort_levels(lines).join("\n")
}

/// Marks a table cell without text, so that the later cells keep their columns.
const EMPTY_CELL: &str = "-";

/// The open tables, innermost last: where the text of the open cell starts in each.
#[derive(Default)]
struct Tables {
    open: Vec<Option<usize>>,
}

impl Tables {
    fn tag(&mut self, name: &str, closes: bool, out: &mut String) {
        match name {
            "table" if !closes => self.open.push(None),
            "table" => {
                self.end_cell(out);
                self.open.pop();
            }
            "tr" => self.end_cell(out),
            "td" | "th" => {
                self.end_cell(out);
                if !closes {
                    out.push_str(" | ");
                    if let Some(cell) = self.open.last_mut() {
                        *cell = Some(out.len());
                    }
                }
            }
            _ => {}
        }
    }

    fn end_cell(&mut self, out: &mut String) {
        if let Some(from) = self.open.last_mut().and_then(Option::take)
            && out[from..].chars().all(|c| c.is_whitespace() || is_icon(c))
        {
            out.push_str(EMPTY_CELL);
        }
    }

    fn in_cell(&self) -> bool {
        self.open.last().is_some_and(Option::is_some)
    }
}

/// The game's icon glyphs live in the private use area and mean nothing as text.
fn is_icon(c: char) -> bool {
    ('\u{E000}'..='\u{F8FF}').contains(&c)
}

/// A link showing only an icon (a stat symbol) is replaced by the name it links to.
fn name_icon(out: &mut String, from: usize, title: &str) {
    let text = &out[from..];
    if text.chars().any(is_icon) && text.chars().all(|c| c.is_whitespace() || is_icon(c)) {
        out.truncate(from);
        out.push_str(title);
    }
}

/// Level rewards are drawn as a winding path over an inventory grid, so their tooltips come out of
/// order: puts each run of consecutive "<name> Level <roman>: ..." lines in level order.
fn sort_levels(mut lines: Vec<String>) -> Vec<String> {
    let mut start = 0;
    while start < lines.len() {
        let Some(name) = level_of(&lines[start]).map(|(name, _)| name.to_string()) else {
            start += 1;
            continue;
        };
        let length = lines[start..]
            .iter()
            .take_while(|line| level_of(line).is_some_and(|(other, _)| other == name))
            .count();
        lines[start..start + length]
            .sort_by_cached_key(|line| level_of(line).map(|(_, level)| level));
        start += length;
    }
    lines
}

/// `"Combat Level IX: ..."` -> `("Combat", 9)`.
fn level_of(line: &str) -> Option<(&str, u32)> {
    let (head, _) = line.split_once(':')?;
    let (name, numeral) = head.split_once(" Level ")?;
    Some((name, roman(numeral)?))
}

/// The value of a Roman numeral below 90.
fn roman(numeral: &str) -> Option<u32> {
    let mut total = 0;
    let mut previous = 0;
    for c in numeral.chars().rev() {
        let value = match c {
            'I' => 1,
            'V' => 5,
            'X' => 10,
            'L' => 50,
            _ => return None,
        };
        if value < previous {
            total = u32::checked_sub(total, value)?;
        } else {
            total += value;
            previous = value;
        }
    }
    (total > 0).then_some(total)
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
    fn keeps_table_cells_in_their_columns() {
        let table = "<table><tr><th>Floor</th><th>Combat</th><th>Catacombs</th></tr>\n<tr><th>I\n<p><img/></p>\n</th><td><span class=\"blankCell\"></span>\n</td><td>1\n</td></tr><tr><td></td></tr></table>";
        assert_eq!(to_text(table), "Floor | Combat | Catacombs\nI | - | 1");
        let stats = "<table><tr><td>+0.5 <a title=\"Crit Chance\"><span>&#xe02c;</span></a><p>+1 <a title=\"Den\">&#xe067; Den</a></p></td></tr></table>";
        assert_eq!(to_text(stats), "+0.5 Crit Chance +1 Den");
    }

    #[test]
    fn orders_level_tooltips() {
        let slot = |level: &str| {
            format!(
                "<span data-minetip-title=\"Combat Level {level}\" data-minetip-text=\"x\"></span>"
            )
        };
        let html: String = ["IX", "XVIII", "I", "XL"].map(slot).concat();
        assert_eq!(
            to_text(&html),
            "Combat Level I: x\nCombat Level IX: x\nCombat Level XVIII: x\nCombat Level XL: x"
        );
        assert_eq!(roman("IIIIIIIIIIIX"), None);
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
