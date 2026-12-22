//! Import: whatever an AI agent (or a person) produced becomes lecture
//! markup (`.hpl`), which is then shown in the editor, laid out and plotted.
//!
//! * `.hpl` — native; `@svg file.svg [height]` lines pull drawings in.
//! * `.md` — Markdown with `$…$` / `$$…$$` (also `\(…\)`, `\[…\]`) formulas,
//!   `\tag{…}` numbers, `\boxed{…}`, lists, `**emphasis**` (underlined by
//!   pen), tables (drawn as a grid), images `![](scheme.svg)`, fenced
//!   ```` ```svg ```` / ```` ```figure 40 ```` blocks, `<!-- pagebreak -->`.
//! * `.docx` — paragraphs, Word heading styles, bold/underline, lists, page
//!   breaks, tables, Word equations (OMML → TeX), SVG pictures.
//! * `.txt` — paragraphs separated by blank lines.
//! * `.svg` — one drawing.
//!
//! Raster pictures (PNG/JPEG) cannot be drawn by a pen: they are skipped
//! with a note.

use std::path::Path;

pub struct Imported {
    pub hpl: String,
    /// things the user should know (skipped pictures, unknown elements…)
    pub notes: Vec<String>,
}

pub fn import_file(path: &Path) -> Result<Imported, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let base = path.parent().unwrap_or(Path::new("."));
    let mut notes = Vec::new();
    let hpl = match ext.as_str() {
        "docx" => {
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            docx_to_hpl(&bytes, &mut notes)?
        }
        "svg" => {
            let svg = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            svg_block(&svg, 120.0)
        }
        _ => {
            let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            match ext.as_str() {
                "md" | "markdown" => md_to_hpl(&text, base, &mut notes),
                "txt" | "text" => txt_to_hpl(&text),
                _ => expand_hpl(&text, base, &mut notes),
            }
        }
    };
    Ok(Imported { hpl, notes })
}

fn svg_block(svg: &str, max_h: f64) -> String {
    // drop the XML prolog/doctype: the block must start at <svg
    let start = svg.find("<svg").unwrap_or(0);
    format!("::: svg {max_h:.0}\n{}\n:::\n", svg[start..].trim())
}

fn load_svg(file: &str, base: &Path, max_h: f64, notes: &mut Vec<String>) -> Option<String> {
    let p = base.join(file);
    match std::fs::read_to_string(&p) {
        Ok(s) => Some(svg_block(&s, max_h)),
        Err(e) => {
            notes.push(format!("Не открылся рисунок {}: {e}", p.display()));
            None
        }
    }
}

/// `.hpl` with `@svg file [height]` lines resolved.
pub fn expand_hpl(text: &str, base: &Path, notes: &mut Vec<String>) -> String {
    let mut out = String::new();
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("@svg ") {
            let mut it = rest.split_whitespace();
            let file = it.next().unwrap_or("");
            let h = it.next().and_then(|x| x.parse().ok()).unwrap_or(70.0);
            if let Some(b) = load_svg(file, base, h, notes) {
                out += &b;
                continue;
            }
        }
        out += line;
        out.push('\n');
    }
    out
}

pub fn txt_to_hpl(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let t = line.trim_start();
        // characters that mean something in .hpl at the start of a line
        if t.starts_with('%') || t.starts_with(":::") || t.starts_with('#') || t.starts_with('@') || t == "---" {
            out.push(' ');
        }
        out += line;
        out.push('\n');
    }
    out
}

// ─────────────────────────────── Markdown ───────────────────────────────

