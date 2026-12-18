use std::fmt::Write as _;

use percent_encoding::percent_decode_str;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::urls::{preview_url, raw_url};

pub fn is_markdown(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "md" | "markdown" | "mdown" | "mkd"
        )
    })
}

pub fn render(content: &str, rel: &str) -> String {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut renderer = Renderer {
        out: String::new(),
        rel,
        open: Vec::new(),
        image: None,
        table: None,
    };
    for event in Parser::new_ext(content, options) {
        renderer.event(event);
    }
    renderer.out
}

struct ImageState {
    alt: String,
    src: Option<String>,
    title: String,
}

struct TableState {
    aligns: Vec<Alignment>,
    in_head: bool,
    col: usize,
}

struct Renderer<'a> {
    out: String,
    rel: &'a str,
    open: Vec<Option<&'static str>>,
    image: Option<ImageState>,
    table: Option<TableState>,
}

impl Renderer<'_> {
    fn open_tag(&mut self, open: &'static str, close: &'static str) {
        self.out.push_str(open);
        self.open.push(Some(close));
    }

    fn event(&mut self, event: Event<'_>) {
        if let Some(image) = &mut self.image {
            match event {
                Event::End(TagEnd::Image) => {
                    let image = self.image.take().expect("inside image");
                    if let Some(src) = image.src {
                        self.out.push_str("<img src=\"");
                        escape_into(&src, &mut self.out);
                        self.out.push_str("\" alt=\"");
                        escape_into(&image.alt, &mut self.out);
                        self.out.push('"');
                        if !image.title.is_empty() {
                            self.out.push_str(" title=\"");
                            escape_into(&image.title, &mut self.out);
                            self.out.push('"');
                        }
                        self.out.push('>');
                    } else {
                        escape_into(&image.alt, &mut self.out);
                    }
                }
                Event::Text(text) | Event::Code(text) => image.alt.push_str(&text),
                Event::SoftBreak | Event::HardBreak => image.alt.push(' '),
                _ => {}
            }
            return;
        }

        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(end) => {
                if matches!(end, TagEnd::TableHead) {
                    if let Some(table) = &mut self.table {
                        table.in_head = false;
                    }
                } else if matches!(end, TagEnd::Table) {
                    self.table = None;
                }
                if let Some(close) = self.open.pop().flatten() {
                    self.out.push_str(close);
                }
                if matches!(end, TagEnd::TableHead) {
                    self.out.push_str("<tbody>");
                }
            }
            Event::Text(text) => escape_into(&text, &mut self.out),
            Event::Code(code) => {
                self.out.push_str("<code>");
                escape_into(&code, &mut self.out);
                self.out.push_str("</code>");
            }
            Event::InlineMath(math) | Event::DisplayMath(math) => escape_into(&math, &mut self.out),
            Event::Html(html) | Event::InlineHtml(html) => {
                sanitize_html(&html, self.rel, &mut self.out)
            }
            Event::SoftBreak => self.out.push('\n'),
            Event::HardBreak => self.out.push_str("<br>\n"),
            Event::Rule => self.out.push_str("<hr>\n"),
            Event::TaskListMarker(checked) => {
                self.out.push_str(if checked {
                    "<input type=\"checkbox\" disabled checked>"
                } else {
                    "<input type=\"checkbox\" disabled>"
                });
            }
            Event::FootnoteReference(label) => {
                self.out.push_str("[^");
                escape_into(&label, &mut self.out);
                self.out.push(']');
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => self.open_tag("<p>", "</p>"),
            Tag::Heading { level, .. } => match level {
                HeadingLevel::H1 => self.open_tag("<h1>", "</h1>"),
                HeadingLevel::H2 => self.open_tag("<h2>", "</h2>"),
                HeadingLevel::H3 => self.open_tag("<h3>", "</h3>"),
                HeadingLevel::H4 => self.open_tag("<h4>", "</h4>"),
                HeadingLevel::H5 => self.open_tag("<h5>", "</h5>"),
                HeadingLevel::H6 => self.open_tag("<h6>", "</h6>"),
            },
            Tag::BlockQuote(_) => self.open_tag("<blockquote>", "</blockquote>"),
            Tag::CodeBlock(kind) => {
                self.out.push_str("<pre><code");
                if let CodeBlockKind::Fenced(info) = kind
                    && let Some(language) = info.split_whitespace().next()
                {
                    self.out.push_str(" class=\"language-");
                    escape_into(language, &mut self.out);
                    self.out.push('"');
                }
                self.out.push('>');
                self.open.push(Some("</code></pre>"));
            }
            Tag::HtmlBlock => self.open.push(None),
            Tag::List(Some(1)) => self.open_tag("<ol>", "</ol>"),
            Tag::List(Some(start)) => {
                let _ = write!(self.out, "<ol start=\"{start}\">");
                self.open.push(Some("</ol>"));
            }
            Tag::List(None) => self.open_tag("<ul>", "</ul>"),
            Tag::Item => self.open_tag("<li>", "</li>"),
            Tag::Table(aligns) => {
                self.table = Some(TableState {
                    aligns,
                    in_head: false,
                    col: 0,
                });
                self.open_tag("<div class=\"md-table\"><table>", "</tbody></table></div>");
            }
            Tag::TableHead => {
                if let Some(table) = &mut self.table {
                    table.in_head = true;
                    table.col = 0;
                }
                self.open_tag("<thead><tr>", "</tr></thead>");
            }
            Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.col = 0;
                }
                self.open_tag("<tr>", "</tr>");
            }
            Tag::TableCell => {
                let (head, align) = if let Some(table) = &self.table {
                    (
                        table.in_head,
                        table
                            .aligns
                            .get(table.col)
                            .copied()
                            .unwrap_or(Alignment::None),
                    )
                } else {
                    (false, Alignment::None)
                };
                if let Some(table) = &mut self.table {
                    table.col += 1;
                }
                self.out.push_str(if head { "<th" } else { "<td" });
                match align {
                    Alignment::Left => self.out.push_str(" style=\"text-align:left\""),
                    Alignment::Center => self.out.push_str(" style=\"text-align:center\""),
                    Alignment::Right => self.out.push_str(" style=\"text-align:right\""),
                    Alignment::None => {}
                }
                self.out.push('>');
                self.open.push(Some(if head { "</th>" } else { "</td>" }));
            }
            Tag::Emphasis => self.open_tag("<em>", "</em>"),
            Tag::Strong => self.open_tag("<strong>", "</strong>"),
            Tag::Strikethrough => self.open_tag("<del>", "</del>"),
            Tag::Superscript => self.open_tag("<sup>", "</sup>"),
            Tag::Subscript => self.open_tag("<sub>", "</sub>"),
            Tag::Link {
                dest_url, title, ..
            } => {
                let href = resolve_url(&dest_url, self.rel, false);
                self.out.push_str("<a");
                if let Some(href) = href {
                    self.out.push_str(" href=\"");
                    escape_into(&href, &mut self.out);
                    self.out.push('"');
                    if is_external(&href) {
                        self.out
                            .push_str(" target=\"_blank\" rel=\"noopener noreferrer\"");
                    }
                }
                if !title.is_empty() {
                    self.out.push_str(" title=\"");
                    escape_into(&title, &mut self.out);
                    self.out.push('"');
                }
                self.out.push('>');
                self.open.push(Some("</a>"));
            }
            Tag::Image {
                dest_url, title, ..
            } => {
                self.image = Some(ImageState {
                    alt: String::new(),
                    src: resolve_url(&dest_url, self.rel, true),
                    title: title.into_string(),
                });
            }
            _ => self.open.push(None),
        }
    }
}

