//! Figure language: schemes, plots, band diagrams, all drawn "by hand".
//! Coordinates are millimetres inside the figure box, origin bottom-left, y up.
//!
//! ```text
//! line x1 y1 x2 y2 [dash] [->|<-|<->]     straight line, optional arrows
//! path x1 y1 x2 y2 ... [closed] [dash] [->]
//! curve x1 y1 x2 y2 ... [dash] [->]       smooth curve through points
//! rect x y w h [dash]
//! box x y w h Текст                        rectangle with centered text
//! circle cx cy r [dash]
//! arc cx cy r a0 a1 [dash] [->]           angles in degrees, counter-clockwise
//! dot x y [r]                              filled dot
//! term x y                                 open terminal circle
//! hatch x y w h n                          rectangle with n horizontal lines (energy band)
//! axes x0 y0 w h [xlabel] [ylabel]         two arrows with labels
//! func x0 y0 w h xmin xmax ymin ymax EXPR [dash]   plot y=f(x) into a box
//! res x1 y1 x2 y2                          resistor on the wire p1-p2
//! src x y r [up|down|left|right]           EMF source (circle with arrow)
//! cell x y [h|v]                           galvanic cell / battery plates
//! text x y [l|c|r] [s=0.8] Текст и $формулы$
//! ```

use crate::geom::{arc, catmull_rom, dashed, p, resample, Stroke, P};
use crate::layout::{shape_inlines, Composer};
use crate::rng::{Noise1, Rng};

fn num(s: &str) -> Option<f64> {
    s.replace(',', ".").parse().ok()
}

/// Wobbly, hand-drawn version of a polyline (mm).
pub fn rough(pts: &[P], rng: &mut Rng, mess: f64) -> Stroke {
    if pts.len() < 2 {
        return pts.to_vec();
    }
    let r = resample(pts, 0.7);
    let n = Noise1::new(rng, 64);
    let amp = 0.12 * mess + 0.02;
    let phase = rng.f() * 50.0;
    let total: f64 = r.windows(2).map(|w| w[0].dist(w[1])).sum::<f64>().max(1e-6);
    let mut acc = 0.0;
    let mut out = Vec::with_capacity(r.len());
    for i in 0..r.len() {
        if i > 0 {
            acc += r[i].dist(r[i - 1]);
        }
        let dir = if i + 1 < r.len() { r[i + 1].sub(r[i]) } else { r[i].sub(r[i - 1]) };
        let nrm = dir.norm().perp();
        // gentle bow over the whole line plus small tremor
        let t = acc / total;
        let bow = (t * std::f64::consts::PI).sin() * amp * 1.2 * n.at(phase * 0.1);
        let trem = n.at(phase + acc / 9.0) * amp;
        out.push(r[i].add(nrm.mul(bow + trem)));
    }
    out
}

/// A rectangle the way a hand draws it: four strokes, each one starting a
/// little off and either running past the corner or stopping short of it,
/// every corner differently (overshoot / undershoot of aimed movements).
fn hand_rect(x: f64, y: f64, w: f64, h: f64, mess: f64, rng: &mut Rng) -> Vec<Vec<P>> {
    let mut e = || (0.05 + 0.55 * rng.f()) * mess * if rng.f() < 0.2 { -0.6 } else { 1.0 };
    let (a1, b1, a2, b2, a3, b3, a4, b4) = (e(), e(), e(), e(), e(), e(), e(), e());
    vec![
        vec![p(x - 0.3 * a1, y + h), p(x + w + b1, y + h)],
        vec![p(x + w, y + h + 0.3 * a2), p(x + w, y - b2)],
        vec![p(x + w + 0.3 * a3, y), p(x - b3, y)],
        vec![p(x, y - 0.3 * a4), p(x, y + h + b4)],
    ]
}

fn arrow_head(tip: P, from: P, size: f64) -> Stroke {
    let d = tip.sub(from).norm();
    let a = 0.42f64;
    let (s, c) = a.sin_cos();
    let back = d.mul(-size);
    let l = p(back.x * c - back.y * s, back.x * s + back.y * c);
    let r = p(back.x * c + back.y * s, -back.x * s + back.y * c);
    vec![tip.add(l), tip, tip.add(r)]
}

/// Tiny expression evaluator for `func`.
struct Expr<'a> {
    s: &'a [u8],
    i: usize,
    x: f64,
}

