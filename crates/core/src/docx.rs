//! Word (.docx) export, written by hand (a docx is a zip of XML parts):
//!
//! * `lecture_docx` — an editable typed document: Word heading styles,
//!   paragraphs, underlined words, lists, formulas as real Word equations
//!   (OMML, editable in Word's equation editor), drawings as pictures.
//! * `pages_docx` — the handwritten pages as full-page pictures, one per
//!   page, page size = notebook page, for printing on an ordinary printer.

use crate::doc::{Block, Document, Inline, GLUE};
use crate::font::HandFont;
use crate::layout::{Composer, Page, PageSpec, Side};
use crate::math::to_omml;
use crate::rng::Rng;
use crate::text::HandStyle;
use std::io::Write;

const EMU_PER_MM: f64 = 36000.0;
const TWIP_PER_MM: f64 = 56.6929;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

struct Pkg {
    images: Vec<Vec<u8>>,
}

impl Pkg {
    /// Inline picture run, `w`×`h` mm.
    fn picture(&mut self, png: Vec<u8>, w: f64, h: f64) -> String {
        self.images.push(png);
        let n = self.images.len();
        let (cx, cy) = ((w * EMU_PER_MM) as i64, (h * EMU_PER_MM) as i64);
        format!(
            r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{n}" name="Рисунок {n}"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="{n}" name="image{n}.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImg{n}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
        )
    }

    fn zip(self, body: &str, sect: &str) -> Result<Vec<u8>, String> {
        let mut rels = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#);
        for i in 1..=self.images.len() {
            rels += &format!(r#"<Relationship Id="rImg{i}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image{i}.png"/>"#);
        }
        rels += "</Relationships>";
        let document = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><w:body>{body}{sect}</w:body></w:document>"#
        );
        let parts: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".into(), CONTENT_TYPES.as_bytes().to_vec()),
            ("_rels/.rels".into(), ROOT_RELS.as_bytes().to_vec()),
            ("word/_rels/document.xml.rels".into(), rels.into_bytes()),
            ("word/document.xml".into(), document.into_bytes()),
            ("word/styles.xml".into(), STYLES.as_bytes().to_vec()),
        ];
        let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, data) in parts {
            zw.start_file(name, opt).map_err(|e| e.to_string())?;
            zw.write_all(&data).map_err(|e| e.to_string())?;
        }
        for (i, img) in self.images.iter().enumerate() {
            zw.start_file(format!("word/media/image{}.png", i + 1), stored).map_err(|e| e.to_string())?;
            zw.write_all(img).map_err(|e| e.to_string())?;
        }
        Ok(zw.finish().map_err(|e| e.to_string())?.into_inner())
    }
}

fn run(text: &str, underline: bool) -> String {
    let u = if underline { "<w:rPr><w:u w:val=\"single\"/></w:rPr>" } else { "" };
    format!("<w:r>{u}<w:t xml:space=\"preserve\">{}</w:t></w:r>", esc(text))
}

fn inlines(items: &[Inline]) -> String {
    let mut out = String::new();
    for (i, it) in items.iter().enumerate() {
        let glued = matches!(it, Inline::Word(w) if w.starts_with(GLUE));
        if i > 0 && !glued {
            out += &run(" ", false);
        }
        match it {
            Inline::Word(w) => out += &run(&w.trim_start_matches(GLUE).replace('~', "\u{a0}"), false),
            Inline::Underlined(w) => out += &run(&w.replace('~', "\u{a0}"), true),
            Inline::Math(m) => out += &format!("<m:oMath>{}</m:oMath>", to_omml(m, false)),
        }
    }
    out
}

fn para(style: Option<&str>, ppr_extra: &str, content: &str) -> String {
    let st = style.map(|s| format!("<w:pStyle w:val=\"{s}\"/>")).unwrap_or_default();
    format!("<w:p><w:pPr>{st}{ppr_extra}</w:pPr>{content}</w:p>")
}

