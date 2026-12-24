//! Flows a document onto notebook pages (graph paper, spiral binding).
//! Page coordinates: millimetres, origin at the top-left corner of the page,
//! y pointing DOWN (like the paper as you look at it).

use crate::doc::{Block, Document, Inline};
use crate::figure::render_figure;
use crate::font::HandFont;
use crate::geom::{p, Affine, Stroke, P};
use crate::math::layout_math;
use crate::rng::{Noise1, Rng};
use crate::text::{shape_word, slant, HandStyle, Shaped};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PageSpec {
    pub width_mm: f64,
    pub height_mm: f64,
    pub cell_mm: f64,
    /// Margin on the spiral side.
    pub margin_spiral: f64,
    pub margin_outer: f64,
    pub margin_top: f64,
    pub margin_bottom: f64,
    /// Write on both sides of every sheet (front = right page, back = left page).
    pub both_sides: bool,
    /// Loose sheets instead of a spiral notebook (no spiral margin mirroring).
    pub loose_sheets: bool,
}

impl Default for PageSpec {
    fn default() -> Self {
        PageSpec {
            width_mm: 148.0,
            height_mm: 210.0,
            cell_mm: 5.0,
            margin_spiral: 13.0,
            margin_outer: 6.0,
            margin_top: 9.0,
            margin_bottom: 9.0,
            both_sides: true,
            loose_sheets: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    /// Right-hand page, spiral on the left.
    Front,
    /// Reverse of the sheet, spiral on the right.
    Back,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub number: usize,
    pub sheet: usize,
    pub side: Side,
    pub strokes: Vec<Stroke>,
}

impl PageSpec {
    pub fn side_of(&self, number: usize) -> (usize, Side) {
        if self.both_sides {
            (number / 2, if number % 2 == 0 { Side::Front } else { Side::Back })
        } else {
            (number, Side::Front)
        }
    }
    /// (left, right) x-limits of the writing area.
    pub fn text_x(&self, side: Side) -> (f64, f64) {
        if self.loose_sheets {
            return (self.margin_outer + 4.0, self.width_mm - self.margin_outer);
        }
        match side {
            Side::Front => (self.margin_spiral, self.width_mm - self.margin_outer),
            Side::Back => (self.margin_outer, self.width_mm - self.margin_spiral),
        }
    }
}

pub struct Composer<'a> {
    pub font: &'a HandFont,
    pub style: HandStyle,
    pub page: PageSpec,
}

/// Each word lands a little higher or lower, a bit bigger or smaller and
/// turned a hair — the hand moves along the line in jumps.
fn word_wobble(s: &Shaped, mess: f64, rng: &mut Rng) -> Shaped {
    let k = 1.0 + 0.06 * mess * rng.gauss();
    let hop = 0.1 * mess * rng.gauss().clamp(-1.8, 1.8);
    // some words run uphill, some downhill
    let rot = 0.022 * mess * rng.gauss();
    let t = Affine::translate(0.0, hop).compose(Affine::rotate(rot)).compose(Affine::scale(k, k));
    let mut o = s.clone();
    for st in &mut o.strokes {
        *st = t.apply_stroke(st);
    }
    o.width *= k;
    o.asc = o.asc * k + hop;
    o.desc = o.desc * k + hop;
    o
}

fn is_glued(it: &Inline) -> bool {
    matches!(it, Inline::Word(w) if w.starts_with(crate::doc::GLUE))
}

/// Shape inline items into one line (x-height units).
pub fn shape_inlines(comp: &Composer, items: &[Inline], rng: &mut Rng, scale: f64) -> Shaped {
    let mut acc = Shaped::default();
    let mut x = 0.0;
    for (i, it) in items.iter().enumerate() {
        if i > 0 {
            x += if is_glued(it) { 0.12 * scale } else { comp.style.word_spacing * scale };
        }
        let s = shape_item(comp, it, rng, scale);
        acc.append(&s, x, 0.0);
        x += s.width;
    }
    acc.width = x;
    acc
}

fn shape_item(comp: &Composer, it: &Inline, rng: &mut Rng, scale: f64) -> Shaped {
    let st = &comp.style;
    match it {
        Inline::Word(w) => {
            let w = w.trim_start_matches(crate::doc::GLUE);
            let mut s = shape_word(comp.font, w, st, rng, true, scale);
            slant(&mut s, comp.font.slant_deg + st.slant_add_deg + 1.2 * st.mess * rng.gauss());
            s
        }
        Inline::Underlined(w) => {
            let mut s = shape_word(comp.font, w, st, rng, true, scale);
            slant(&mut s, comp.font.slant_deg + st.slant_add_deg + 1.2 * st.mess * rng.gauss());
            let y = -0.42 + 0.04 * rng.gauss();
            s.strokes.push(vec![p(-0.1, y), p(s.width * 0.5, y + 0.03 * rng.gauss()), p(s.width + 0.15, y + 0.04 * rng.gauss())]);
            s
        }
        Inline::Math(m) => layout_math(comp.font, m, st, rng, scale),
    }
}

/// Order strokes to reduce pen-up travel (nearest neighbour, may reverse).
pub fn order_strokes(mut strokes: Vec<Stroke>, start: P) -> Vec<Stroke> {
    let mut out = Vec::with_capacity(strokes.len());
    let mut cur = start;
    while !strokes.is_empty() {
        let mut best = (f64::INFINITY, 0usize, false);
        for (i, s) in strokes.iter().enumerate() {
            let d0 = s[0].dist(cur);
            let d1 = s[s.len() - 1].dist(cur);
            if d0 < best.0 {
                best = (d0, i, false);
            }
            if d1 < best.0 {
                best = (d1, i, true);
            }
        }
        let mut s = strokes.swap_remove(best.1);
        if best.2 {
            s.reverse();
        }
        cur = *s.last().unwrap();
        out.push(s);
    }
    out
}

struct Flow<'c, 'a> {
    comp: &'c Composer<'a>,
    rng: Rng,
    pages: Vec<Page>,
    cur: Vec<Stroke>,
    /// baseline of the NEXT line to write, mm from the top
    y: f64,
    first_line_on_page: bool,
    /// x where the current line's climb is measured from
    tilt_x0: f64,
    /// how far the left edge of the text has moved by the bottom of this page, mm
    margin_drift: f64,
}

impl<'c, 'a> Flow<'c, 'a> {
    fn spec(&self) -> &PageSpec {
        &self.comp.page
    }
    fn pitch(&self) -> f64 {
        self.comp.style.line_pitch_mm
    }
    fn xh(&self) -> f64 {
        self.comp.style.x_height_mm
    }
    fn page_no(&self) -> usize {
        self.pages.len()
    }
    fn side(&self) -> Side {
        self.spec().side_of(self.page_no()).1
    }
    fn text_x(&self) -> (f64, f64) {
        self.spec().text_x(self.side())
    }
    fn top_baseline(&self) -> f64 {
        // first baseline sits on a grid line
        let c = self.spec().cell_mm;
        ((self.spec().margin_top + self.pitch() * 0.7) / c).ceil() * c
    }
    fn bottom(&self) -> f64 {
        self.spec().height_mm - self.spec().margin_bottom
    }
    /// Nobody keeps a ruler-straight margin: it creeps in down the page.
    fn new_margin(&mut self) {
        self.margin_drift = self.comp.style.mess * (2.0 + 2.5 * self.rng.gauss()).clamp(-1.0, 7.0);
    }
    fn new_page(&mut self) {
        self.new_margin();
        let (sheet, side) = self.spec().side_of(self.page_no());
        let strokes = std::mem::take(&mut self.cur);
        self.pages.push(Page { number: self.pages.len() + 1, sheet: sheet + 1, side, strokes });
        self.y = self.top_baseline();
        self.first_line_on_page = true;
    }
    /// Make sure a line with given extra room above/below fits; returns baseline.
    fn take_line(&mut self, above: f64, below: f64) -> f64 {
        if !self.first_line_on_page {
            self.y += above;
        }
        if self.y + below > self.bottom() {
            self.new_page();
            self.y += if above > 0.0 { above * 0.5 } else { 0.0 };
        }
        let b = self.y;
        self.y += self.pitch() + below;
        self.first_line_on_page = false;
        b
    }
    /// Put a shaped piece on the page.
    fn put(&mut self, s: &Shaped, x: f64, baseline: f64, drift: &Noise1, tilt: f64) {
        let xh = self.xh();
        for st in &s.strokes {
            let pts: Stroke = st
                .iter()
                .map(|q| {
                    let px = x + q.x * xh;
                    let dy = drift.at(px / 30.0) * 0.7 * self.comp.style.mess - (px - self.tilt_x0) * tilt;
                    p(px, baseline - q.y * xh + dy)
                })
                .collect();
            self.cur.push(pts);
        }
    }
    fn line_noise(&mut self) -> (Noise1, f64) {
        let n = Noise1::new(&mut self.rng, 16);
        // lines tend to climb to the right, some more, some less
        let m = self.comp.style.mess;
        let tilt = (0.006 + 0.004 * self.rng.gauss()) * m;
        self.tilt_x0 = self.text_x().0;
        (n, tilt)
    }
    /// Extra room for tall/deep items, in whole half-pitches.
    fn room(&self, asc_u: f64, desc_u: f64) -> (f64, f64) {
        let xh = self.xh();
        let half = self.pitch() / 2.0;
        let above = ((asc_u * xh - self.pitch() * 0.8) / half).ceil().max(0.0) * half;
        let below = ((-desc_u * xh - self.pitch() * 0.35) / half).ceil().max(0.0) * half;
        (above, below)
    }

