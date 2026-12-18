use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Keyword,
    Literal,
    String,
    Comment,
    Number,
    Tag,
    Attr,
    Property,
}

impl Kind {
    pub fn class(self) -> Option<&'static str> {
        match self {
            Kind::Plain => None,
            Kind::Keyword => Some("tok-k"),
            Kind::Literal => Some("tok-l"),
            Kind::String => Some("tok-s"),
            Kind::Comment => Some("tok-c"),
            Kind::Number => Some("tok-n"),
            Kind::Tag => Some("tok-t"),
            Kind::Attr => Some("tok-a"),
            Kind::Property => Some("tok-p"),
        }
    }
}

pub struct Token<'a> {
    pub kind: Kind,
    pub text: &'a str,
}

struct Lang {
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    quotes: &'static [u8],
    triple_quotes: bool,
    keywords: bool,
    css: bool,
    markup: bool,
    key_before: Option<u8>,
}

const BASIC_QUOTES: &[u8] = b"'\"";
const TEMPLATE_QUOTES: &[u8] = b"'\"`";
const DOUBLE_QUOTE: &[u8] = b"\"";

const CODE: Lang = Lang {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: BASIC_QUOTES,
    triple_quotes: false,
    keywords: true,
    css: false,
    markup: false,
    key_before: None,
};
const JS: Lang = Lang {
    quotes: TEMPLATE_QUOTES,
    ..CODE
};
const RUST: Lang = Lang {
    quotes: DOUBLE_QUOTE,
    ..CODE
};
const PYTHON: Lang = Lang {
    line_comments: &["#"],
    block_comment: None,
    triple_quotes: true,
    ..CODE
};
const SHELL: Lang = Lang {
    line_comments: &["#"],
    block_comment: None,
    ..CODE
};
const CSS: Lang = Lang {
    line_comments: &[],
    css: true,
    keywords: false,
    ..CODE
};
const MARKUP: Lang = Lang {
    line_comments: &[],
    block_comment: Some(("<!--", "-->")),
    markup: true,
    keywords: false,
    ..CODE
};
const JSON: Lang = Lang {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: DOUBLE_QUOTE,
    keywords: false,
    key_before: Some(b':'),
    ..CODE
};
const TOML: Lang = Lang {
    line_comments: &["#"],
    block_comment: None,
    triple_quotes: true,
    keywords: false,
    key_before: Some(b'='),
    ..CODE
};
const YAML: Lang = Lang {
    line_comments: &["#"],
    block_comment: None,
    keywords: false,
    key_before: Some(b':'),
    ..CODE
};

fn detect(name: &str) -> Option<Lang> {
    let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => RUST,
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" => JS,
        "py" | "pyw" => PYTHON,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "cs" | "java" | "kt" | "kts" | "go"
        | "swift" | "dart" | "php" | "rb" | "scala" | "zig" => CODE,
        "sh" | "bash" | "zsh" | "fish" => SHELL,
        "css" | "scss" | "less" => CSS,
        "html" | "htm" | "xhtml" | "xml" | "svg" | "vue" | "svelte" => MARKUP,
        "json" | "jsonc" => JSON,
        "toml" => TOML,
        "yaml" | "yml" => YAML,
        _ => return None,
    })
}

#[derive(Default)]
struct State {
    block: Option<(&'static str, Kind)>,
    in_tag: bool,
    css_depth: u32,
}

pub fn lines<'a>(content: &'a str, name: &str) -> Option<Vec<Vec<Token<'a>>>> {
    let lang = detect(name)?;
    let mut state = State::default();
    Some(
        content
            .lines()
            .map(|line| {
                if lang.markup {
                    scan_markup(line, &mut state)
                } else {
                    scan_code(line, &lang, &mut state)
                }
            })
            .collect(),
    )
}

fn push<'a>(out: &mut Vec<Token<'a>>, kind: Kind, text: &'a str) {
    if !text.is_empty() {
        out.push(Token { kind, text });
    }
}

fn flush<'a>(out: &mut Vec<Token<'a>>, line: &'a str, start: usize, end: usize) {
    if start < end {
        push(out, Kind::Plain, &line[start..end]);
    }
}

fn find_at(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn next_non_space(bytes: &[u8], mut i: usize) -> Option<u8> {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    bytes.get(i).copied()
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn scan_line_comment<'a>(line: &'a str, bytes: &[u8], i: usize, lang: &Lang) -> Option<Token<'a>> {
    if lang
        .line_comments
        .iter()
        .any(|prefix| bytes[i..].starts_with(prefix.as_bytes()))
    {
        return Some(Token {
            kind: Kind::Comment,
            text: &line[i..],
        });
    }
    None
}