impl<'a> Expr<'a> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i] == b' ' {
            self.i += 1;
        }
    }
    fn expr(&mut self) -> f64 {
        let mut v = self.term();
        loop {
            self.ws();
            match self.s.get(self.i) {
                Some(b'+') => {
                    self.i += 1;
                    v += self.term();
                }
                Some(b'-') => {
                    self.i += 1;
                    v -= self.term();
                }
                _ => return v,
            }
        }
    }
    fn term(&mut self) -> f64 {
        let mut v = self.power();
        loop {
            self.ws();
            match self.s.get(self.i) {
                Some(b'*') => {
                    self.i += 1;
                    v *= self.power();
                }
                Some(b'/') => {
                    self.i += 1;
                    v /= self.power();
                }
                _ => return v,
            }
        }
    }
    fn power(&mut self) -> f64 {
        let b = self.unary();
        self.ws();
        if self.s.get(self.i) == Some(&b'^') {
            self.i += 1;
            return b.powf(self.power());
        }
        b
    }
    fn unary(&mut self) -> f64 {
        self.ws();
        if self.s.get(self.i) == Some(&b'-') {
            self.i += 1;
            return -self.unary();
        }
        self.atom()
    }
    fn atom(&mut self) -> f64 {
        self.ws();
        let c = *self.s.get(self.i).unwrap_or(&b'0');
        if c == b'(' {
            self.i += 1;
            let v = self.expr();
            self.ws();
            self.i += 1;
            return v;
        }
        if c.is_ascii_digit() || c == b'.' {
            let st = self.i;
            while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
                self.i += 1;
            }
            return std::str::from_utf8(&self.s[st..self.i]).unwrap().parse().unwrap_or(0.0);
        }
        let st = self.i;
        while self.i < self.s.len() && self.s[self.i].is_ascii_alphabetic() {
            self.i += 1;
        }
        let name = std::str::from_utf8(&self.s[st..self.i]).unwrap();
        match name {
            "x" => self.x,
            "e" => std::f64::consts::E,
            "pi" => std::f64::consts::PI,
            f => {
                let a = self.atom();
                match f {
                    "exp" => a.exp(),
                    "ln" | "log" => a.ln(),
                    "sqrt" => a.sqrt(),
                    "sin" => a.sin(),
                    "cos" => a.cos(),
                    "abs" => a.abs(),
                    "tanh" => a.tanh(),
                    _ => a,
                }
            }
        }
    }
}

pub fn eval(expr: &str, x: f64) -> f64 {
    Expr { s: expr.as_bytes(), i: 0, x }.expr()
}

pub struct FigOut {
    pub strokes: Vec<Stroke>,
}

/// Render figure commands into strokes (mm, local, y up).
/// If `body` is raw SVG (`::: svg`), convert it to figure commands that fit
/// `max_w` × `max_h` mm; returns the commands and the height actually used.
/// Errors become a visible note in the drawing instead of a silent gap.
pub fn expand_svg(body: &[String], max_w: f64, max_h: f64, xh: f64) -> (Vec<String>, f64) {
    if body.first().map(|l| l.trim()) != Some(crate::doc::SVG_MARK) {
        return (body.to_vec(), max_h);
    }
    let svg = body[1..].join("\n");
    match crate::svg::svg_to_figure(&svg, max_w, max_h, xh) {
        Ok((cmds, h)) => (cmds, h),
        Err(e) => (vec![format!("text 0 4 l s=0.7 [{e}]")], 8.0),
    }
}