    fn flow_items(&mut self, items: &[Inline], first_indent: f64, hang: f64, marker: Option<&str>) {
        self.flow_items_as(items, first_indent, hang, marker, true)
    }

    /// `body=false` for headings that had to wrap: written as they come, not spread
    fn flow_items_as(&mut self, items: &[Inline], first_indent: f64, hang: f64, marker: Option<&str>, body: bool) {
        let mut st = self.comp.style.clone();
        if !body {
            st.spread = 0.0;
            st.wander_mm *= 0.3;
        }
        let xh = self.xh();
        let shaped: Vec<Shaped> = items.iter().map(|it| shape_item(self.comp, it, &mut self.rng, 1.0)).collect();
        let mut i = 0;
        let mut first = true;
        while i < shaped.len() {
            let (x0, x1) = self.text_x();
            let indent = if first { first_indent } else { hang };
            // the start of a continuation line wanders: often near the
            // margin, sometimes a word's width in
            let jitter = if first {
                0.5 * st.mess * self.rng.gauss()
            } else {
                let u = self.rng.f();
                (u * u * st.wander_mm).max(0.0) + 0.4 * st.mess * self.rng.gauss()
            };
            let jitter = jitter + if body { self.margin_drift * (self.y / self.spec().height_mm).clamp(0.0, 1.0) } else { 0.0 };
            let avail = x1 - (x0 + indent + jitter);
            let mut w = 0.0;
            let mut j = i;
            let mut gaps = Vec::new();
            while j < shaped.len() {
                let gap = if j == i {
                    0.0
                } else if is_glued(&items[j]) {
                    0.12 * xh
                } else {
                    st.word_spacing * xh * (1.0 + 0.3 * st.mess * self.rng.gauss()).clamp(0.75, 1.8)
                };
                let ww = shaped[j].width * xh;
                // never start a line with glued punctuation
                let glued_next = j + 1 < shaped.len() && is_glued(&items[j + 1]);
                let ww_all = ww + if glued_next { shaped[j + 1].width * xh + 0.12 * xh } else { 0.0 };
                if j > i && w + gap + ww_all > avail {
                    break;
                }
                w += gap + ww;
                gaps.push(gap);
                j += 1;
            }
            // a stray high stroke of a hand-written word must not push the
            // whole line down; only formulas and the like get extra room
            // plain words never move the line: the pitch is the hand's own
            let (alim, dlim) = (self.pitch() * 0.8 / xh, self.pitch() * 0.35 / xh);
            let tall = |k: usize, v: f64, lim: f64| if matches!(items[k], Inline::Math(_)) { v } else { v.clamp(-lim, lim) };
            let asc = (i..j).map(|k| tall(k, shaped[k].asc, alim)).fold(1.0, f64::max);
            let desc = (i..j).map(|k| tall(k, shaped[k].desc, dlim)).fold(0.0, f64::min);
            let (above, below) = self.room(asc, desc);
            let b = self.take_line(above, below);
            // the page (and so the spiral side) may have changed
            let (x0, _) = self.text_x();
            let start = x0 + indent + jitter;
            let (n, tilt) = self.line_noise();
            if first {
                if let Some(m) = marker {
                    let ms = shape_inlines(self.comp, &[Inline::Word(m.to_string())], &mut self.rng, 1.0);
                    self.put(&ms, x0 + first_indent - hang.min(first_indent) + 0.3, b, &n, tilt);
                }
            }
            // spread the words so the line reaches (nearly) the right margin;
            // the last line of a paragraph is spread only a little
            let last = j >= shaped.len();
            let (_, x1) = self.text_x();
            let room_left = (x1 - start - w - 1.5 - self.rng.f() * 3.0).max(0.0);
            let free: Vec<usize> = (i + 1..j).filter(|&k| !is_glued(&items[k])).collect();
            if !free.is_empty() && st.spread > 0.0 {
                let want = if last { room_left.min(w * 0.35) * self.rng.f() } else { room_left };
                // never more than ~6 x-heights in one gap
                let extra = (want * st.spread).min(free.len() as f64 * 6.0 * xh);
                let ws: Vec<f64> = free.iter().map(|_| 0.5 + self.rng.f()).collect();
                let tot: f64 = ws.iter().sum();
                for (n, &k) in free.iter().enumerate() {
                    gaps[k - i] += extra * ws[n] / tot;
                }
            }
            let mut words: Vec<Shaped> = (i..j).map(|k| word_wobble(&shaped[k], st.mess, &mut self.rng)).collect();
            // what the pen really reaches, tails included
            let reach = |s: &Shaped| s.strokes.iter().flatten().map(|q| q.x).fold(s.width, f64::max) * xh;
            // the rightmost point of the line: not always the last word's
            let far = |words: &[Shaped], gaps: &[f64]| {
                let (mut x, mut m) = (start, start);
                for (s, g) in words.iter().zip(gaps) {
                    x += g;
                    m = f64::max(m, x + reach(s));
                    x += s.width * xh;
                }
                m
            };
            let mut over = far(&words, &gaps) - x1;
            if over > 0.0 {
                // no room at the margin: a hand first closes up the gaps,
                // then pinches the last word
                let spare: f64 = gaps.iter().map(|g| g * 0.5).sum();
                let take = over.min(spare);
                if spare > 0.0 {
                    for g in gaps.iter_mut() {
                        *g -= *g * 0.5 * take / spare;
                    }
                }
                over -= take;
                if over > 0.0 {
                    if let Some(s) = words.last_mut() {
                        let k = (1.0 - over / reach(s)).max(0.4);
                        let t = Affine::scale(k, 1.0);
                        for q in &mut s.strokes {
                            *q = t.apply_stroke(q);
                        }
                        s.width *= k;
                    }
                }
            }
            // whatever is still left over moves the line a touch to the left
            let mut x = start - (far(&words, &gaps) - x1).clamp(0.0, 3.0);
            for (s, gap) in words.iter().zip(&gaps) {
                x += gap;
                self.put(s, x, b, &n, tilt);
                x += s.width * xh;
            }
            i = j;
            first = false;
        }
    }