/// Editable typed lecture. Drawings are rendered from the figure DSL with a
/// steady hand (little wobble) in dark ink.
pub fn lecture_docx(doc: &Document, font: &HandFont, style: &HandStyle, page: &PageSpec, seed: u64) -> Result<Vec<u8>, String> {
    let mut pkg = Pkg { images: Vec::new() };
    let mut body = String::new();
    // text block of A4 with 2 cm margins: 170 mm
    let tw = (170.0 * TWIP_PER_MM) as i64;
    let tabs = format!("<w:tabs><w:tab w:val=\"center\" w:pos=\"{}\"/><w:tab w:val=\"right\" w:pos=\"{tw}\"/></w:tabs>", tw / 2);
    let mut fig_style = style.clone();
    fig_style.mess = 0.15;
    fig_style.lazy = 0.0;
    fig_style.width = 1.0;
    let mut rng = Rng::new(seed);
    for b in &doc.blocks {
        match b {
            Block::Header { left, right } => {
                let c = format!("{}<w:r><w:tab/></w:r>{}", inlines(&crate::doc::parse_inline(left)), inlines(&crate::doc::parse_inline(right)));
                body += &para(Some("Header1"), &format!("<w:tabs><w:tab w:val=\"right\" w:pos=\"{tw}\"/></w:tabs>"), &c);
            }
            Block::Title(t) => body += &para(Some("Title"), "", &inlines(&crate::doc::parse_inline(t))),
            Block::Heading { text, underline } => {
                body += &para(Some(if *underline { "Heading1" } else { "Heading2" }), "", &inlines(&crate::doc::parse_inline(text)));
            }
            Block::Para { items, indent } => {
                let ind = if *indent { "<w:ind w:firstLine=\"567\"/>" } else { "" };
                body += &para(None, ind, &inlines(items));
            }
            Block::Bullet { marker, items } => {
                let m = if marker == "-" || marker == "–" { "–".to_string() } else { marker.clone() };
                body += &para(None, "<w:ind w:left=\"567\" w:hanging=\"340\"/>", &format!("{}<w:r><w:tab/></w:r>{}", run(&m, false), inlines(items)));
            }
            Block::Display { tex, boxed, label } => {
                let l = label.as_ref().map(|l| format!("<w:r><w:tab/></w:r>{}", run(l, false))).unwrap_or_default();
                body += &para(None, &tabs, &format!("<w:r><w:tab/></w:r><m:oMath>{}</m:oMath>{l}", to_omml(tex, *boxed)));
            }
            Block::Figure { body: fb, .. } => {
                let mut comp = Composer { font, style: fig_style.clone(), page: page.clone() };
                let (x0, x1) = page.text_x(Side::Front);
                let (fb, _) = crate::figure::expand_svg(fb, (x1 - x0).max(120.0), 120.0, fig_style.x_height_mm);
                let f = crate::figure::render_figure(&fb, &mut comp, &mut rng);
                if let Ok((png, w, h)) = crate::render::strokes_png(&f.strokes, 12.0, 1.0, (25, 25, 35)) {
                    // keep it inside the text block
                    let k = (170.0 / w).min(1.0);
                    let pic = pkg.picture(png, w * k, h * k);
                    body += &para(None, "<w:jc w:val=\"center\"/>", &pic);
                }
            }
            Block::PageBreak => body += "<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>",
            Block::Skip(_) => body += "<w:p/>",
        }
    }
    let sect = "<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1134\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1134\" w:header=\"567\" w:footer=\"567\" w:gutter=\"0\"/></w:sectPr>";
    pkg.zip(&body, sect)
}

/// The handwritten pages as pictures, one per page, page size = notebook
/// page, no margins — print and you get the notebook pages on paper.
pub fn pages_docx(pages: &[Page], spec: &PageSpec, grid: bool) -> Result<Vec<u8>, String> {
    let mut pkg = Pkg { images: Vec::new() };
    let mut body = String::new();
    for (i, pg) in pages.iter().enumerate() {
        let png = crate::render::page_png_bytes(pg, spec, 10.0, grid)?;
        let pic = pkg.picture(png, spec.width_mm, spec.height_mm);
        let brk = if i + 1 < pages.len() { "<w:r><w:br w:type=\"page\"/></w:r>" } else { "" };
        body += &format!("<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr>{pic}{brk}</w:p>");
    }
    let (w, h) = ((spec.width_mm * TWIP_PER_MM) as i64, (spec.height_mm * TWIP_PER_MM) as i64);
    let sect = format!("<w:sectPr><w:pgSz w:w=\"{w}\" w:h=\"{h}\"/><w:pgMar w:top=\"0\" w:right=\"0\" w:bottom=\"0\" w:left=\"0\" w:header=\"0\" w:footer=\"0\" w:gutter=\"0\"/></w:sectPr>");
    pkg.zip(&body, &sect)
}

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#;

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;

const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman" w:eastAsia="Times New Roman"/><w:sz w:val="28"/><w:szCs w:val="28"/><w:lang w:val="ru-RU"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="300" w:lineRule="auto"/><w:jc w:val="both"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:pPr><w:jc w:val="center"/><w:spacing w:before="120" w:after="120"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="120"/><w:jc w:val="left"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="30"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="200" w:after="100"/><w:jc w:val="left"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:i/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Header1"><w:name w:val="Lecture header"/><w:basedOn w:val="Normal"/><w:pPr><w:jc w:val="left"/></w:pPr><w:rPr><w:i/><w:color w:val="555555"/></w:rPr></w:style></w:styles>"#;
