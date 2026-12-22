//! Preview / image export of notebook pages (SVG and PNG).

use crate::layout::{Page, PageSpec, Side};
use std::fmt::Write;

pub const INK: (u8, u8, u8) = (28, 48, 150); // blue ballpoint

pub fn page_svg(page: &Page, spec: &PageSpec, grid: bool) -> String {
    let (w, h) = (spec.width_mm, spec.height_mm);
    let mut s = String::new();
    let _ = write!(
        s,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}mm" height="{h}mm" viewBox="0 0 {w} {h}"><rect width="{w}" height="{h}" fill="#fbfbf8"/>"##
    );
    if grid {
        s.push_str(r##"<g stroke="#9fb7d9" stroke-width="0.12">"##);
        let c = spec.cell_mm;
        let mut x = 2.0;
        while x < w {
            let _ = write!(s, r##"<line x1="{x:.2}" y1="0" x2="{x:.2}" y2="{h}"/>"##);
            x += c;
        }
        let mut y = 0.0;
        while y < h {
            let _ = write!(s, r##"<line x1="0" y1="{y:.2}" x2="{w}" y2="{y:.2}"/>"##);
            y += c;
        }
        s.push_str("</g>");
        if !spec.loose_sheets {
            let hx = if page.side == Side::Front { 5.0 } else { w - 5.0 };
            s.push_str(r##"<g fill="#d8d8d0">"##);
            let mut y = 6.0;
            while y < h - 4.0 {
                let _ = write!(s, r##"<circle cx="{hx}" cy="{y:.1}" r="1.6"/>"##);
                y += 8.5;
            }
            s.push_str("</g>");
        }
    }
    let (r, g, b) = INK;
    let _ = write!(s, r##"<g fill="none" stroke="rgb({r},{g},{b})" stroke-width="0.32" stroke-linecap="round" stroke-linejoin="round">"##);
    for st in &page.strokes {
        if st.len() < 2 {
            continue;
        }
        s.push_str("<polyline points=\"");
        for q in st {
            let _ = write!(s, "{:.2},{:.2} ", q.x, q.y);
        }
        s.push_str("\"/>");
    }
    s.push_str("</g></svg>");
    s
}

/// Rasterize a page to RGBA (premultiplied) with `px_per_mm` resolution.
pub fn page_rgba(page: &Page, spec: &PageSpec, px_per_mm: f32, grid: bool) -> (u32, u32, Vec<u8>) {
    use tiny_skia::*;
    let w = (spec.width_mm as f32 * px_per_mm).round() as u32;
    let h = (spec.height_mm as f32 * px_per_mm).round() as u32;
    let mut pm = Pixmap::new(w.max(1), h.max(1)).unwrap();
    pm.fill(Color::from_rgba8(251, 251, 248, 255));
    let tr = Transform::from_scale(px_per_mm, px_per_mm);
    let mut paint = Paint::default();
    paint.anti_alias = true;
    if grid {
        paint.set_color_rgba8(159, 183, 217, 255);
        let stroke = Stroke { width: 0.12, ..Stroke::default() };
        let mut pb = PathBuilder::new();
        let c = spec.cell_mm as f32;
        let mut x = 2.0f32;
        while x < spec.width_mm as f32 {
            pb.move_to(x, 0.0);
            pb.line_to(x, spec.height_mm as f32);
            x += c;
        }
        let mut y = 0.0f32;
        while y < spec.height_mm as f32 {
            pb.move_to(0.0, y);
            pb.line_to(spec.width_mm as f32, y);
            y += c;
        }
        if let Some(path) = pb.finish() {
            pm.stroke_path(&path, &paint, &stroke, tr, None);
        }
        if !spec.loose_sheets {
            paint.set_color_rgba8(205, 205, 196, 255);
            let hx = if page.side == Side::Front { 5.0 } else { spec.width_mm as f32 - 5.0 };
            let mut y = 6.0f32;
            while y < spec.height_mm as f32 - 4.0 {
                if let Some(c) = PathBuilder::from_circle(hx, y, 1.6) {
                    pm.fill_path(&c, &paint, FillRule::Winding, tr, None);
                }
                y += 8.5;
            }
        }
    }
    let (r, g, b) = INK;
    paint.set_color_rgba8(r, g, b, 235);
    let stroke = Stroke { width: 0.32, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
    let mut pb = PathBuilder::new();
    for st in &page.strokes {
        if st.len() < 2 {
            continue;
        }
        pb.move_to(st[0].x as f32, st[0].y as f32);
        for q in &st[1..] {
            pb.line_to(q.x as f32, q.y as f32);
        }
    }
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &paint, &stroke, tr, None);
    }
    (w, h, pm.take())
}

pub fn page_png(page: &Page, spec: &PageSpec, px_per_mm: f32, path: &std::path::Path) -> Result<(), String> {
    let (w, h, data) = page_rgba(page, spec, px_per_mm, true);
    image::save_buffer(path, &data, w, h, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())
}

/// Strokes (mm, y up) as a PNG cropped to their extent plus `pad` mm.
/// Returns (png bytes, width mm, height mm).
pub fn strokes_png(strokes: &[crate::geom::Stroke], px_per_mm: f32, pad: f64, rgb: (u8, u8, u8)) -> Result<(Vec<u8>, f64, f64), String> {
    use tiny_skia::*;
    let b = crate::geom::BBox::of(strokes);
    if b.is_empty() {
        return Err("пустой рисунок".into());
    }
    let (x0, y1) = (b.min.x - pad, b.max.y + pad);
    let (wm, hm) = (b.max.x - b.min.x + 2.0 * pad, b.max.y - b.min.y + 2.0 * pad);
    let w = ((wm as f32) * px_per_mm).ceil().max(1.0) as u32;
    let h = ((hm as f32) * px_per_mm).ceil().max(1.0) as u32;
    let mut pm = Pixmap::new(w, h).ok_or("размер рисунка")?;
    pm.fill(Color::WHITE);
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.set_color_rgba8(rgb.0, rgb.1, rgb.2, 255);
    let stroke = Stroke { width: 0.3, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
    let mut pb = PathBuilder::new();
    for st in strokes {
        if st.len() < 2 {
            continue;
        }
        pb.move_to((st[0].x - x0) as f32, (y1 - st[0].y) as f32);
        for q in &st[1..] {
            pb.line_to((q.x - x0) as f32, (y1 - q.y) as f32);
        }
    }
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &paint, &stroke, Transform::from_scale(px_per_mm, px_per_mm), None);
    }
    Ok((pm.encode_png().map_err(|e| e.to_string())?, wm, hm))
}

/// A page as PNG bytes (for documents).
pub fn page_png_bytes(page: &Page, spec: &PageSpec, px_per_mm: f32, grid: bool) -> Result<Vec<u8>, String> {
    let (w, h, data) = page_rgba(page, spec, px_per_mm, grid);
    let pm = tiny_skia::Pixmap::from_vec(data, tiny_skia::IntSize::from_wh(w, h).ok_or("size")?).ok_or("pixmap")?;
    pm.encode_png().map_err(|e| e.to_string())
}