    fn block(&mut self, b: &Block) {
        let xh = self.xh();
        let c = self.spec().cell_mm;
        match b {
            Block::Header { left, right } => {
                let b = self.take_line(0.0, 0.0);
                let (x0, x1) = self.text_x();
                let (n, tilt) = self.line_noise();
                let l = shape_inlines(self.comp, &crate::doc::parse_inline(left), &mut self.rng, 1.0);
                self.put(&l, x0 + c, b, &n, tilt);
                let r = shape_inlines(self.comp, &crate::doc::parse_inline(right), &mut self.rng, 1.0);
                self.put(&r, x1 - r.width * xh - c, b, &n, tilt);
            }
            Block::Title(t) => {
                let s = shape_inlines(self.comp, &crate::doc::parse_inline(t), &mut self.rng, 1.08);
                let (x0, x1) = self.text_x();
                if s.width * xh > x1 - x0 {
                    self.flow_items_as(&crate::doc::parse_inline(t), 2.0 * c, 0.0, None, false);
                    return;
                }
                let b = self.take_line(self.pitch() * 0.5, 0.0);
                let (x0, x1) = self.text_x();
                let (n, tilt) = self.line_noise();
                let x = (x0 + x1) / 2.0 - s.width * xh / 2.0 + self.rng.gauss() * 1.5 * self.comp.style.mess;
                self.put(&s, x, b, &n, tilt);
            }
            Block::Heading { text, underline } => {
                let items = crate::doc::parse_inline(text);
                let s = shape_inlines(self.comp, &items, &mut self.rng, 1.0);
                let (x0, x1) = self.text_x();
                let b = self.take_line(self.pitch() * 0.5, self.pitch() * 0.3);
                let (x0, _) = self.text_x();
                let (n, tilt) = self.line_noise();
                let tilt = tilt * 0.5;
                let x = x0 + c * 0.5;
                if s.width * xh > x1 - x {
                    // long heading: fall back to flowing text without underline
                    self.y = b;
                    self.flow_items_as(&items, c * 0.5, c * 0.5, None, false);
                    return;
                }
                self.put(&s, x, b, &n, tilt);
                if *underline {
                    let w = s.width * xh;
                    let y = b + 1.0 * xh;
                    let m = self.comp.style.mess;
                    let mut r = self.rng.clone();
                    // the underline follows the climb of the heading
                    let y0 = y - (x - 0.8 - self.tilt_x0) * tilt;
                    let y1 = y - (x + w + 1.5 - self.tilt_x0) * tilt;
                    let line = crate::figure::rough(&[p(x - 0.8, y0 + 0.2 * r.gauss() * m), p(x + w + 1.5, y1 + 0.3 * r.gauss() * m)], &mut r, m);
                    self.rng = r;
                    self.cur.push(line);
                }
            }
            Block::Para { items, indent } => {
                let ind = if *indent { c * 1.5 } else { 0.0 };
                // paragraphs are set apart by a bit more than a line
                if !self.first_line_on_page {
                    self.y += self.pitch() * (0.3 + 0.15 * self.rng.f());
                }
                self.flow_items(items, ind, 0.0, None);
            }
            Block::Bullet { marker, items } => {
                self.flow_items(items, c * 1.6, c * 1.6, Some(marker));
            }
            Block::Display { tex, boxed, label } => {
                let mut s = layout_math(self.comp.font, tex, &self.comp.style, &mut self.rng, self.comp.style.math_scale);
                // too wide for the column: write it smaller rather than off the page
                let (x0, x1) = self.text_x();
                let fit = (x1 - x0 - 4.0) / (s.width * xh);
                if fit < 1.0 {
                    s = layout_math(self.comp.font, tex, &self.comp.style, &mut self.rng, self.comp.style.math_scale * fit);
                }
                let pad_v = if *boxed { 0.7 } else { 0.0 };
                let (mut above, mut below) = self.room(s.asc + pad_v, s.desc - pad_v);
                above += self.pitch() * 0.6;
                below = below.max(self.pitch() * 0.5);
                let b = self.take_line(above, below);
                let (x0, x1) = self.text_x();
                let (n, tilt) = self.line_noise();
                let w = s.width * xh;
                let x = (x0 + x1) / 2.0 - w / 2.0 + self.rng.gauss() * 2.0 * self.comp.style.mess;
                self.put(&s, x, b, &n, tilt);
                if *boxed {
                    let top = b - s.asc * xh - 1.8;
                    let bot = b - s.desc * xh + 1.6;
                    let body = format!(
                        "rect {} {} {} {}",
                        x - 3.0,
                        -bot,
                        w + 6.0,
                        bot - top
                    );
                    let mut r = self.rng.clone();
                    let f = render_figure(&[body], &mut Composer { font: self.comp.font, style: self.comp.style.clone(), page: self.comp.page.clone() }, &mut r);
                    self.rng = r;
                    for st in f.strokes {
                        self.cur.push(st.into_iter().map(|q| p(q.x, -q.y)).collect());
                    }
                }
                if let Some(l) = label {
                    let ls = layout_math(self.comp.font, l, &self.comp.style, &mut self.rng, 0.95);
                    self.put(&ls, x1 - ls.width * xh - 1.0, b, &n, tilt);
                }
            }
            Block::Figure { height_mm, body } => {
                let (x0, x1) = self.text_x();
                let (body, h) = crate::figure::expand_svg(body, x1 - x0, *height_mm, self.xh());
                // labels in drawings are written more carefully and narrower,
                // so they fit where the drawing leaves room for them
                let mut fst = self.comp.style.clone();
                fst.width = 1.0 + (fst.width - 1.0) * 0.25;
                fst.lazy *= 0.5;
                fst.mess *= 0.7;
                let mut comp = Composer { font: self.comp.font, style: fst, page: self.comp.page.clone() };
                let mut r = self.rng.clone();
                let f = render_figure(&body, &mut comp, &mut r);
                self.rng = r;
                // Drawings are written in mm for a usual text column. On a narrower
                // page (small notebook, or only the part the carriage reaches) the
                // whole drawing is scaled down to the column, so it never runs
                // under the spiral or off the page.
                let avail = x1 - x0;
                let lo = f.strokes.iter().flat_map(|s| s.iter()).map(|q| q.x).fold(0.0f64, f64::min);
                let hi = f.strokes.iter().flat_map(|s| s.iter()).map(|q| q.x).fold(0.0f64, f64::max);
                let span = hi - lo;
                let k = if span > avail { avail / span } else { 1.0 };
                let shift = if lo < 0.0 && span <= avail { lo.max(-(avail - hi)) } else if span > avail { lo } else { 0.0 };
                let height_mm = h * k;
                let pitch = self.pitch();
                let lines = ((height_mm + 1.0) / pitch).ceil();
                let need = lines * pitch;
                if !self.first_line_on_page && self.y - pitch * 0.6 + need > self.bottom() {
                    self.new_page();
                }
                // figure box spans from the top of the current line downwards
                let top = self.y - pitch * 0.55;
                let bottom_y = top + need;
                let (x0, _) = self.text_x();
                let strokes: Vec<Stroke> = f.strokes.into_iter().map(|st| st.into_iter().map(|q| p(x0 + (q.x - shift) * k, bottom_y - q.y * k)).collect()).collect();
                let start = p(x0, top);
                self.cur.extend(order_strokes(strokes, start));
                // labels hanging below the drawing (axis names…) need room too
                let low = self.cur.iter().flat_map(|s| s.iter()).map(|q| q.y).fold(bottom_y, f64::max);
                let extra = ((low - bottom_y) / (pitch * 0.5)).ceil().max(0.0) * pitch * 0.5;
                self.y = bottom_y + pitch * 1.3 + extra;
                self.first_line_on_page = false;
            }
            Block::PageBreak => {
                if !self.cur.is_empty() {
                    self.new_page();
                }
            }
            Block::Skip(n) => {
                self.y += n * self.pitch();
            }
        }
    }
}

/// Lay out the whole document. The same seed gives the same pages.
pub fn layout(doc: &Document, comp: &Composer, seed: u64) -> Vec<Page> {
    let mut f = Flow { comp, rng: Rng::new(seed), pages: Vec::new(), cur: Vec::new(), y: 0.0, first_line_on_page: true, tilt_x0: 0.0, margin_drift: 0.0 };
    f.new_margin();
    f.y = f.top_baseline();
    for b in &doc.blocks {
        f.block(b);
    }
    if !f.cur.is_empty() || f.pages.is_empty() {
        f.new_page();
    }
    f.pages
}

#[cfg(test)]
mod margin_tests {
    use super::*;