fn scan_code<'a>(line: &'a str, lang: &Lang, state: &mut State) -> Vec<Token<'a>> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut i = 0;
    let mut plain = 0;

    while i < len {
        if let Some((end, kind)) = state.block {
            if let Some(pos) = find_at(&bytes[i..], end.as_bytes()) {
                let stop = i + pos + end.len();
                push(&mut out, kind, &line[i..stop]);
                state.block = None;
                i = stop;
                plain = i;
            } else {
                push(&mut out, kind, &line[i..]);
                i = len;
                plain = len;
            }
            continue;
        }

        let b = bytes[i];

        if let Some((start, end)) = lang.block_comment
            && bytes[i..].starts_with(start.as_bytes())
        {
            flush(&mut out, line, plain, i);
            if let Some(pos) = find_at(&bytes[i + start.len()..], end.as_bytes()) {
                let stop = i + start.len() + pos + end.len();
                push(&mut out, Kind::Comment, &line[i..stop]);
                i = stop;
            } else {
                push(&mut out, Kind::Comment, &line[i..]);
                state.block = Some((end, Kind::Comment));
                i = len;
            }
            plain = i;
            continue;
        }

        if let Some(token) = scan_line_comment(line, bytes, i, lang) {
            flush(&mut out, line, plain, i);
            push(&mut out, token.kind, token.text);
            i = len;
            plain = len;
            continue;
        }

        if lang.triple_quotes {
            let delim = if bytes[i..].starts_with(b"\"\"\"") {
                "\"\"\""
            } else if bytes[i..].starts_with(b"'''") {
                "'''"
            } else {
                ""
            };
            if !delim.is_empty() {
                flush(&mut out, line, plain, i);
                if let Some(pos) = find_at(&bytes[i + 3..], delim.as_bytes()) {
                    let stop = i + 3 + pos + 3;
                    push(&mut out, Kind::String, &line[i..stop]);
                    i = stop;
                } else {
                    push(&mut out, Kind::String, &line[i..]);
                    state.block = Some((delim, Kind::String));
                    i = len;
                }
                plain = i;
                continue;
            }
        }

        if lang.quotes.contains(&b) {
            let quote = b;
            let mut j = i + 1;
            let mut closed = false;
            while j < len {
                if bytes[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if bytes[j] == quote {
                    j += 1;
                    closed = true;
                    break;
                }
                j += 1;
            }
            j = j.min(len);
            if !closed && quote == b'`' {
                flush(&mut out, line, plain, i);
                push(&mut out, Kind::String, &line[i..]);
                state.block = Some(("`", Kind::String));
                i = len;
                plain = len;
                continue;
            }
            if !closed {
                j = len;
            }
            flush(&mut out, line, plain, i);
            let key = next_non_space(bytes, j);
            let kind = if lang.key_before.is_some() && key == lang.key_before {
                Kind::Property
            } else {
                Kind::String
            };
            push(&mut out, kind, &line[i..j]);
            i = j;
            plain = i;
            continue;
        }

        if b.is_ascii_digit() {
            let mut j = i + 1;
            while j < len {
                let c = bytes[j];
                let exponent = (matches!(c, b'+' | b'-') && matches!(bytes[j - 1], b'e' | b'E'))
                    || (lang.css && c == b'%');
                if c.is_ascii_alphanumeric()
                    || c == b'_'
                    || (c == b'.' && j + 1 < len && bytes[j + 1].is_ascii_digit())
                    || exponent
                {
                    j += 1;
                } else {
                    break;
                }
            }
            flush(&mut out, line, plain, i);
            push(&mut out, Kind::Number, &line[i..j]);
            i = j;
            plain = i;
            continue;
        }

        if lang.css && b == b'@' && i + 1 < len && bytes[i + 1].is_ascii_alphabetic() {
            let mut j = i + 2;
            while j < len && (is_ident(bytes[j]) || bytes[j] == b'-') {
                j += 1;
            }
            flush(&mut out, line, plain, i);
            push(&mut out, Kind::Keyword, &line[i..j]);
            i = j;
            plain = i;
            continue;
        }

        let css_prop = lang.css
            && b == b'-'
            && i + 2 < len
            && bytes[i + 1] == b'-'
            && is_ident_start(bytes[i + 2]);
        if is_ident_start(b) || css_prop {
            let mut j = i + 1;
            while j < len && (is_ident(bytes[j]) || (lang.css && bytes[j] == b'-')) {
                j += 1;
            }
            let word = &line[i..j];
            let next = next_non_space(bytes, j);
            let kind = if lang.css {
                if state.css_depth > 0 && next == Some(b':') {
                    Some(Kind::Property)
                } else {
                    None
                }
            } else if lang.key_before.is_some() && next == lang.key_before {
                Some(Kind::Property)
            } else if is_literal(word) {
                Some(Kind::Literal)
            } else if lang.keywords && is_keyword(word) {
                Some(Kind::Keyword)
            } else {
                None
            };
            if let Some(kind) = kind {
                flush(&mut out, line, plain, i);
                push(&mut out, kind, word);
                plain = j;
            }
            i = j;
            continue;
        }

        if lang.css {
            if b == b'{' {
                state.css_depth += 1;
            } else if b == b'}' {
                state.css_depth = state.css_depth.saturating_sub(1);
            }
        }
        i += 1;
    }

    flush(&mut out, line, plain, len);
    out
}