fn resolve_url(dest: &str, rel: &str, image: bool) -> Option<String> {
    let url = dest.trim();
    if url.is_empty() {
        return None;
    }
    let first_delim = url.find(['/', '?', '#']).unwrap_or(url.len());
    if let Some(colon) = url[..first_delim].find(':') {
        let scheme = url[..colon].to_ascii_lowercase();
        if !scheme.is_empty()
            && scheme.as_bytes()[0].is_ascii_alphabetic()
            && scheme
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
        {
            return match scheme.as_str() {
                "http" | "https" | "mailto" => Some(url.to_string()),
                _ => None,
            };
        }
    }
    if let Some(rest) = url.strip_prefix("//") {
        return Some(format!("https://{rest}"));
    }
    if url.starts_with('#') || url.starts_with('/') {
        return Some(url.to_string());
    }
    let (path, fragment) = match url.find('#') {
        Some(index) => (&url[..index], &url[index..]),
        None => (url, ""),
    };
    let path = path.split('?').next().unwrap_or(path);
    if path.is_empty() {
        return Some(url.to_string());
    }
    let decoded = percent_decode_str(path).decode_utf8_lossy();
    let mut parts: Vec<&str> = rel
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("")
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    for segment in decoded.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let target = parts.join("/");
    if image {
        Some(raw_url(&target))
    } else if target.is_empty() {
        Some("#".to_string())
    } else {
        let mut result = preview_url(&target);
        result.push_str(fragment);
        Some(result)
    }
}

