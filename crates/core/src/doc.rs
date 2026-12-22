//! Lecture markup (`.hpl`). Plain text with a few marks:
//!
//! ```text
//! % comment
//! @header Лекция 1 | 07.09.26        header line: left | right
//! # Заголовок                         centered title
//! ## Подзаголовок                     left heading, underlined
//! ### Пункт                           left heading, not underlined
//! Обычный абзац, строки склеиваются. Формула в строке: $\sigma = \frac{1}{\rho}$,
//! __подчёркнутое слово__.
//! - пункт списка
//! $$ j = \sigma E $$ [box] (1.1)      display formula, optional box and number
//! ::: figure 45                       figure 45 mm high (see figure.rs)
//! ::: svg 60                          raw SVG up to 60 mm high (see svg.rs)
//! line 0 0 30 0 ->
//! :::
//! ---                                 new page
//! ```

#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Word(String),
    Underlined(String),
    Math(String),
}

#[derive(Debug, Clone)]
pub enum Block {
    Header { left: String, right: String },
    Title(String),
    Heading { text: String, underline: bool },
    Para { items: Vec<Inline>, indent: bool },
    Bullet { marker: String, items: Vec<Inline> },
    Display { tex: String, boxed: bool, label: Option<String> },
    Figure { height_mm: f64, body: Vec<String> },
    PageBreak,
    Skip(f64),
}

#[derive(Debug, Clone, Default)]
pub struct Document {
    pub blocks: Vec<Block>,
}

/// First body line of a figure whose body is raw SVG (`::: svg [max height]`).
pub const SVG_MARK: &str = "@svg";

/// Marks a word that sticks to the previous item (no space before it).
pub const GLUE: char = '\u{1}';

/// Punctuation right after a formula / underlined run ("$x$," or "__слово__.")
/// is attached to it instead of becoming a separate spaced word.
fn glue_tail(chars: &[char], i: &mut usize, out: &mut Vec<Inline>) {
    let mut t = String::new();
    while *i < chars.len() && !chars[*i].is_whitespace() && chars[*i] != '$' && !(chars[*i] == '_' && chars.get(*i + 1) == Some(&'_')) {
        t.push(chars[*i]);
        *i += 1;
    }
    if !t.is_empty() {
        out.push(Inline::Word(format!("{GLUE}{t}")));
    }
}