    #[test]
    fn text_stays_on_the_page() {
        let font = crate::font::builtin();
        let text = "Коэффициент формы представляет отношение действующего значения периодически изменяющейся функции к её среднему за полупериода, разрабатывает и применяет приборы. ".repeat(12);
        let doc = crate::doc::parse(&text);
        for (w, h) in [(148.0, 210.0), (122.5, 194.0)] {
            let page = PageSpec { width_mm: w, height_mm: h, ..Default::default() };
            let comp = Composer { font: &font, style: HandStyle::default(), page };
            for seed in 0..12 {
                for pg in layout(&doc, &comp, seed) {
                    let (_, x1) = comp.page.text_x(pg.side);
                    for q in pg.strokes.iter().flatten() {
                        assert!(q.x > 0.0 && q.x < x1 + 0.8 && q.y > 0.0 && q.y < h, "seed {seed} page {w}: {q:?}, right margin {x1}");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod variety_tests {
    use crate::{rng::Rng, text::{shape_word, HandStyle}};

    /// Every letter the hand uses most has several forms, and formulas stay careful.
    #[test]
    fn letters_have_variants() {
        let font = crate::font::builtin();
        for c in "авгдеёжзийклмнопрстуфхцчшщыьэюя".chars() {
            let v = font.get(c).unwrap();
            assert!(v.len() >= 2, "{c}: {}", v.len());
            assert!(!v[0].fast, "{c}: the first form must be a careful one");
        }
        for c in "mnuФК".chars() {
            assert!(font.get(c).unwrap().iter().all(|g| !g.fast), "{c}");
        }
        let st = HandStyle::default();
        let mut r = Rng::new(1);
        let a = shape_word(&font, "мама", &st, &mut r, true, 1.0);
        let b = shape_word(&font, "мама", &st, &mut r, true, 1.0);
        assert!((a.width - b.width).abs() > 1e-6);
    }
}
