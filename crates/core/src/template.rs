//! Handwriting template: print it (or draw it with the plotter), write every
//! letter in its cells, photograph or scan the sheets — `import_pages` turns
//! the photos into a single-line `HandFont`.

use crate::font::{GlyphDef, HandFont, StrokeDef, TEMPLATE_CHARS};
use crate::geom::{p, simplify, Stroke, P};
use std::collections::BTreeMap;
use std::fmt::Write;

pub const PAGE_W: f64 = 210.0;
pub const PAGE_H: f64 = 297.0;
const FID: f64 = 8.0;
/// Fiducial centres (mm): TL, TR, BL, BR.
pub const FIDS: [(f64, f64); 4] = [(14.0, 14.0), (196.0, 14.0), (14.0, 283.0), (196.0, 283.0)];
const GX0: f64 = 15.0;
const GY0: f64 = 30.0;
const CW: f64 = 20.0;
const CH: f64 = 17.5;
const COLS: usize = 9;
const ROWS: usize = 14;
/// Baseline offset from cell top, and guide heights (mm).
const BASE: f64 = 11.5;
const XH: f64 = 4.0;
const CAP: f64 = 7.0;
const DESC: f64 = 4.0;

#[derive(Clone, Debug)]
pub struct Cell {
    pub ch: char,
    pub page: usize,
    pub x: f64,
    pub y: f64,
}

pub fn cells(samples: usize) -> Vec<Cell> {
    let mut v = Vec::new();
    let per_page = COLS * ROWS;
    let mut k = 0;
    for ch in TEMPLATE_CHARS.chars() {
        for _ in 0..samples {
            let page = k / per_page;
            let i = k % per_page;
            v.push(Cell { ch, page, x: GX0 + (i % COLS) as f64 * CW, y: GY0 + (i / COLS) as f64 * CH });
            k += 1;
        }
    }
    v
}

pub fn page_count(samples: usize) -> usize {
    cells(samples).last().map(|c| c.page + 1).unwrap_or(1)
}