/// Split a paragraph into words, formulas and underlined runs.
pub fn parse_inline(s: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut word = String::new();
    let flush = |w: &mut String, out: &mut Vec<Inline>| {
        if !w.is_empty() {
            out.push(Inline::Word(std::mem::take(w)));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        if c == '$' {
            let mut j = i + 1;
            let mut m = String::new();
            while j < chars.len() && chars[j] != '$' {
                m.push(chars[j]);
                j += 1;
            }
            flush(&mut word, &mut out);
            out.push(Inline::Math(m));
            i = j + 1;
            glue_tail(&chars, &mut i, &mut out);
            continue;
        }
        if c == '_' && i + 1 < chars.len() && chars[i + 1] == '_' {
            let mut j = i + 2;
            let mut m = String::new();
            while j + 1 < chars.len() && !(chars[j] == '_' && chars[j + 1] == '_') {
                m.push(chars[j]);
                j += 1;
            }
            flush(&mut word, &mut out);
            for w in m.split_whitespace() {
                out.push(Inline::Underlined(w.to_string()));
            }
            i = j + 2;
            glue_tail(&chars, &mut i, &mut out);
            continue;
        }
        if c.is_whitespace() {
            flush(&mut word, &mut out);
        } else {
            word.push(c);
        }
        i += 1;
    }
    flush(&mut word, &mut out);
    out
}

pub fn parse(src: &str) -> Document {
    let mut blocks = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut lines = src.lines().peekable();
    fn end_para(para: &mut Vec<String>, blocks: &mut Vec<Block>) {
        if !para.is_empty() {
            let text = para.join(" ");
            let indent = !text.starts_with('>');
            let text = text.trim_start_matches('>').trim().to_string();
            blocks.push(Block::Para { items: parse_inline(&text), indent });
            para.clear();
        }
    }
    while let Some(raw) = lines.next() {
        let line = raw.trim();
        if line.starts_with('%') {
            continue;
        }
        if line.is_empty() {
            end_para(&mut para, &mut blocks);
            continue;
        }
        if let Some(rest) = line.strip_prefix("@header") {
            end_para(&mut para, &mut blocks);
            let mut it = rest.splitn(2, '|');
            let left = it.next().unwrap_or("").trim().to_string();
            let right = it.next().unwrap_or("").trim().to_string();
            blocks.push(Block::Header { left, right });
        } else if let Some(rest) = line.strip_prefix("@skip") {
            end_para(&mut para, &mut blocks);
            blocks.push(Block::Skip(rest.trim().parse().unwrap_or(1.0)));
        } else if line == "---" {
            end_para(&mut para, &mut blocks);
            blocks.push(Block::PageBreak);
        } else if let Some(rest) = line.strip_prefix("### ") {
            end_para(&mut para, &mut blocks);
            blocks.push(Block::Heading { text: rest.trim().into(), underline: false });
        } else if let Some(rest) = line.strip_prefix("## ") {
            end_para(&mut para, &mut blocks);
            blocks.push(Block::Heading { text: rest.trim().into(), underline: true });
        } else if let Some(rest) = line.strip_prefix("# ") {
            end_para(&mut para, &mut blocks);
            blocks.push(Block::Title(rest.trim().into()));
        } else if let Some(rest) = line.strip_prefix("- ") {
            end_para(&mut para, &mut blocks);
            blocks.push(Block::Bullet { marker: "–".into(), items: parse_inline(rest) });
        } else if line.len() > 2 && line.chars().next().unwrap().is_ascii_digit() && (line.contains(") ") && line.find(") ").unwrap() < 4) {
            end_para(&mut para, &mut blocks);
            let k = line.find(") ").unwrap();
            blocks.push(Block::Bullet { marker: line[..k + 1].to_string(), items: parse_inline(&line[k + 2..]) });
        } else if let Some(rest) = line.strip_prefix("$$") {
            end_para(&mut para, &mut blocks);
            let (tex, tail) = match rest.find("$$") {
                Some(k) => (rest[..k].trim().to_string(), rest[k + 2..].trim().to_string()),
                None => (rest.trim().to_string(), String::new()),
            };
            let boxed = tail.contains("[box]");
            let label = tail.find('(').map(|a| tail[a..].trim().to_string());
            blocks.push(Block::Display { tex, boxed, label });
        } else if let Some(rest) = line.strip_prefix(":::") {
            end_para(&mut para, &mut blocks);
            let mut args = rest.split_whitespace();
            let kind = args.next().unwrap_or("figure");
            let h: f64 = args.next().and_then(|x| x.parse().ok()).unwrap_or(if kind == "svg" { 70.0 } else { 40.0 });
            let mut body = Vec::new();
            if kind == "svg" {
                // raw SVG follows; converted to figure commands at layout time
                body.push(SVG_MARK.to_string());
            }
            for l in lines.by_ref() {
                if l.trim().starts_with(":::") {
                    break;
                }
                body.push(l.to_string());
            }
            blocks.push(Block::Figure { height_mm: h, body });
        } else {
            para.push(line.to_string());
        }
    }
    end_para(&mut para, &mut blocks);
    Document { blocks }
}

/// Plain-text export of a document (for the "text" output format).
pub fn to_plain_text(doc: &Document) -> String {
    let mut s = String::new();
    let inl = |items: &Vec<Inline>| {
        items
            .iter()
            .map(|i| match i {
                Inline::Word(w) | Inline::Underlined(w) => w.clone(),
                Inline::Math(m) => format!("${m}$"),
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    for b in &doc.blocks {
        match b {
            Block::Header { left, right } => s += &format!("{left}    {right}\n\n"),
            Block::Title(t) => s += &format!("{t}\n\n"),
            Block::Heading { text, .. } => s += &format!("{text}\n\n"),
            Block::Para { items, .. } => s += &format!("{}\n\n", inl(items)),
            Block::Bullet { marker, items } => s += &format!("{marker} {}\n", inl(items)),
            Block::Display { tex, label, .. } => s += &format!("    {tex}   {}\n\n", label.clone().unwrap_or_default()),
            Block::Figure { .. } => s += "[рисунок]\n\n",
            Block::PageBreak => s += "\n\u{c}\n",
            Block::Skip(_) => s += "\n",
        }
    }
    s
}