fn is_external(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn sanitize_html(raw: &str, rel: &str, out: &mut String) {
    let mut i = 0;
    while i < raw.len() {
        let Some(lt) = raw[i..].find('<').map(|offset| i + offset) else {
            escape_into(&raw[i..], out);
            break;
        };
        if lt > i {
            escape_into(&raw[i..lt], out);
        }
        let bytes = raw.as_bytes();
        let mut j = lt + 1;
        let mut quote = 0u8;
        while j < bytes.len() {
            let byte = bytes[j];
            if quote != 0 {
                if byte == quote {
                    quote = 0;
                }
            } else if byte == b'"' || byte == b'\'' {
                quote = byte;
            } else if byte == b'>' {
                break;
            }
            j += 1;
        }
        if j >= bytes.len() {
            escape_into(&raw[lt..], out);
            break;
        }
        match sanitize_tag(&raw[lt + 1..j], rel) {
            Some(tag) => out.push_str(&tag),
            None => escape_into(&raw[lt..=j], out),
        }
        i = j + 1;
    }
}

fn sanitize_tag(inner: &str, rel: &str) -> Option<String> {
    let inner = inner.trim();
    if inner.is_empty() || inner.starts_with('!') || inner.starts_with('?') {
        return None;
    }
    let closing = inner.starts_with('/');
    let body = if closing {
        inner[1..].trim_start()
    } else {
        inner
    };
    let name_end = body
        .find(|ch: char| ch.is_ascii_whitespace() || ch == '/')
        .unwrap_or(body.len());
    let name = body[..name_end].to_ascii_lowercase();
    if name.is_empty() || !name.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        return None;
    }
    const ALLOWED: &[&str] = &[
        "a",
        "blockquote",
        "br",
        "center",
        "code",
        "details",
        "div",
        "em",
        "hr",
        "img",
        "kbd",
        "li",
        "ol",
        "p",
        "pre",
        "span",
        "strong",
        "sub",
        "summary",
        "sup",
        "ul",
    ];
    if !ALLOWED.contains(&name.as_str()) {
        return None;
    }
    if closing {
        if matches!(name.as_str(), "br" | "hr" | "img") {
            return None;
        }
        if name == "center" {
            return Some("</div>".to_string());
        }
        return Some(format!("</{name}>"));
    }
    if name == "center" {
        return Some("<div class=\"md-align-center\">".to_string());
    }
    if matches!(name.as_str(), "br" | "hr") {
        return Some(format!("<{name}>"));
    }
    let attrs = parse_attrs(&body[name_end..]);
    if name == "img" {
        let src = attr_value(&attrs, "src").and_then(|value| resolve_url(value, rel, true))?;
        let mut tag = String::from("<img src=\"");
        escape_into(&src, &mut tag);
        tag.push('"');
        if let Some(alt) = attr_value(&attrs, "alt") {
            tag.push_str(" alt=\"");
            escape_into(alt, &mut tag);
            tag.push('"');
        }
        if let Some(title) = attr_value(&attrs, "title") {
            tag.push_str(" title=\"");
            escape_into(title, &mut tag);
            tag.push('"');
        }
        for dim in ["width", "height"] {
            if let Some(value) = attr_value(&attrs, dim) {
                let value = value.trim();
                if !value.is_empty()
                    && value.len() <= 8
                    && value
                        .chars()
                        .all(|ch| ch.is_ascii_digit() || matches!(ch, '.' | '%'))
                {
                    let _ = write!(tag, " {dim}=\"");
                    escape_into(value, &mut tag);
                    tag.push('"');
                }
            }
        }
        tag.push('>');
        return Some(tag);
    }
    if name == "a" {
        let mut tag = String::from("<a");
        if let Some(href) =
            attr_value(&attrs, "href").and_then(|value| resolve_url(value, rel, false))
        {
            tag.push_str(" href=\"");
            escape_into(&href, &mut tag);
            tag.push('"');
            if is_external(&href) {
                tag.push_str(" target=\"_blank\" rel=\"noopener noreferrer\"");
            }
        }
        if let Some(title) = attr_value(&attrs, "title") {
            tag.push_str(" title=\"");
            escape_into(title, &mut tag);
            tag.push('"');
        }
        tag.push('>');
        return Some(tag);
    }
    if let Some(align) = attr_value(&attrs, "align") {
        let align = align.to_ascii_lowercase();
        if matches!(align.as_str(), "left" | "center" | "right") {
            return Some(format!("<{name} class=\"md-align-{align}\">"));
        }
    }
    Some(format!("<{name}>"))
}