pub fn render_figure(body: &[String], comp: &mut Composer, rng: &mut Rng) -> FigOut {
    let mess = comp.style.mess;
    let mut out: Vec<Stroke> = Vec::new();
    let xh = comp.style.x_height_mm;

    // emit a path with options
    let mut emit = |pts: Vec<P>, dash: bool, arrow_end: bool, arrow_start: bool, rng: &mut Rng, out: &mut Vec<Stroke>| {
        if pts.len() < 2 {
            return;
        }
        let r = rough(&pts, rng, mess);
        if dash {
            out.extend(dashed(&r, 1.6, 1.1));
        } else {
            out.push(r.clone());
        }
        let hs = 2.0;
        if arrow_end {
            let n = r.len();
            let k = r.iter().rposition(|q| q.dist(r[n - 1]) > 1.5).unwrap_or(0);
            out.push(arrow_head(r[n - 1], r[k], hs));
        }
        if arrow_start {
            let k = r.iter().position(|q| q.dist(r[0]) > 1.5).unwrap_or(r.len() - 1);
            out.push(arrow_head(r[0], r[k], hs));
        }
    };

    for raw in body {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('%') {
            continue;
        }
        let toks: Vec<&str> = line.split_whitespace().collect();
        let cmd = toks[0];
        let flags: Vec<&str> = toks[1..].iter().copied().filter(|t| num(t).is_none()).collect();
        let nums: Vec<f64> = toks[1..].iter().map_while(|t| num(t)).collect();
        let dash = flags.contains(&"dash");
        let a_end = flags.iter().any(|f| *f == "->" || *f == "<->");
        let a_start = flags.iter().any(|f| *f == "<-" || *f == "<->");
        let pts_of = |v: &[f64]| v.chunks(2).filter(|c| c.len() == 2).map(|c| p(c[0], c[1])).collect::<Vec<P>>();
        match cmd {
            "line" | "path" if nums.len() >= 4 => {
                let mut pts = pts_of(&nums);
                if flags.contains(&"closed") {
                    pts.push(pts[0]);
                }
                emit(pts, dash, a_end, a_start, rng, &mut out);
            }
            "curve" if nums.len() >= 4 => {
                let pts = catmull_rom(&pts_of(&nums), 10);
                emit(pts, dash, a_end, a_start, rng, &mut out);
            }
            "rect" if nums.len() >= 4 => {
                let (x, y, w, h) = (nums[0], nums[1], nums[2], nums[3]);
                // humans draw a rectangle in two or four strokes
                for seg in hand_rect(x, y, w, h, mess, rng) {
                    emit(seg, dash, false, false, rng, &mut out);
                }
            }
            "box" if nums.len() >= 4 => {
                let (x, y, w, h) = (nums[0], nums[1], nums[2], nums[3]);
                for seg in hand_rect(x, y, w, h, mess, rng) {
                    emit(seg, false, false, false, rng, &mut out);
                }
                let text = toks[5..].join(" ");
                let lines: Vec<&str> = text.split(" / ").collect();
                let scale = 0.75;
                let lh = xh * 2.3 * scale;
                let total = lh * (lines.len() as f64 - 1.0);
                for (i, l) in lines.iter().enumerate() {
                    let s = shape_inlines(comp, &crate::doc::parse_inline(l), rng, scale);
                    let wmm = s.width * xh;
                    let by = y + h / 2.0 + total / 2.0 - i as f64 * lh - xh * scale * 0.5;
                    place_units(&mut out, &s, x + (w - wmm) / 2.0, by, xh);
                }
            }
            "circle" if nums.len() >= 3 => {
                let (cx, cy, r) = (nums[0], nums[1], nums[2]);
                let a0 = rng.f() * 360.0;
                let pts = arc(cx, cy, r * (1.0 + 0.03 * rng.gauss() * mess), r, a0, 372.0, (r * 6.0).max(24.0) as usize);
                emit(pts, dash, false, false, rng, &mut out);
            }
            "arc" if nums.len() >= 5 => {
                let pts = arc(nums[0], nums[1], nums[2], nums[2], nums[3], nums[4] - nums[3], 48);
                emit(pts, dash, a_end, a_start, rng, &mut out);
            }
            "dot" if nums.len() >= 2 => {
                let r = nums.get(2).copied().unwrap_or(0.6);
                let mut pts = Vec::new();
                let turns = 3.0;
                for i in 0..=36 {
                    let t = i as f64 / 36.0;
                    let a = t * turns * std::f64::consts::TAU;
                    pts.push(p(nums[0] + r * t * a.cos(), nums[1] + r * t * a.sin()));
                }
                out.push(pts);
            }
            "term" if nums.len() >= 2 => {
                out.push(arc(nums[0], nums[1], 0.8, 0.8, 0.0, 380.0, 16));
            }
            "hatch" if nums.len() >= 5 => {
                let (x, y, w, h, n) = (nums[0], nums[1], nums[2], nums[3], nums[4] as usize);
                emit(vec![p(x, y), p(x + w, y), p(x + w, y + h), p(x, y + h), p(x, y)], false, false, false, rng, &mut out);
                for i in 1..n {
                    let yy = y + h * i as f64 / n as f64;
                    let pts = if i % 2 == 0 { vec![p(x, yy), p(x + w, yy)] } else { vec![p(x + w, yy), p(x, yy)] };
                    emit(pts, false, false, false, rng, &mut out);
                }
            }
            "axes" if nums.len() >= 4 => {
                let (x0, y0, w, h) = (nums[0], nums[1], nums[2], nums[3]);
                emit(vec![p(x0, y0), p(x0 + w, y0)], false, true, false, rng, &mut out);
                emit(vec![p(x0, y0), p(x0, y0 + h)], false, true, false, rng, &mut out);
                let rest: Vec<&str> = toks[5..].to_vec();
                if let Some(xl) = rest.first() {
                    let s = shape_inlines(comp, &crate::doc::parse_inline(xl), rng, 0.85);
                    place_units(&mut out, &s, x0 + w - s.width * xh * 0.5, y0 - xh * 2.4, xh);
                }
                if let Some(yl) = rest.get(1) {
                    let s = shape_inlines(comp, &crate::doc::parse_inline(yl), rng, 0.85);
                    place_units(&mut out, &s, x0 - s.width * xh - 1.5, y0 + h - xh, xh);
                }
            }
            "func" if nums.len() >= 8 => {
                let (x0, y0, w, h, xmin, xmax, ymin, ymax) = (nums[0], nums[1], nums[2], nums[3], nums[4], nums[5], nums[6], nums[7]);
                let expr = toks[9..].iter().filter(|t| **t != "dash").copied().collect::<Vec<_>>().join(" ");
                let mut pts = Vec::new();
                for i in 0..=120 {
                    let xv = xmin + (xmax - xmin) * i as f64 / 120.0;
                    let yv = eval(&expr, xv);
                    if !yv.is_finite() {
                        continue;
                    }
                    let yv = yv.clamp(ymin, ymax);
                    pts.push(p(x0 + (xv - xmin) / (xmax - xmin) * w, y0 + (yv - ymin) / (ymax - ymin) * h));
                }
                emit(pts, dash, false, false, rng, &mut out);
            }
            "res" if nums.len() >= 4 => {
                let (a, b) = (p(nums[0], nums[1]), p(nums[2], nums[3]));
                let d = b.sub(a);
                let l = d.len();
                let u = d.norm();
                let n = u.perp();
                let bl = 10.0f64.min(l * 0.6);
                let s0 = a.add(u.mul((l - bl) / 2.0));
                let s1 = a.add(u.mul((l + bl) / 2.0));
                emit(vec![a, s0], false, false, false, rng, &mut out);
                emit(vec![s1, b], false, false, false, rng, &mut out);
                let hw = 2.0;
                emit(vec![s0.add(n.mul(hw)), s1.add(n.mul(hw)), s1.sub(n.mul(hw)), s0.sub(n.mul(hw)), s0.add(n.mul(hw))], false, false, false, rng, &mut out);
            }
            "src" if nums.len() >= 3 => {
                let (cx, cy, r) = (nums[0], nums[1], nums[2]);
                let a0 = rng.f() * 360.0;
                emit(arc(cx, cy, r, r, a0, 370.0, 36), false, false, false, rng, &mut out);
                let dir = match flags.first().copied() {
                    Some("down") => p(0.0, -1.0),
                    Some("left") => p(-1.0, 0.0),
                    Some("right") => p(1.0, 0.0),
                    _ => p(0.0, 1.0),
                };
                emit(vec![p(cx, cy).sub(dir.mul(r * 0.75)), p(cx, cy).add(dir.mul(r * 0.8))], false, true, false, rng, &mut out);
            }
            "cell" if nums.len() >= 2 => {
                let (x, y) = (nums[0], nums[1]);
                let vertical = flags.contains(&"v");
                if vertical {
                    emit(vec![p(x - 4.0, y + 1.0), p(x + 4.0, y + 1.0)], false, false, false, rng, &mut out);
                    emit(vec![p(x - 2.0, y - 1.0), p(x + 2.0, y - 1.0)], false, false, false, rng, &mut out);
                } else {
                    emit(vec![p(x - 1.0, y - 4.0), p(x - 1.0, y + 4.0)], false, false, false, rng, &mut out);
                    emit(vec![p(x + 1.0, y - 2.0), p(x + 1.0, y + 2.0)], false, false, false, rng, &mut out);
                }
            }
            "lattice" if nums.len() >= 5 => {
                // lattice cx cy nx ny step [Si] [center=Sb] [free] [hole]
                let (cx, cy, nx, ny, step) = (nums[0], nums[1], nums[2] as i32, nums[3] as i32, nums[4]);
                let label = flags.iter().find(|f| !f.contains('=') && **f != "free" && **f != "hole" && **f != "dash").copied().unwrap_or("Si");
                let center = flags.iter().find_map(|f| f.strip_prefix("center=")).unwrap_or(label);
                let r = step * 0.24;
                let at = |i: i32, j: i32| p(cx + (i as f64 - (nx - 1) as f64 / 2.0) * step, cy + (j as f64 - (ny - 1) as f64 / 2.0) * step);
                let (ci, cj) = ((nx - 1) / 2, (ny - 1) / 2);
                for i in 0..nx {
                    for j in 0..ny {
                        let c = at(i, j);
                        let a0 = rng.f() * 360.0;
                        emit(arc(c.x, c.y, r, r, a0, 372.0, 28), false, false, false, rng, &mut out);
                        let name = if i == ci && j == cj { center } else { label };
                        let s = shape_inlines(comp, &[crate::doc::Inline::Math(name.to_string())], rng, 0.62);
                        place_units(&mut out, &s, c.x - s.width * xh / 2.0 - 0.2, c.y - xh * 0.3, xh);
                        // bonds to the right and up (and stubs at the edges)
                        for (di, dj) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
                            let (ni, nj) = (i + di, j + dj);
                            let inside = ni >= 0 && nj >= 0 && ni < nx && nj < ny;
                            if inside && (di < 0 || dj < 0) {
                                continue; // drawn from the other atom
                            }
                            let dir = p(di as f64, dj as f64);
                            let a = c.add(dir.mul(r + 0.4));
                            let len = if inside { step - 2.0 * r - 0.8 } else { step * 0.35 };
                            let b = a.add(dir.mul(len));
                            for d in dashed(&rough(&[a, b], rng, mess), 1.2, 0.9) {
                                out.push(d);
                            }
                            // two shared electrons on every bond
                            let mid = c.add(dir.mul(if inside { step / 2.0 } else { r + step * 0.2 }));
                            let nrm = dir.perp();
                            for (k, s) in [(-1.0, 1.0), (1.0, -1.0)] {
                                let e = mid.add(dir.mul(k * 1.3)).add(nrm.mul(s * 1.3));
                                let skip_hole = flags.contains(&"hole") && i == ci && j == cj && di == 1 && dj == 0 && k > 0.0;
                                if skip_hole {
                                    out.push(arc(e.x, e.y, 0.7, 0.7, 0.0, 380.0, 14));
                                } else {
                                    let mut pts = Vec::new();
                                    for t in 0..=18 {
                                        let tt = t as f64 / 18.0;
                                        let ang = tt * 2.5 * std::f64::consts::TAU;
                                        pts.push(p(e.x + 0.55 * tt * ang.cos(), e.y + 0.55 * tt * ang.sin()));
                                    }
                                    out.push(pts);
                                }
                            }
                        }
                    }
                }
                if flags.contains(&"free") {
                    let c = at(ci, cj).add(p(step * 0.55, step * 0.55));
                    let mut pts = Vec::new();
                    for t in 0..=18 {
                        let tt = t as f64 / 18.0;
                        let ang = tt * 2.5 * std::f64::consts::TAU;
                        pts.push(p(c.x + 0.6 * tt * ang.cos(), c.y + 0.6 * tt * ang.sin()));
                    }
                    out.push(pts);
                    emit(vec![c.add(p(0.8, 0.8)), c.add(p(3.5, 3.5))], false, true, false, rng, &mut out);
                }
            }
            "text" if nums.len() >= 2 => {
                let mut rest: Vec<&str> = toks[3..].to_vec();
                let mut anchor = "l";
                let mut scale = 0.85;
                while let Some(f) = rest.first() {
                    if *f == "l" || *f == "c" || *f == "r" {
                        anchor = f;
                        rest.remove(0);
                    } else if let Some(v) = f.strip_prefix("s=") {
                        scale = num(v).unwrap_or(scale);
                        rest.remove(0);
                    } else {
                        break;
                    }
                }
                let s = shape_inlines(comp, &crate::doc::parse_inline(&rest.join(" ")), rng, scale);
                let wmm = s.width * xh;
                let x = match anchor {
                    "c" => nums[0] - wmm / 2.0,
                    "r" => nums[0] - wmm,
                    _ => nums[0],
                };
                place_units(&mut out, &s, x, nums[1], xh);
            }
            _ => {}
        }
    }
    FigOut { strokes: out }
}

/// Place a shaped piece (x-height units, y up) at (x, baseline_y) in mm, y up.
pub fn place_units(out: &mut Vec<Stroke>, s: &crate::text::Shaped, x: f64, baseline: f64, xh: f64) {
    for st in &s.strokes {
        out.push(st.iter().map(|q| p(x + q.x * xh, baseline + q.y * xh)).collect());
    }
}