fn md_inline(s: &str) -> String {
    let mut t = s.to_string();
    // \( \) → $ $
    t = t.replace("\\(", "$").replace("\\)", "$");
    // links [text](url) → text
    while let (Some(a), Some(m)) = (t.find('['), t.find("](")) {
        if m < a {
            break;
        }
        let Some(close) = t[m..].find(')') else { break };
        let text = t[a + 1..m].to_string();
        t.replace_range(a..m + close + 1, &text);
    }
    // **x** and __x__ → __x__ (pen underline); keep formulas untouched
    let mut out = String::new();
    let mut in_math = false;
    let ch: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < ch.len() {
        let c = ch[i];
        if c == '$' {
            in_math = !in_math;
            out.push(c);
            i += 1;
            continue;
        }
        if !in_math {
            if (c == '*' || c == '_') && ch.get(i + 1) == Some(&c) {
                out.push_str("__");
                i += 2;
                continue;
            }
            if c == '*' || c == '`' {
                i += 1;
                continue;
            }
            if c == '_' && (i == 0 || ch[i - 1] == ' ') {
                // _italic_ → plain
                i += 1;
                continue;
            }
            if c == '_' && ch.get(i + 1).map(|n| *n == ' ' || n.is_ascii_punctuation()).unwrap_or(true) && i > 0 && ch[i - 1] != '_' {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// `$$ … \tag{1.2} $$`, `\boxed{…}` → hpl display line.
fn display(tex: &str) -> String {
    let mut t = tex.trim().to_string();
    let mut label = String::new();
    if let Some(a) = t.find("\\tag{") {
        if let Some(b) = t[a..].find('}') {
            label = format!(" ({})", &t[a + 5..a + b]);
            t.replace_range(a..a + b + 1, "");
        }
    }
    let mut boxed = "";
    if let Some(inner) = t.trim().strip_prefix("\\boxed{").and_then(|r| r.strip_suffix('}')) {
        t = inner.to_string();
        boxed = " [box]";
    }
    for env in ["\\begin{aligned}", "\\end{aligned}", "\\begin{equation}", "\\end{equation}", "\\begin{equation*}", "\\end{equation*}", "&"] {
        t = t.replace(env, "");
    }
    t = t.replace("\\\\", " ");
    format!("$$ {} $${boxed}{label}\n", t.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn table_figure(rows: &[Vec<String>]) -> String {
    // drawn as a grid; column widths follow the longest cell
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if cols == 0 {
        return String::new();
    }
    let mut w = vec![4.0f64; cols];
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            // handwriting in drawings: ≈2.7 mm per letter at s=0.75
            w[i] = w[i].max(c.chars().filter(|ch| *ch != '$' && *ch != '_' && *ch != '{' && *ch != '}').count() as f64 * 2.7 + 5.0);
        }
    }
    let total: f64 = w.iter().sum();
    let k = if total > 118.0 { 118.0 / total } else { 1.0 };
    let w: Vec<f64> = w.iter().map(|x| x * k).collect();
    let total: f64 = w.iter().sum();
    let rh = 7.0;
    let h = rh * rows.len() as f64;
    let mut out = format!("::: figure {:.0}\n", h + 1.0);
    out += &format!("rect 0 0 {total:.1} {h:.1}\n");
    for i in 1..rows.len() {
        let y = h - rh * i as f64;
        out += &format!("line 0 {y:.1} {total:.1} {y:.1}\n");
    }
    let mut x = 0.0;
    for (i, cw) in w.iter().enumerate() {
        if i > 0 {
            out += &format!("line {x:.1} 0 {x:.1} {h:.1}\n");
        }
        for (j, r) in rows.iter().enumerate() {
            if let Some(c) = r.get(i) {
                if !c.trim().is_empty() {
                    let y = h - rh * (j as f64 + 1.0) + 2.0;
                    out += &format!("text {:.1} {y:.1} c s={:.2} {}\n", x + cw / 2.0, (0.75 * k).max(0.5), md_inline(c.trim()));
                }
            }
        }
        x += cw;
    }
    out + ":::\n"
}

pub fn md_to_hpl(text: &str, base: &Path, notes: &mut Vec<String>) -> String {
    let mut out = String::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    // YAML front matter: title → title line
    if lines.first().map(|l| l.trim()) == Some("---") {
        if let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---") {
            for l in &lines[1..=end] {
                if let Some(t) = l.trim().strip_prefix("title:") {
                    out += &format!("# {}\n\n", t.trim().trim_matches('"'));
                }
            }
            i = end + 2;
        }
    }
    while i < lines.len() {
        let raw = lines[i];
        let l = raw.trim();
        i += 1;
        if l.is_empty() {
            out.push('\n');
            continue;
        }
        // fenced blocks
        if let Some(info) = l.strip_prefix("```") {
            let info = info.trim().to_lowercase();
            let mut body = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                body.push(lines[i]);
                i += 1;
            }
            i += 1;
            let mut words = info.split_whitespace();
            match words.next().unwrap_or("") {
                "svg" => out += &svg_block(&body.join("\n"), words.next().and_then(|h| h.parse().ok()).unwrap_or(70.0)),
                "figure" => out += &format!("::: figure {}\n{}\n:::\n", words.next().unwrap_or("40"), body.join("\n")),
                "hpl" => out += &(body.join("\n") + "\n"),
                "math" | "latex" | "tex" => out += &display(&body.join(" ")),
                _ => {
                    for b in body {
                        out += &format!(">{}\n\n", txt_to_hpl(b).trim_end());
                    }
                }
            }
            continue;
        }
        // display math: $$ … $$ possibly over several lines, or \[ … \]
        if l.starts_with("$$") || l.starts_with("\\[") {
            let close = if l.starts_with("$$") { "$$" } else { "\\]" };
            let mut tex = l[2..].to_string();
            let tail_after;
            if let Some(e) = tex.find(close) {
                tail_after = tex[e + 2..].to_string();
                tex.truncate(e);
            } else {
                loop {
                    if i >= lines.len() {
                        tail_after = String::new();
                        break;
                    }
                    let nl = lines[i];
                    i += 1;
                    if let Some(e) = nl.find(close) {
                        tex += " ";
                        tex += &nl[..e];
                        tail_after = nl[e + 2..].to_string();
                        break;
                    }
                    tex += " ";
                    tex += nl;
                }
            }
            let mut d = display(&tex);
            // "(1.3)" written after the formula
            let t = tail_after.trim();
            if t.starts_with('(') && t.ends_with(')') && !d.contains(" (") {
                d = format!("{} {t}\n", d.trim_end());
            }
            out += &d;
            continue;
        }
        if l == "<!-- pagebreak -->" || l == "\\newpage" || l == "\\pagebreak" || l == "<div style=\"page-break-after: always\"></div>" {
            out += "---\n";
            continue;
        }
        if l.starts_with("<!--") {
            // comments, possibly multi-line
            let mut cur = l.to_string();
            while !cur.contains("-->") && i < lines.len() {
                cur = lines[i].to_string();
                i += 1;
            }
            continue;
        }
        if l == "---" || l == "***" || l == "___" {
            out += "@skip 1\n";
            continue;
        }
        // headings
        if l.starts_with('#') {
            let level = l.chars().take_while(|c| *c == '#').count();
            let t = md_inline(l[level..].trim());
            out += &match level {
                1 => format!("# {t}\n"),
                2 => format!("## {t}\n"),
                _ => format!("### {t}\n"),
            };
            continue;
        }
        // image
        if let Some(rest) = l.strip_prefix("![") {
            if let (Some(m), Some(e)) = (rest.find("]("), rest.rfind(')')) {
                let caption = rest[..m].trim().to_string();
                let target = rest[m + 2..e].split_whitespace().next().unwrap_or("").to_string();
                // {height=50} after the image
                let h = rest[e..].find("height=").and_then(|k| rest[e + k + 7..].trim_end_matches('}').split(|c: char| !c.is_ascii_digit() && c != '.').next().and_then(|x| x.parse().ok())).unwrap_or(70.0);
                if target.to_lowercase().ends_with(".svg") {
                    if let Some(b) = load_svg(&target, base, h, notes) {
                        out += &b;
                        if !caption.is_empty() {
                            out += &format!(">{}\n\n", md_inline(&caption));
                        }
                    }
                } else {
                    notes.push(format!("Картинка «{target}» пропущена: растровое изображение ручкой не нарисовать (нужен SVG)."));
                }
                continue;
            }
        }
        // table
        if l.starts_with('|') {
            let mut rows: Vec<Vec<String>> = Vec::new();
            let mut cur = Some(l);
            while let Some(row) = cur {
                let cells: Vec<String> = row.trim().trim_matches('|').split('|').map(|c| c.trim().to_string()).collect();
                let is_sep = cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' '));
                if !is_sep {
                    rows.push(cells);
                }
                cur = lines.get(i).map(|x| x.trim()).filter(|x| x.starts_with('|'));
                if cur.is_some() {
                    i += 1;
                }
            }
            out += &table_figure(&rows);
            continue;
        }
        // lists
        let lt = raw.trim_start();
        if let Some(t) = lt.strip_prefix("- ").or_else(|| lt.strip_prefix("* ")).or_else(|| lt.strip_prefix("+ ")) {
            out += &format!("- {}\n", md_inline(t));
            continue;
        }
        if let Some(dot) = lt.find(". ").or_else(|| lt.find(") ")) {
            if dot > 0 && dot <= 3 && lt[..dot].chars().all(|c| c.is_ascii_digit()) {
                out += &format!("{}) {}\n", &lt[..dot], md_inline(&lt[dot + 2..]));
                continue;
            }
        }
        // quote → paragraph without indent
        if let Some(q) = l.strip_prefix('>') {
            out += &format!(">{}\n", md_inline(q.trim()));
            continue;
        }
        // hpl directives pass through
        if l.starts_with('@') {
            out += l;
            out.push('\n');
            continue;
        }
        out += &md_inline(&txt_to_hpl(raw.trim_end()));
    }
    // the page header line goes first, whatever came before it
    let (head, rest): (Vec<&str>, Vec<&str>) = out.lines().partition(|l| l.starts_with("@header"));
    let mut fin = head.join("\n");
    if !fin.is_empty() {
        fin.push('\n');
    }
    fin + &rest.join("\n") + "\n"
}