fn parse_attrs(mut rest: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    loop {
        rest = rest.trim_start_matches(|ch: char| ch.is_ascii_whitespace() || ch == '/');
        if rest.is_empty() {
            break;
        }
        let key_end = rest
            .find(|ch: char| ch.is_ascii_whitespace() || ch == '=' || ch == '/')
            .unwrap_or(rest.len());
        if key_end == 0 {
            rest = &rest[1..];
            continue;
        }
        let key = rest[..key_end].to_ascii_lowercase();
        rest = rest[key_end..].trim_start();
        let mut value = String::new();
        if let Some(after) = rest.strip_prefix('=') {
            rest = after.trim_start();
            if let Some(quote) = rest.chars().next().filter(|ch| *ch == '"' || *ch == '\'') {
                let body = &rest[1..];
                if let Some(end) = body.find(quote) {
                    value = body[..end].to_string();
                    rest = &body[end + quote.len_utf8()..];
                } else {
                    value = body.to_string();
                    rest = "";
                }
            } else {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                value = rest[..end].to_string();
                rest = &rest[end..];
            }
        }
        attrs.push((key, decode_entities(&value)));
    }
    attrs
}

fn attr_value<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

fn decode_entities(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn escape_into(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_extensions_are_detected_case_insensitively() {
        assert!(is_markdown("README.md"));
        assert!(is_markdown("notes.MARKDOWN"));
        assert!(is_markdown("doc.mkd"));
        assert!(!is_markdown("main.rs"));
        assert!(!is_markdown("md"));
    }

    #[test]
    fn renders_common_markdown_and_resolves_relative_urls() {
        let html = render(
            "# Title\n\n**bold** and `code`\n\n- [x] done\n- item\n\n| A | B |\n| --- | :-: |\n| 1 | 2 |\n\n```rust\nfn main() {}\n```\n\n[guide](guide.md) ![shot](img/shot.png)\n",
            "docs/README.md",
        );
        assert!(html.contains("<h1>Title</h1>"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<code>code</code>"));
        assert!(html.contains("<input type=\"checkbox\" disabled checked>"));
        assert!(html.contains("<table>"));
        assert!(html.contains("<th>A</th>"));
        assert!(html.contains("style=\"text-align:center\""));
        assert!(html.contains("<pre><code class=\"language-rust\">"));
        assert!(html.contains("fn main() {}"));
        assert!(html.contains("href=\"/?preview=docs%2Fguide.md\""));
        assert!(html.contains("src=\"/raw?path=docs%2Fimg%2Fshot.png\""));
    }

    #[test]
    fn sanitizes_raw_html_and_unsafe_urls() {
        let html = render(
            "<div align=\"center\"><img src=\"docs/shot.png\" alt=\"A\" width=\"820\" onerror=\"x()\"></div>\n\n<script>alert(1)</script>\n\n[x](javascript:alert(1)) <a href=\"data:text/html,bad\">bad</a>\n",
            "README.md",
        );
        assert!(html.contains("<div class=\"md-align-center\"><img src=\"/raw?path=docs%2Fshot.png\" alt=\"A\" width=\"820\"></div>"));
        assert!(!html.contains("<script>"));
        assert!(!html.contains("onerror"));
        assert!(!html.contains("javascript:"));
        assert!(!html.contains("data:text/html"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("<a>bad</a>"));
    }
}