fn scan_markup<'a>(line: &'a str, state: &mut State) -> Vec<Token<'a>> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut i = 0;
    let mut plain = 0;

    while i < len {
        if let Some((end, kind)) = state.block {
            if let Some(pos) = find_at(&bytes[i..], end.as_bytes()) {
                let stop = i + pos + end.len();
                push(&mut out, kind, &line[i..stop]);
                state.block = None;
                i = stop;
                plain = i;
            } else {
                push(&mut out, kind, &line[i..]);
                i = len;
                plain = len;
            }
            continue;
        }

        if bytes[i..].starts_with(b"<!--") {
            flush(&mut out, line, plain, i);
            if let Some(pos) = find_at(&bytes[i + 4..], b"-->") {
                let stop = i + 4 + pos + 3;
                push(&mut out, Kind::Comment, &line[i..stop]);
                i = stop;
            } else {
                push(&mut out, Kind::Comment, &line[i..]);
                state.block = Some(("-->", Kind::Comment));
                i = len;
            }
            plain = i;
            continue;
        }

        let b = bytes[i];
        if state.in_tag {
            if b == b'>' {
                state.in_tag = false;
                i += 1;
                continue;
            }
            if b == b'"' || b == b'\'' {
                let mut j = i + 1;
                while j < len && bytes[j] != b {
                    j += 1;
                }
                if j < len {
                    j += 1;
                }
                flush(&mut out, line, plain, i);
                push(&mut out, Kind::String, &line[i..j]);
                i = j;
                plain = i;
                continue;
            }
            if is_ident_start(b) || matches!(b, b':' | b'@' | b'#') {
                let mut j = i + 1;
                while j < len
                    && (is_ident(bytes[j]) || matches!(bytes[j], b'-' | b':' | b'.' | b'@' | b'#'))
                {
                    j += 1;
                }
                flush(&mut out, line, plain, i);
                push(&mut out, Kind::Attr, &line[i..j]);
                i = j;
                plain = i;
                continue;
            }
            i += 1;
            continue;
        }

        if b == b'<'
            && i + 1 < len
            && (bytes[i + 1].is_ascii_alphabetic() || matches!(bytes[i + 1], b'/' | b'!' | b'?'))
        {
            flush(&mut out, line, plain, i);
            let mut j = i + 1;
            if matches!(bytes[j], b'/' | b'!' | b'?') {
                j += 1;
            }
            push(&mut out, Kind::Plain, &line[i..j]);
            let name_start = j;
            while j < len && (is_ident(bytes[j]) || matches!(bytes[j], b'-' | b':' | b'.')) {
                j += 1;
            }
            if j > name_start {
                push(&mut out, Kind::Tag, &line[name_start..j]);
            }
            plain = j;
            i = j;
            state.in_tag = true;
            continue;
        }

        i += 1;
    }

    flush(&mut out, line, plain, len);
    out
}