// ─────────────────────────────── DOCX ───────────────────────────────

fn omml_to_tex(n: roxmltree::Node) -> String {
    let kids = |n: roxmltree::Node| n.children().filter(|c| c.is_element()).map(omml_to_tex).collect::<String>();
    let child = |n: roxmltree::Node, name: &str| n.children().find(|c| c.tag_name().name() == name).map(kids).unwrap_or_default();
    match n.tag_name().name() {
        "r" => n.descendants().filter(|d| d.tag_name().name() == "t").filter_map(|d| d.text()).collect::<String>(),
        "f" => format!("\\frac{{{}}}{{{}}}", child(n, "num"), child(n, "den")),
        "sSub" => format!("{{{}}}_{{{}}}", child(n, "e"), child(n, "sub")),
        "sSup" => format!("{{{}}}^{{{}}}", child(n, "e"), child(n, "sup")),
        "sSubSup" => format!("{{{}}}_{{{}}}^{{{}}}", child(n, "e"), child(n, "sub"), child(n, "sup")),
        "sPre" => format!("{{}}_{{{}}}^{{{}}}{{{}}}", child(n, "sub"), child(n, "sup"), child(n, "e")),
        "rad" => {
            let deg = child(n, "deg");
            if deg.trim().is_empty() {
                format!("\\sqrt{{{}}}", child(n, "e"))
            } else {
                format!("\\sqrt{{{}}}^{{1/{deg}}}", child(n, "e"))
            }
        }
        "d" => {
            let pr = n.children().find(|c| c.tag_name().name() == "dPr");
            let get = |name: &str, def: &str| {
                pr.and_then(|p| p.children().find(|c| c.tag_name().name() == name))
                    .and_then(|c| c.attributes().find(|a| a.name() == "val").map(|a| a.value().to_string()))
                    .unwrap_or_else(|| def.to_string())
            };
            let parts: Vec<String> = n.children().filter(|c| c.tag_name().name() == "e").map(kids).collect();
            format!("{}{}{}", get("begChr", "("), parts.join(&get("sepChr", ",")), get("endChr", ")"))
        }
        "nary" => {
            let ch = n
                .children()
                .find(|c| c.tag_name().name() == "naryPr")
                .and_then(|p| p.children().find(|c| c.tag_name().name() == "chr"))
                .and_then(|c| c.attributes().find(|a| a.name() == "val").map(|a| a.value().to_string()))
                .unwrap_or_else(|| "∫".into());
            format!("{{{ch}}}_{{{}}}^{{{}}}{}", child(n, "sub"), child(n, "sup"), child(n, "e"))
        }
        "func" => format!("\\text{{{}}}\\,{}", child(n, "fName"), child(n, "e")),
        "bar" => format!("\\overline{{{}}}", child(n, "e")),
        "acc" | "groupChr" | "box" | "borderBox" | "phant" => child(n, "e"),
        "limLow" => format!("{{{}}}_{{{}}}", child(n, "e"), child(n, "lim")),
        "limUpp" => format!("{{{}}}^{{{}}}", child(n, "e"), child(n, "lim")),
        "eqArr" => n.children().filter(|c| c.tag_name().name() == "e").map(kids).collect::<Vec<_>>().join(",\\quad "),
        "rPr" | "fPr" | "sSubPr" | "sSupPr" | "radPr" | "dPr" | "naryPr" | "funcPr" | "ctrlPr" | "oMathParaPr" | "barPr" | "accPr" | "eqArrPr" => String::new(),
        _ => kids(n),
    }
}