/// SVG of one template page (A4).
pub fn template_svg(samples: usize, page: usize) -> String {
    let mut s = String::new();
    let _ = write!(s, r##"<svg xmlns="http://www.w3.org/2000/svg" width="210mm" height="297mm" viewBox="0 0 210 297"><rect width="210" height="297" fill="white"/>"##);
    for (cx, cy) in FIDS {
        let _ = write!(s, r##"<rect x="{}" y="{}" width="{FID}" height="{FID}" fill="black"/>"##, cx - FID / 2.0, cy - FID / 2.0);
    }
    let _ = write!(
        s,
        r##"<text x="30" y="20" font-family="Helvetica" font-size="4.2" fill="#555">handplot — шаблон почерка, лист {} из {}. Пишите синей ручкой, как обычно, буква касается линий: нижняя — строка, средняя — высота строчных.</text>"##,
        page + 1,
        page_count(samples)
    );
    let _ = write!(s, r##"<text x="30" y="25.5" font-family="Helvetica" font-size="3.4" fill="#777">Не заходите на чёрные квадраты. Фото — сверху, лист целиком и ровно освещён.</text>"##);
    for c in cells(samples).into_iter().filter(|c| c.page == page) {
        let (x, y) = (c.x, c.y);
        let _ = write!(s, r##"<rect x="{x}" y="{y}" width="{CW}" height="{CH}" fill="none" stroke="#bfe6ff" stroke-width="0.2"/>"##);
        for (dy, w) in [(BASE, 0.35), (BASE - XH, 0.2), (BASE - CAP, 0.15), (BASE + DESC, 0.15)] {
            let _ = write!(s, r##"<line x1="{x}" y1="{0}" x2="{1}" y2="{0}" stroke="#8fd3ff" stroke-width="{w}"/>"##, y + dy, x + CW);
        }
        let label = match c.ch {
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '&' => "&amp;".to_string(),
            ch => ch.to_string(),
        };
        let _ = write!(s, r##"<text x="{}" y="{}" font-family="Helvetica" font-size="2.6" fill="#c8c8c8">{label}</text>"##, x + 0.8, y + 2.8);
    }
    s.push_str("</svg>");
    s
}

// ───────────────────────────── import ─────────────────────────────

struct Gray {
    w: usize,
    h: usize,
    v: Vec<f32>,
}

impl Gray {
    fn at(&self, x: f64, y: f64) -> f32 {
        if x < 0.0 || y < 0.0 || x >= (self.w - 1) as f64 || y >= (self.h - 1) as f64 {
            return 1.0;
        }
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (fx, fy) = ((x - x0 as f64) as f32, (y - y0 as f64) as f32);
        let i = y0 * self.w + x0;
        let a = self.v[i] * (1.0 - fx) + self.v[i + 1] * fx;
        let b = self.v[i + self.w] * (1.0 - fx) + self.v[i + self.w + 1] * fx;
        a * (1.0 - fy) + b * fy
    }
}

fn load_gray(path: &std::path::Path) -> Result<Gray, String> {
    let img = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?.to_rgb8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let v = img.pixels().map(|p| (0.30 * p[0] as f32 + 0.59 * p[1] as f32 + 0.11 * p[2] as f32) / 255.0).collect();
    Ok(Gray { w, h, v })
}

/// Find the four black fiducial squares; returns their centres in image px (TL, TR, BL, BR).
fn find_fiducials(g: &Gray) -> Result<[P; 4], String> {
    // work on a downscaled copy for speed
    let k = (g.w.max(g.h) / 1200).max(1);
    let (w, h) = (g.w / k, g.h / k);
    let mut dark = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            dark[y * w + x] = g.v[(y * k) * g.w + x * k] < 0.33;
        }
    }
    let mut seen = vec![false; w * h];
    let mut blobs: Vec<(P, f64)> = Vec::new(); // centre, size
    let mut stack = Vec::new();
    for start in 0..w * h {
        if !dark[start] || seen[start] {
            continue;
        }
        stack.push(start);
        seen[start] = true;
        let (mut n, mut sx, mut sy) = (0usize, 0f64, 0f64);
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            n += 1;
            sx += x as f64;
            sy += y as f64;
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
            let mut push = |j: usize| {
                if dark[j] && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 { push(i - 1); }
            if x + 1 < w { push(i + 1); }
            if y > 0 { push(i - w); }
            if y + 1 < h { push(i + w); }
        }
        let bw = (x1 - x0 + 1) as f64;
        let bh = (y1 - y0 + 1) as f64;
        let fill = n as f64 / (bw * bh);
        let aspect = bw / bh;
        if n > 30 && fill > 0.75 && (0.6..1.6).contains(&aspect) {
            blobs.push((p(sx / n as f64 * k as f64, sy / n as f64 * k as f64), bw.max(bh) * k as f64));
        }
    }
    if blobs.len() < 4 {
        return Err("Не нашёл 4 чёрных квадрата по углам листа. Сфотографируйте лист целиком, ровно и без тени.".into());
    }
    // the biggest similar-size blobs closest to each image corner
    let corners = [p(0.0, 0.0), p(g.w as f64, 0.0), p(0.0, g.h as f64), p(g.w as f64, g.h as f64)];
    let mut med: Vec<f64> = blobs.iter().map(|b| b.1).collect();
    med.sort_by(|a, b| b.partial_cmp(a).unwrap());
    let ref_size = med[3.min(med.len() - 1)];
    let cand: Vec<&(P, f64)> = blobs.iter().filter(|b| b.1 > ref_size * 0.5).collect();
    let mut out = [p(0.0, 0.0); 4];
    for (i, c) in corners.iter().enumerate() {
        out[i] = cand.iter().min_by(|a, b| a.0.dist(*c).partial_cmp(&b.0.dist(*c)).unwrap()).unwrap().0;
    }
    Ok(out)
}

/// Homography mapping src[i] → dst[i] (4 points). Returns 3x3 row-major.
fn homography(src: &[P; 4], dst: &[P; 4]) -> [f64; 9] {
    let mut a = [[0f64; 9]; 8];
    for i in 0..4 {
        let (x, y, u, v) = (src[i].x, src[i].y, dst[i].x, dst[i].y);
        a[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        a[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }
    // gaussian elimination
    for c in 0..8 {
        let piv = (c..8).max_by(|&i, &j| a[i][c].abs().partial_cmp(&a[j][c].abs()).unwrap()).unwrap();
        a.swap(c, piv);
        let d = a[c][c];
        if d.abs() < 1e-12 {
            continue;
        }
        for k in c..9 {
            a[c][k] /= d;
        }
        for r in 0..8 {
            if r != c {
                let f = a[r][c];
                for k in c..9 {
                    a[r][k] -= f * a[c][k];
                }
            }
        }
    }
    [a[0][8], a[1][8], a[2][8], a[3][8], a[4][8], a[5][8], a[6][8], a[7][8], 1.0]
}

fn hmap(h: &[f64; 9], q: P) -> P {
    let w = h[6] * q.x + h[7] * q.y + h[8];
    p((h[0] * q.x + h[1] * q.y + h[2]) / w, (h[3] * q.x + h[4] * q.y + h[5]) / w)
}

/// Zhang–Suen thinning on a binary image.
fn thin(img: &mut [bool], w: usize, h: usize) {
    let idx = |x: usize, y: usize| y * w + x;
    loop {
        let mut changed = false;
        for pass in 0..2 {
            let mut del = Vec::new();
            for y in 1..h - 1 {
                for x in 1..w - 1 {
                    if !img[idx(x, y)] {
                        continue;
                    }
                    let n = [
                        img[idx(x, y - 1)], img[idx(x + 1, y - 1)], img[idx(x + 1, y)], img[idx(x + 1, y + 1)],
                        img[idx(x, y + 1)], img[idx(x - 1, y + 1)], img[idx(x - 1, y)], img[idx(x - 1, y - 1)],
                    ];
                    let b = n.iter().filter(|v| **v).count();
                    if !(2..=6).contains(&b) {
                        continue;
                    }
                    let a = (0..8).filter(|&i| !n[i] && n[(i + 1) % 8]).count();
                    if a != 1 {
                        continue;
                    }
                    let ok = if pass == 0 {
                        !(n[0] && n[2] && n[4]) && !(n[2] && n[4] && n[6])
                    } else {
                        !(n[0] && n[2] && n[6]) && !(n[0] && n[4] && n[6])
                    };
                    if ok {
                        del.push(idx(x, y));
                    }
                }
            }
            if !del.is_empty() {
                changed = true;
            }
            for i in del {
                img[i] = false;
            }
        }
        if !changed {
            break;
        }
    }
}

/// Trace a 1-px skeleton into polylines (pixel coordinates).
fn trace(img: &[bool], w: usize, h: usize) -> Vec<Vec<(usize, usize)>> {
    let nb = |x: usize, y: usize| -> Vec<(usize, usize)> {
        let mut v = Vec::new();
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h && img[ny as usize * w + nx as usize] {
                    v.push((nx as usize, ny as usize));
                }
            }
        }
        v
    };
    let mut used = vec![false; w * h];
    let mut paths = Vec::new();
    let deg = |x: usize, y: usize| nb(x, y).len();
    let mut starts: Vec<(usize, usize)> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if img[y * w + x] && deg(x, y) == 1 {
                starts.push((x, y));
            }
        }
    }
    // then everything else (loops)
    for y in 0..h {
        for x in 0..w {
            if img[y * w + x] {
                starts.push((x, y));
            }
        }
    }
    for s in starts {
        if used[s.1 * w + s.0] {
            continue;
        }
        let mut path = vec![s];
        used[s.1 * w + s.0] = true;
        let mut cur = s;
        loop {
            let next = nb(cur.0, cur.1).into_iter().filter(|q| !used[q.1 * w + q.0]).min_by_key(|q| {
                // prefer 4-neighbours, then straight continuation
                let d4 = (q.0 as i32 - cur.0 as i32).abs() + (q.1 as i32 - cur.1 as i32).abs();
                d4
            });
            match next {
                Some(q) => {
                    used[q.1 * w + q.0] = true;
                    path.push(q);
                    cur = q;
                }
                None => break,
            }
        }
        if path.len() >= 4 {
            paths.push(path);
        }
    }
    paths
}

/// Join strokes whose ends nearly touch (skeleton breaks at junctions).
fn merge_close(mut strokes: Vec<Stroke>, tol: f64) -> Vec<Stroke> {
    let mut changed = true;
    while changed {
        changed = false;
        'outer: for i in 0..strokes.len() {
            for j in 0..strokes.len() {
                if i == j {
                    continue;
                }
                let a_end = *strokes[i].last().unwrap();
                let b_start = strokes[j][0];
                let b_end = *strokes[j].last().unwrap();
                if a_end.dist(b_start) < tol {
                    let b = strokes.remove(j);
                    let i = if j < i { i - 1 } else { i };
                    strokes[i].extend(b.into_iter().skip(1));
                    changed = true;
                    break 'outer;
                } else if a_end.dist(b_end) < tol {
                    let mut b = strokes.remove(j);
                    b.reverse();
                    let i = if j < i { i - 1 } else { i };
                    strokes[i].extend(b.into_iter().skip(1));
                    changed = true;
                    break 'outer;
                }
            }
        }
    }
    strokes
}

#[derive(Debug, Default)]
pub struct ImportReport {
    pub glyphs: usize,
    pub samples: usize,
    pub empty_cells: usize,
    pub slant_deg: f64,
    pub notes: Vec<String>,
}

/// Import filled template pages (photos/scans in page order) into a font.
pub fn import_pages(paths: &[std::path::PathBuf], samples: usize, name: &str) -> Result<(HandFont, ImportReport), String> {
    let res = 0.1; // mm per sample pixel
    let mut raw: Vec<(char, Vec<Stroke>)> = Vec::new();
    let mut rep = ImportReport::default();
    let all_cells = cells(samples);
    for (pi, path) in paths.iter().enumerate() {
        let g = load_gray(path)?;
        let f = find_fiducials(&g)?;
        let tpl = [p(FIDS[0].0, FIDS[0].1), p(FIDS[1].0, FIDS[1].1), p(FIDS[2].0, FIDS[2].1), p(FIDS[3].0, FIDS[3].1)];
        let h = homography(&tpl, &f);
        for c in all_cells.iter().filter(|c| c.page == pi) {
            // sample the cell (minus a small border) at 0.1 mm
            let m = 0.6;
            let (w, hh) = (((CW - 2.0 * m) / res) as usize, ((CH - 2.0 * m) / res) as usize);
            let mut vals = vec![0f32; w * hh];
            for y in 0..hh {
                for x in 0..w {
                    let q = hmap(&h, p(c.x + m + x as f64 * res, c.y + m + y as f64 * res));
                    vals[y * w + x] = g.at(q.x, q.y);
                }
            }
            let mut sorted = vals.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let paper = sorted[(sorted.len() as f64 * 0.8) as usize].max(0.2);
            let mut bin: Vec<bool> = vals.iter().map(|v| *v < paper * 0.58).collect();
            // ignore the printed hint in the top-left corner
            for y in 0..(3.2 / res) as usize {
                for x in 0..(3.4 / res) as usize {
                    if y < hh && x < w {
                        bin[y * w + x] = false;
                    }
                }
            }
            let ink = bin.iter().filter(|b| **b).count();
            if ink < 40 {
                rep.empty_cells += 1;
                continue;
            }
            thin(&mut bin, w, hh);
            let paths = trace(&bin, w, hh);
            let base_px = (BASE - m) / res;
            let strokes: Vec<Stroke> = paths
                .into_iter()
                .map(|pth| pth.into_iter().map(|(x, y)| p(x as f64 * res / XH, (base_px - y as f64) * res / XH)).collect::<Stroke>())
                .filter(|s: &Stroke| crate::geom::stroke_len(s) > 0.12)
                .collect();
            let strokes = merge_close(strokes, 0.06);
            let strokes: Vec<Stroke> = strokes.into_iter().map(|s| simplify(&s, 0.02)).filter(|s| s.len() >= 2).collect();
            if strokes.is_empty() {
                rep.empty_cells += 1;
                continue;
            }
            raw.push((c.ch, strokes));
        }
    }
    // estimate slant from near-vertical segments
    let (mut num, mut den) = (0.0, 0.0);
    for (_, ss) in &raw {
        for s in ss {
            for w2 in s.windows(2) {
                let d = w2[1].sub(w2[0]);
                if d.y.abs() > 1.8 * d.x.abs() && d.y.abs() > 0.02 {
                    let l = d.len();
                    num += d.x / d.y * l;
                    den += l;
                }
            }
        }
    }
    let k = if den > 0.0 { (num / den).clamp(-0.6, 0.6) } else { 0.0 };
    rep.slant_deg = k.atan().to_degrees();
    let mut glyphs: BTreeMap<String, Vec<GlyphDef>> = BTreeMap::new();
    for (ch, ss) in raw {
        // deslant, normalise x, orient strokes left→right / top→bottom
        let mut ss: Vec<Stroke> = ss.into_iter().map(|s| s.into_iter().map(|q| p(q.x - k * q.y, q.y)).collect()).collect();
        let minx = ss.iter().flatten().map(|q| q.x).fold(f64::INFINITY, f64::min);
        let maxx = ss.iter().flatten().map(|q| q.x).fold(f64::NEG_INFINITY, f64::max);
        for s in &mut ss {
            for q in s.iter_mut() {
                q.x -= minx;
            }
            let (a, b) = (s[0], *s.last().unwrap());
            let vertical = (b.y - a.y).abs() > (b.x - a.x).abs() * 2.0;
            if (vertical && a.y < b.y) || (!vertical && a.x > b.x) {
                s.reverse();
            }
        }
        ss.sort_by(|a, b| a[0].x.partial_cmp(&b[0].x).unwrap());
        let lower_cyr = ('а'..='я').contains(&ch) || ch == 'ё';
        let small = |s: &Stroke| crate::geom::stroke_len(s) < 0.35;
        let strokes = ss.into_iter().map(|s| StrokeDef { extra: small(&s), segs: vec![s] }).collect();
        let g = GlyphDef { adv: maxx - minx + 0.12, strokes, join_in: lower_cyr, join_out: lower_cyr && !"бэюцщ".contains(ch), fast: false };
        glyphs.entry(ch.to_string()).or_default().push(g);
        rep.samples += 1;
    }
    rep.glyphs = glyphs.len();
    let missing: String = TEMPLATE_CHARS.chars().filter(|c| !glyphs.contains_key(&c.to_string())).collect();
    if !missing.is_empty() {
        rep.notes.push(format!("Нет образцов для: {missing} — будут взяты из встроенного почерка."));
    }
    let mut font = HandFont { name: name.to_string(), slant_deg: rep.slant_deg, cap: 1.75, glyphs };
    font.fill_from(&crate::font::builtin());
    Ok((font, rep))
}

/// The template drawn as strokes (for printing it with the plotter itself).
pub fn template_strokes(samples: usize, page: usize) -> Vec<Stroke> {
    let mut v = Vec::new();
    for (cx, cy) in FIDS {
        // filled square: dense zig-zag
        let mut s = Vec::new();
        let mut y = cy - FID / 2.0;
        let mut flip = false;
        while y <= cy + FID / 2.0 {
            let (a, b) = (cx - FID / 2.0, cx + FID / 2.0);
            if flip { s.push(p(b, y)); s.push(p(a, y)); } else { s.push(p(a, y)); s.push(p(b, y)); }
            flip = !flip;
            y += 0.35;
        }
        v.push(s);
    }
    for c in cells(samples).into_iter().filter(|c| c.page == page) {
        v.push(vec![p(c.x, c.y + BASE), p(c.x + CW, c.y + BASE)]);
        v.push(vec![p(c.x, c.y + BASE - XH), p(c.x + CW, c.y + BASE - XH)]);
    }
    v
}