fn is_literal(word: &str) -> bool {
    matches!(
        word,
        "true"
            | "false"
            | "null"
            | "nil"
            | "NULL"
            | "None"
            | "True"
            | "False"
            | "undefined"
            | "NaN"
            | "Infinity"
            | "self"
            | "Self"
            | "this"
            | "super"
            | "Some"
            | "Ok"
            | "Err"
    )
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "abstract"
            | "and"
            | "as"
            | "assert"
            | "async"
            | "auto"
            | "await"
            | "begin"
            | "bool"
            | "boolean"
            | "break"
            | "byte"
            | "case"
            | "catch"
            | "char"
            | "class"
            | "companion"
            | "const"
            | "continue"
            | "convenience"
            | "coproc"
            | "crate"
            | "data"
            | "debugger"
            | "declare"
            | "def"
            | "default"
            | "defer"
            | "del"
            | "delete"
            | "do"
            | "done"
            | "double"
            | "dyn"
            | "dynamic"
            | "elif"
            | "else"
            | "elsif"
            | "end"
            | "ensure"
            | "enum"
            | "esac"
            | "except"
            | "explicit"
            | "export"
            | "extends"
            | "extern"
            | "extension"
            | "fallthrough"
            | "final"
            | "finally"
            | "fi"
            | "float"
            | "fn"
            | "for"
            | "friend"
            | "from"
            | "func"
            | "function"
            | "fun"
            | "get"
            | "global"
            | "go"
            | "goto"
            | "guard"
            | "if"
            | "impl"
            | "implements"
            | "import"
            | "in"
            | "init"
            | "inline"
            | "instanceof"
            | "int"
            | "interface"
            | "internal"
            | "is"
            | "keyof"
            | "lambda"
            | "lateinit"
            | "lazy"
            | "let"
            | "long"
            | "loop"
            | "map"
            | "match"
            | "mod"
            | "module"
            | "move"
            | "mut"
            | "namespace"
            | "native"
            | "new"
            | "nonlocal"
            | "not"
            | "object"
            | "of"
            | "open"
            | "operator"
            | "or"
            | "override"
            | "package"
            | "pass"
            | "private"
            | "protected"
            | "protocol"
            | "pub"
            | "public"
            | "raise"
            | "range"
            | "readonly"
            | "ref"
            | "require"
            | "rescue"
            | "return"
            | "sealed"
            | "select"
            | "set"
            | "short"
            | "signed"
            | "sizeof"
            | "static"
            | "string"
            | "struct"
            | "suspend"
            | "switch"
            | "synchronized"
            | "template"
            | "then"
            | "throw"
            | "throws"
            | "trait"
            | "transient"
            | "try"
            | "type"
            | "typedef"
            | "typename"
            | "typeof"
            | "union"
            | "unsafe"
            | "unowned"
            | "unsigned"
            | "until"
            | "use"
            | "using"
            | "val"
            | "var"
            | "virtual"
            | "void"
            | "volatile"
            | "weak"
            | "when"
            | "where"
            | "while"
            | "with"
            | "yield"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &[Token<'_>]) -> String {
        line.iter().map(|token| token.text).collect()
    }

    #[test]
    fn highlights_and_preserves_text() {
        let src = "pub fn main() {\n    let msg = \"hi \\\"there\\\"\"; // note\n    /* a\n       b */ let n = 0xff + 1.5;\n}\n";
        let out = lines(src, "main.rs").unwrap();
        assert_eq!(out.len(), src.lines().count());
        for (line, tokens) in src.lines().zip(&out) {
            assert_eq!(text(tokens), line);
        }
        assert!(
            out[0]
                .iter()
                .any(|t| t.kind == Kind::Keyword && t.text == "pub")
        );
        assert!(
            out[1]
                .iter()
                .any(|t| t.kind == Kind::String && t.text == "\"hi \\\"there\\\"\"")
        );
        assert!(
            out[1]
                .iter()
                .any(|t| t.kind == Kind::Comment && t.text == "// note")
        );
        assert!(
            out[2]
                .iter()
                .any(|t| t.kind == Kind::Comment && t.text == "/* a")
        );
        assert!(
            out[3]
                .iter()
                .any(|t| t.kind == Kind::Comment && t.text.trim() == "b */")
        );
        assert!(
            out[3]
                .iter()
                .any(|t| t.kind == Kind::Number && t.text == "0xff")
        );
        assert!(
            out[3]
                .iter()
                .any(|t| t.kind == Kind::Number && t.text == "1.5")
        );
    }

    #[test]
    fn handles_markup_and_plain_files() {
        let out = lines("<!-- c --><a href=\"x\" disabled>hi</a>", "x.html").unwrap();
        assert_eq!(
            out[0].iter().map(|t| t.text).collect::<String>(),
            "<!-- c --><a href=\"x\" disabled>hi</a>"
        );
        assert!(
            out[0]
                .iter()
                .any(|t| t.kind == Kind::Comment && t.text == "<!-- c -->")
        );
        assert!(out[0].iter().any(|t| t.kind == Kind::Tag && t.text == "a"));
        assert!(
            out[0]
                .iter()
                .any(|t| t.kind == Kind::Attr && t.text == "href")
        );
        assert!(
            out[0]
                .iter()
                .any(|t| t.kind == Kind::String && t.text == "\"x\"")
        );
        assert!(lines("hello", "notes.txt").is_none());
    }

    #[test]
    fn highlights_css_properties_and_python_triple_strings() {
        let css = lines(".a {\n  color: #fff;\n  /* c */\n}", "x.css").unwrap();
        assert!(
            css[1]
                .iter()
                .any(|t| t.kind == Kind::Property && t.text == "color")
        );
        assert!(
            css[2]
                .iter()
                .any(|t| t.kind == Kind::Comment && t.text == "/* c */")
        );
        let py = lines("x = \"\"\"a\nb\"\"\"", "x.py").unwrap();
        assert!(
            py[0]
                .iter()
                .any(|t| t.kind == Kind::String && t.text == "\"\"\"a")
        );
        assert!(
            py[1]
                .iter()
                .any(|t| t.kind == Kind::String && t.text == "b\"\"\"")
        );
    }
}