fn is_boxed(n: roxmltree::Node) -> bool {
    n.descendants().any(|d| d.tag_name().name() == "borderBox")
}

pub fn docx_to_hpl(bytes: &[u8], notes: &mut Vec<String>) -> Result<String, String> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("не docx: {e}"))?;
    let mut read = |name: &str| -> Option<Vec<u8>> {
        let mut f = zip.by_name(name).ok()?;
        let mut v = Vec::new();
        f.read_to_end(&mut v).ok()?;
        Some(v)
    };
    let doc_xml = String::from_utf8(read("word/document.xml").ok_or("нет word/document.xml")?).map_err(|e| e.to_string())?;
    let rels_xml = read("word/_rels/document.xml.rels").and_then(|v| String::from_utf8(v).ok()).unwrap_or_default();
    let styles_xml = read("word/styles.xml").and_then(|v| String::from_utf8(v).ok()).unwrap_or_default();
    // relationship id → target
    let mut rels = std::collections::HashMap::new();
    if let Ok(r) = roxmltree::Document::parse(&rels_xml) {
        for n in r.descendants().filter(|n| n.tag_name().name() == "Relationship") {
            if let (Some(id), Some(t)) = (n.attribute("Id"), n.attribute("Target")) {
                rels.insert(id.to_string(), t.trim_start_matches('/').trim_start_matches("word/").to_string());
            }
        }
    }
    // style id → name (localised Word puts "Заголовок 1" etc.)
    let mut style_names = std::collections::HashMap::new();
    if let Ok(s) = roxmltree::Document::parse(&styles_xml) {
        for st in s.descendants().filter(|n| n.tag_name().name() == "style") {
            let id = st.attributes().find(|a| a.name() == "styleId").map(|a| a.value().to_string());
            let name = st.children().find(|c| c.tag_name().name() == "name").and_then(|c| c.attributes().find(|a| a.name() == "val").map(|a| a.value().to_lowercase()));
            if let (Some(id), Some(name)) = (id, name) {
                style_names.insert(id, name);
            }
        }
    }
    let x = roxmltree::Document::parse(&doc_xml).map_err(|e| e.to_string())?;
    let body = x.descendants().find(|n| n.tag_name().name() == "body").ok_or("пустой документ")?;
    let mut out = String::new();
    let mut svgs: Vec<String> = Vec::new();
    let mut paragraph = |p: roxmltree::Node, out: &mut String, notes: &mut Vec<String>, svgs: &mut Vec<String>| {
        let ppr = p.children().find(|c| c.tag_name().name() == "pPr");
        let style = ppr
            .and_then(|pp| pp.children().find(|c| c.tag_name().name() == "pStyle"))
            .and_then(|s| s.attributes().find(|a| a.name() == "val").map(|a| a.value().to_string()))
            .unwrap_or_default();
        let sname = style_names.get(&style).cloned().unwrap_or_else(|| style.to_lowercase());
        let list = ppr.map(|pp| pp.children().any(|c| c.tag_name().name() == "numPr")).unwrap_or(false);
        let mut text = String::new();
        let mut maths = 0;
        let mut boxed_inline = false;
        let mut display_math: Option<(String, bool)> = None;
        let mut page_break = false;
        for n in p.descendants() {
            match n.tag_name().name() {
                "oMathPara" => {
                    let tex = n.children().filter(|c| c.tag_name().name() == "oMath").map(omml_to_tex).collect::<Vec<_>>().join(",\\quad ");
                    display_math = Some((tex, is_boxed(n)));
                }
                "oMath" if !n.ancestors().skip(1).any(|a| a.tag_name().name() == "oMathPara" || a.tag_name().name() == "oMath") => {
                    maths += 1;
                    boxed_inline |= is_boxed(n);
                    text += &format!("${}$", omml_to_tex(n));
                }
                "t" if !n.ancestors().any(|a| a.tag_name().name() == "oMath") => {
                    let r = n.parent().unwrap();
                    let rpr = r.children().find(|c| c.tag_name().name() == "rPr");
                    let has = |name: &str| {
                        rpr.and_then(|rp| rp.children().find(|c| c.tag_name().name() == name))
                            .map(|c| c.attributes().find(|a| a.name() == "val").map(|a| a.value() != "0" && a.value() != "false" && a.value() != "none").unwrap_or(true))
                            .unwrap_or(false)
                    };
                    let t = n.text().unwrap_or("");
                    if (has("u") || has("b")) && !t.trim().is_empty() {
                        let lead = if t.starts_with(' ') { " " } else { "" };
                        let trail = if t.ends_with(' ') { " " } else { "" };
                        text += &format!("{lead}__{}__{trail}", t.trim());
                    } else {
                        text += t;
                    }
                }
                "tab" if n.parent().map(|p| p.tag_name().name() == "r").unwrap_or(false) => text.push(' '),
                "br" => {
                    if n.attributes().any(|a| a.name() == "type" && a.value() == "page") {
                        page_break = true;
                    } else {
                        text.push(' ');
                    }
                }
                "svgBlip" => {
                    if let Some(id) = n.attributes().find(|a| a.name() == "embed").map(|a| a.value().to_string()) {
                        if let Some(t) = rels.get(&id) {
                            svgs.push(format!("word/{t}"));
                            text += &format!("\u{2}{}\u{2}", svgs.len() - 1);
                        }
                    }
                }
                "blip" => {
                    // a picture without an SVG version
                    let has_svg = n.descendants().any(|d| d.tag_name().name() == "svgBlip");
                    if !has_svg {
                        notes.push("Растровая картинка в docx пропущена: ручкой не нарисовать (вставьте её как SVG).".into());
                    }
                }
                _ => {}
            }
        }
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ").replace("__ __", " ");
        if let Some((tex, boxed)) = display_math {
            let label = text.trim().to_string();
            let label = if label.starts_with('(') && label.ends_with(')') { format!(" {label}") } else { String::new() };
            *out += &format!("$$ {tex} $${}{label}\n", if boxed { " [box]" } else { "" });
        } else if maths == 1 && text.starts_with('$') && {
            // a paragraph that is only a formula (maybe with "(1.2)") is a display
            let rest = text[1..].split_once('$').map(|(_, r)| r.trim().to_string()).unwrap_or_default();
            rest.is_empty() || (rest.starts_with('(') && rest.ends_with(')'))
        } {
            let (f, rest) = text[1..].split_once('$').unwrap();
            let rest = rest.trim();
            *out += &format!("$$ {f} $${} {rest}\n", if boxed_inline { " [box]" } else { "" });
        } else if !text.trim().is_empty() {
            let clean = text.replace("____", "");
            let line = if sname == "title" || sname.contains("заголовок") && sname.contains("назв") {
                format!("# {clean}")
            } else if sname.starts_with("heading 1") || sname.starts_with("заголовок 1") || sname == "heading1" {
                format!("## {clean}")
            } else if sname.starts_with("heading") || sname.starts_with("заголовок") {
                format!("### {clean}")
            } else if list || sname.contains("list") || sname.contains("спис") {
                format!("- {clean}")
            } else {
                txt_to_hpl(&clean).trim_end().to_string()
            };
            *out += &line;
            out.push_str("\n\n");
        }
        if page_break {
            *out += "---\n";
        }
    };
    for b in body.children().filter(|c| c.is_element()) {
        match b.tag_name().name() {
            "p" => paragraph(b, &mut out, notes, &mut svgs),
            "tbl" => {
                let mut rows = Vec::new();
                for tr in b.children().filter(|c| c.tag_name().name() == "tr") {
                    let cells: Vec<String> = tr
                        .children()
                        .filter(|c| c.tag_name().name() == "tc")
                        .map(|tc| {
                            tc.descendants()
                                .filter_map(|d| match d.tag_name().name() {
                                    "t" if !d.ancestors().any(|a| a.tag_name().name() == "oMath") => d.text().map(|s| s.to_string()),
                                    "oMath" => Some(format!("${}$", omml_to_tex(d))),
                                    _ => None,
                                })
                                .collect::<String>()
                        })
                        .collect();
                    rows.push(cells);
                }
                out += &table_figure(&rows);
            }
            "sdt" => {
                for p in b.descendants().filter(|d| d.tag_name().name() == "p") {
                    paragraph(p, &mut out, notes, &mut svgs);
                }
            }
            _ => {}
        }
    }
    // pictures that had an SVG version: put the drawing where it was
    let mut result = String::new();
    for line in out.lines() {
        if let Some(a) = line.find('\u{2}') {
            let b = line[a + 1..].find('\u{2}').map(|b| a + 1 + b).unwrap_or(line.len());
            let idx: usize = line[a + 1..b].parse().unwrap_or(usize::MAX);
            let before = line[..a].trim();
            if !before.is_empty() {
                result += before;
                result += "\n\n";
            }
            if let Some(svg) = svgs.get(idx).and_then(|name| read(name)).and_then(|v| String::from_utf8(v).ok()) {
                result += &svg_block(&svg, 70.0);
            }
            let after = line.get(b + 1..).unwrap_or("").trim();
            if !after.is_empty() {
                result += after;
                result.push('\n');
            }
            continue;
        }
        result += line;
        result.push('\n');
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown() {
        let md = "---\ntitle: \"Лекция 2\"\n---\n# Диоды\n\nТекст с **важным** словом и $U = IR$.\n\n$$\n\\boxed{I = I_0 (e^{U/\\varphi_T} - 1)} \\tag{2.1}\n$$\n\n- первый\n2. второй\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![схема](nope.png)\n<!-- pagebreak -->\nКонец";
        let mut notes = Vec::new();
        let h = md_to_hpl(md, Path::new("."), &mut notes);
        assert!(h.contains("# Лекция 2"));
        assert!(h.contains("__важным__"));
        assert!(h.contains("$U = IR$"));
        assert!(h.contains("$$ I = I_0 (e^{U/\\varphi_T} - 1) $$ [box] (2.1)"), "{h}");
        assert!(h.contains("- первый") && h.contains("2) второй"));
        assert!(h.contains("::: figure") && h.contains("text"));
        assert!(h.contains("---\n"));
        assert_eq!(notes.len(), 1);
        // and it lays out
        let d = crate::doc::parse(&h);
        assert!(d.blocks.len() >= 8);
    }

    #[test]
    fn our_docx_round_trip() {
        let src = "# Заголовок\n## Раздел\nАбзац с __подчёркнутым__ словом и $\\frac{a}{b}$.\n$$ \\rho = \\frac{1}{\\sigma_n} $$ [box] (1.3)\n";
        let d = crate::doc::parse(src);
        let font = crate::font::builtin();
        let bytes = crate::docx::lecture_docx(&d, &font, &Default::default(), &Default::default(), 1).unwrap();
        let mut notes = Vec::new();
        let h = docx_to_hpl(&bytes, &mut notes).unwrap();
        assert!(h.contains("# Заголовок"), "{h}");
        assert!(h.contains("## Раздел"), "{h}");
        assert!(h.contains("__подчёркнутым__"), "{h}");
        assert!(h.contains("\\frac{a}{b}"), "{h}");
        assert!(h.contains("[box]") && h.contains("(1.3)"), "{h}");
    }
}
