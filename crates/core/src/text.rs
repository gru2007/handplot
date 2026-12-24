//! Turns words into joined cursive strokes and makes them look hand-made:
//! every letter instance is slightly different, letters connect with
//! natural joins, slant and size drift from word to word.

use crate::font::{GlyphDef, HandFont};
use crate::geom::{catmull_rom, hermite, p, Affine, BBox, Stroke, P};
use crate::rng::Rng;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HandStyle {
    /// Height of small letters in mm.
    pub x_height_mm: f64,
    /// Added to the font's natural slant, degrees.
    pub slant_add_deg: f64,
    /// 0 = perfectly regular, 1 = very messy.
    pub mess: f64,
    /// Extra space between letters, x-height units.
    pub letter_spacing: f64,
    /// Space between words, x-height units.
    pub word_spacing: f64,
    /// Connect letters inside words.
    pub join: bool,
    /// Line pitch in mm.
    pub line_pitch_mm: f64,
    /// Horizontal stretch of letters (1 = font as drawn, >1 = wide and low).
    pub width: f64,
    /// 0 = careful, 1 = fast "lazy" hand: corners round off, и/ш/м turn into
    /// garlands, the pen cuts corners.
    pub lazy: f64,
    /// 0..1: how much a line is stretched towards the right margin, the way
    /// a student spreads words out so every line reaches the edge.
    pub spread: f64,
    /// Lines after the first start this far in at most, mm (random each line).
    pub wander_mm: f64,
    /// Formulas are written this much bigger than the text.
    pub math_scale: f64,
}

impl Default for HandStyle {
    fn default() -> Self {
        HandStyle {
            // tuned against the user's notebook photos (2026-12-22): letters
            // ~2 mm high (2.2 by the 5 mm grid, and the owner picks less) but very wide, words far apart, lines spread to the
            // margin, tight line pitch, big formulas
            x_height_mm: 2.0,
            slant_add_deg: 0.0,
            mess: 0.8,
            letter_spacing: 0.05,
            word_spacing: 1.5,
            join: true,
            line_pitch_mm: 5.8,
            width: 1.9,
            lazy: 0.95,
            spread: 0.85,
            wander_mm: 12.0,
            math_scale: 1.5,
        }
    }
}

/// Result of shaping, in x-height units, baseline y=0, y up.
#[derive(Clone, Debug, Default)]
pub struct Shaped {
    pub strokes: Vec<Stroke>,
    pub width: f64,
    pub asc: f64,
    pub desc: f64,
}

impl Shaped {
    pub fn finish(mut self) -> Shaped {
        let b = BBox::of(&self.strokes);
        if !b.is_empty() {
            self.asc = self.asc.max(b.max.y);
            self.desc = self.desc.min(b.min.y);
        }
        self
    }
    pub fn append(&mut self, other: &Shaped, dx: f64, dy: f64) {
        let t = Affine::translate(dx, dy);
        for s in &other.strokes {
            self.strokes.push(t.apply_stroke(s));
        }
        self.asc = self.asc.max(other.asc + dy);
        self.desc = self.desc.min(other.desc + dy);
    }
}

/// Look up a glyph with sensible fallbacks.
pub fn find_glyph<'a>(font: &'a HandFont, c: char) -> Option<&'a Vec<GlyphDef>> {
    if let Some(g) = font.get(c) {
        return Some(g);
    }
    let alt = match c {
        '−' => '-',
        '’' | '‘' | '`' => '\'',
        '“' | '”' | '„' => '"',
        'ϕ' | 'φ' => 'Φ',
        '∆' => 'Δ',
        'µ' => 'μ',
        '…' => '.',
        _ => {
            let l: Vec<char> = c.to_lowercase().collect();
            let u: Vec<char> = c.to_uppercase().collect();
            if l[0] != c { l[0] } else { u[0] }
        }
    };
    font.get(alt).or_else(|| font.get('?'))
}

/// One placed letter before joining: its main strokes and extras, already
/// jittered, in word coordinates.
struct Inst {
    mains: Vec<Stroke>,
    extras: Vec<Stroke>,
    join_in: bool,
    join_out: bool,
    /// how much wider than drawn this copy came out
    k: f64,
}

/// Slow drift of the hand along a word: every letter resembles its neighbour
/// (AR(1) noise). Independent jumps from letter to letter are a machine's
/// habit; a person's size and height change gradually.
#[derive(Default)]
struct Drift {
    w: f64,
    h: f64,
    y: f64,
}

impl Drift {
    fn step(&mut self, rng: &mut Rng) {
        const K: f64 = 0.65;
        let q = (1.0 - K * K).sqrt();
        self.w = K * self.w + q * rng.gauss();
        self.h = K * self.h + q * rng.gauss();
        self.y = K * self.y + q * rng.gauss();
    }
}

fn instance(g: &GlyphDef, rng: &mut Rng, mess: f64, scale: f64, wide: f64, x0: f64, dr: &Drift, tall: f64) -> Inst {
    let k = (1.0 + mess * (0.11 * dr.w + 0.04 * rng.gauss())).clamp(0.7, 1.35);
    let sx = scale * wide * k;
    let sy = scale * tall * (1.0 + mess * (0.09 * dr.h + 0.03 * rng.gauss()));
    // the slant of one writer hardly changes inside a word
    let rot = 0.014 * mess * rng.gauss();
    let hop = scale * mess * (0.06 * dr.y + 0.015 * rng.gauss());
    let t = Affine::translate(x0, hop).compose(Affine::rotate(rot)).compose(Affine::scale(sx, sy));
    let sigma = 0.012 * mess;
    // a smooth bend of the whole letter: bowls and stems change together,
    // so no two copies have the same proportions
    let a = 0.045 * mess;
    let (ax, ay) = (a * rng.gauss().clamp(-2.0, 2.0), a * rng.gauss().clamp(-2.0, 2.0));
    let (fx, fy) = (rng.f() * std::f64::consts::TAU, rng.f() * std::f64::consts::TAU);
    let bend = |q: P| p(q.x + ax * (2.6 * q.y + fx).sin(), q.y + ay * (3.4 * q.x + fy).sin());
    let mut mains = Vec::new();
    let mut extras = Vec::new();
    for s in &g.strokes {
        let mut out: Stroke = Vec::new();
        // the same random offset for a joint point shared by two pieces
        let mut last_off: Option<P> = None;
        for (si, seg) in s.segs.iter().enumerate() {
            let mut cps: Vec<P> = Vec::with_capacity(seg.len());
            for (i, q) in seg.iter().enumerate() {
                let off = if i == 0 && si > 0 {
                    last_off.unwrap_or(p(0.0, 0.0))
                } else {
                    p(sigma * rng.gauss(), sigma * rng.gauss())
                };
                if i + 1 == seg.len() {
                    last_off = Some(off);
                }
                cps.push(t.apply(bend(q.add(off))));
            }
            let n = if cps.len() > 2 { 7 } else { 1 };
            let pts = if cps.len() > 2 { catmull_rom(&cps, n) } else { cps };
            if out.is_empty() {
                out.extend(pts);
            } else {
                out.extend(pts.into_iter().skip(1));
            }
        }
        if out.len() < 2 {
            continue;
        }
        if s.extra {
            extras.push(out);
        } else {
            mains.push(out);
        }
    }
    Inst { mains, extras, join_in: g.join_in, join_out: g.join_out, k }
}

/// Error function (Abramowitz–Stegun 7.1.26, |err| < 1.5e-7).
fn erf(x: f64) -> f64 {
    let s = x.signum();
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * x);
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    s * y
}

/// One lognormal stroke component of the kinematic theory of handwriting
/// (Plamondon): the hand moves by `d` with a lognormal speed profile that
/// starts at `t0`.
struct Comp {
    d: P,
    t0: f64,
    mu: f64,
    sigma: f64,
}

impl Comp {
    /// Fraction of the movement done at time t (lognormal CDF).
    fn done(&self, t: f64) -> f64 {
        if t <= self.t0 {
            return 0.0;
        }
        0.5 * (1.0 + erf(((t - self.t0).ln() - self.mu) / (self.sigma * std::f64::consts::SQRT_2)))
    }
}

/// Re-write a stroke the way a hand moves: the stroke becomes a chain of
/// "virtual targets"; the pen is driven towards each one by an overlapping
/// lognormal impulse (sigma-lognormal model). The next impulse starts before
/// the previous one has finished, so corners are cut and cusps become
/// garlands by themselves, more so in a hurry (`lazy`). Every impulse gets a
/// slightly wrong length, direction and timing, as a real hand does — this
/// is where letter-to-letter variety comes from, not from noise added on top.
fn hand_pen(s: &Stroke, lazy: f64, mess: f64, scale: f64, rng: &mut Rng) -> Stroke {
    if s.len() < 2 {
        return s.clone();
    }
    let step = 0.04 * scale;
    // a quick hand keeps loops and tails short: squeeze what sticks out of
    // the x-height band
    let k = 1.0 - 0.3 * lazy;
    let squeezed: Stroke = s
        .iter()
        .map(|q| {
            let y = q.y / scale;
            let y = if y > 1.0 { 1.0 + (y - 1.0) * k } else if y < 0.0 { y * 1.08 } else { y };
            p(q.x, y * scale)
        })
        .collect();
    let dense = crate::geom::resample(&squeezed, step * 0.5);
    let mut v = crate::geom::simplify(&dense, 0.035 * scale);
    if v.len() < 2 {
        return squeezed;
    }
    // how early the next impulse starts, in medians of the previous one:
    // ~1.7 careful (almost stops at every target), ~0.8 hurried
    let q = 1.75 - 0.95 * lazy;
    // virtual targets lie outside the trace: push interior ones outwards so
    // the cut corners land back near the drawn shape
    let push = 0.55 * (1.75 - q).max(0.0);
    let orig = v.clone();
    for i in 1..v.len() - 1 {
        let mid = orig[i - 1].lerp(orig[i + 1], 0.5);
        // at a sharp cusp the push would throw a spike: cap it
        let mut off = orig[i].sub(mid).mul(push);
        let cap = 0.07 * scale;
        if off.len() > cap {
            off = off.norm().mul(cap);
        }
        v[i] = orig[i].add(off);
    }
    let mut comps = Vec::with_capacity(v.len());
    let mut t0 = 0.0;
    for w in v.windows(2) {
        let mut d = w[1].sub(w[0]);
        let len = d.len();
        if len < 1e-9 {
            continue;
        }
        // the hand never hits the target exactly
        let ang = 0.06 * mess * rng.gauss();
        let (sa, ca) = ang.sin_cos();
        let kl = 1.0 + 0.07 * mess * rng.gauss();
        d = p((d.x * ca - d.y * sa) * kl, (d.x * sa + d.y * ca) * kl);
        // bigger movements take longer, but much less than proportionally
        // (Fitts-like), so long strokes are fast and short ones careful
        let dur = 0.09 + 0.05 * (1.0 + len / (0.12 * scale)).log2();
        // ±15 % on the timing parameters is the range that Martín-Albo,
        // Plamondon & Vidal (2014) use to imitate one writer's own variation
        let sigma = 0.28 * (1.0 + 0.15 * mess * rng.s());
        let mu = dur.ln() - 0.5 + 0.15 * mess * rng.s();
        comps.push(Comp { d, t0, mu, sigma });
        let median = mu.exp();
        t0 += median * (q + 0.18 * mess * rng.gauss()).max(0.45);
    }
    if comps.is_empty() {
        return squeezed;
    }
    let last = comps.last().unwrap();
    let t_end = last.t0 + (last.mu + 3.2 * last.sigma).exp();
    let n = (comps.len() * 14).max(24);
    let mut out = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = t_end * i as f64 / n as f64;
        let mut pos = v[0];
        for c in &comps {
            pos = pos.add(c.d.mul(c.done(t)));
        }
        out.push(pos);
    }
    // the errors add up along the stroke; a writer partly corrects for it
    // while moving (so joins and multi-stroke letters still meet)
    let err = out.last().unwrap().sub(*orig.last().unwrap());
    // arc length measured on the uncorrected trace (measuring on corrected
    // points feeds the correction back into itself and diverges)
    let mut cum = Vec::with_capacity(out.len());
    let mut acc = 0.0;
    for i in 0..out.len() {
        if i > 0 {
            acc += out[i].dist(out[i - 1]);
        }
        cum.push(acc);
    }
    let total = acc.max(1e-9);
    for i in 0..out.len() {
        out[i] = out[i].sub(err.mul(0.8 * cum[i] / total));
    }
    // safety net: a stroke can never grow far beyond what was asked for
    let span = out.iter().fold(0.0f64, |m, q| m.max(q.dist(orig[0])));
    let limit = 3.0 * orig.windows(2).map(|w| w[0].dist(w[1])).sum::<f64>() + scale;
    if !span.is_finite() || span > limit {
        return squeezed;
    }
    let out = crate::geom::resample(&out, step);
    crate::geom::simplify(&out, 0.006 * scale)
}

fn tangent_end(s: &[P]) -> P {
    let n = s.len();
    let k = n.saturating_sub(3);
    s[n - 1].sub(s[k]).norm()
}

fn tangent_start(s: &[P]) -> P {
    let k = 2.min(s.len() - 1);
    s[k].sub(s[0]).norm()
}

/// Shape a single word (no spaces). `cursive=false` places letters separately
/// (used for formulas).
pub fn shape_word(font: &HandFont, word: &str, st: &HandStyle, rng: &mut Rng, cursive: bool, scale: f64) -> Shaped {
    let mess = st.mess;
    let mut x = 0.0;
    let mut out: Vec<Stroke> = Vec::new();
    let mut extras: Vec<Stroke> = Vec::new();
    let mut open: Option<Stroke> = None; // last main stroke, may still be joined
    let mut prev_join_out = false;
    // Numbers and Latin symbols (144, GaAs) carry facts: they are printed
    // carefully, as in formulas, even inside running text.
    let is_sym = |c: char| c.is_ascii_alphanumeric();
    let syms = word.chars().filter(|c| is_sym(*c)).count();
    let symbolic = syms > 0 && 2 * syms >= word.chars().filter(|c| c.is_alphanumeric()).count();
    // some words come out neat, some run together into waves
    let base = if cursive && !symbolic { st.lazy } else { st.lazy * 0.35 };
    let lazy = (base * (1.0 + 0.22 * mess * rng.gauss())).clamp(0.0, 1.25);
    let count = word.chars().filter(|c| c.is_alphabetic()).count();
    let mut idx = 0usize;
    let mut dr = Drift::default();
    dr.step(rng);
    let mut used: Vec<(char, usize)> = Vec::new();
    let spacing = if cursive { st.letter_spacing } else { st.letter_spacing + 0.1 };
    for c in word.chars() {
        if c == '~' {
            if let Some(cur) = open.take() {
                out.push(cur);
            }
            prev_join_out = false;
            x += st.word_spacing * scale;
            continue;
        }
        let Some(vars) = find_glyph(font, c) else {
            x += 0.5 * scale;
            continue;
        };
        // letters start a word with care and dissolve towards its middle
        let t = if count > 1 { idx as f64 / (count - 1) as f64 } else { 0.0 };
        let inside = idx > 0 && idx + 1 < count;
        let careful = !cursive || is_sym(c);
        let p_fast = if careful { 0.0 } else { lazy * if inside { 0.5 } else if idx == 0 { 0.1 } else { 0.35 } };
        let want_fast = rng.f() < p_fast;
        let prev = used.iter().rev().find(|(k, _)| *k == c).map(|(_, i)| *i);
        let mut opts: Vec<usize> = (0..vars.len()).filter(|&i| vars[i].fast == want_fast).collect();
        if opts.is_empty() {
            opts = (0..vars.len()).filter(|&i| cursive || !vars[i].fast).collect();
        }
        // the same shape twice in a word only if there is no other
        if opts.len() > 1 {
            opts.retain(|&i| Some(i) != prev);
        }
        let vi = opts[rng.pick(opts.len())];
        used.push((c, vi));
        let g = &vars[vi];
        dr.step(rng);
        let long = ((count as f64 - 3.0) / 6.0).clamp(0.0, 1.0);
        let tall = if cursive && c.is_lowercase() { 1.0 + mess * (0.08 - 0.2 * long * t) } else { 1.0 };
        if c.is_alphabetic() {
            idx += 1;
        }
        let wide = if !careful { st.width } else { 1.0 + (st.width - 1.0) * 0.4 };
        let inst = instance(g, rng, if careful { mess * 0.55 } else { mess }, scale, wide, x, &dr, tall);
        let k_adv = inst.k;
        let can_join = cursive && st.join && prev_join_out && inst.join_in && open.is_some() && !inst.mains.is_empty();
        let mut mains = inst.mains.into_iter();
        if can_join {
            let first = mains.next().unwrap();
            let mut cur = open.take().unwrap();
            let a = *cur.last().unwrap();
            let b = first[0];
            let d = a.dist(b);
            if d < 2.2 * scale {
                if d > 0.02 {
                    let k = (d * 1.1).max(0.15 * scale);
                    // letters that start high (а, о, с, д…) are entered with a
                    // sharp turn, like a real pen does — no loop that reads as "е"
                    let tb = if b.y > 0.55 * scale { b.sub(a).norm().mul(k * 0.6) } else { tangent_start(&first).mul(k) };
                    let conn = hermite(a, tangent_end(&cur).mul(k * 0.8), b, tb, 8);
                    cur.extend(conn.into_iter().skip(1));
                }
                cur.extend(first.into_iter().skip(1));
                open = Some(cur);
            } else {
                out.push(cur);
                open = Some(first);
            }
        } else if let Some(cur) = open.take() {
            out.push(cur);
        }
        for m in mains {
            if let Some(cur) = open.take() {
                out.push(cur);
            }
            open = Some(m);
        }
        extras.extend(inst.extras);
        prev_join_out = g.join_out;
        x += g.adv * wide * k_adv * scale + spacing * scale + 0.05 * mess * rng.gauss() * scale;
    }
    if let Some(cur) = open.take() {
        out.push(cur);
    }
    // every main stroke is re-written by the hand model; formulas are
    // written more carefully than running text
    for s in out.iter_mut() {
        if s.len() > 2 {
            *s = hand_pen(s, lazy, mess, scale, rng);
        }
    }
    // Humans add dots and bars after finishing the word.
    out.extend(extras);
    let width = (x - spacing * scale).max(0.0);
    Shaped { strokes: out, width, asc: 0.0, desc: 0.0 }.finish()
}

/// Apply slant (shear around baseline) to a shaped piece.
pub fn slant(s: &mut Shaped, deg: f64) {
    let k = deg.to_radians().tan();
    let t = Affine::shear_x(k);
    for st in &mut s.strokes {
        *st = t.apply_stroke(st);
    }
}

/// Shape a run of text (with spaces) on one baseline. Returns width in units.
pub fn shape_text(font: &HandFont, text: &str, st: &HandStyle, rng: &mut Rng, scale: f64) -> Shaped {
    let mut acc = Shaped::default();
    let mut x = 0.0;
    let mut first = true;
    for w in text.split_whitespace() {
        if !first {
            x += st.word_spacing * scale * (1.0 + 0.15 * st.mess * rng.gauss());
        }
        first = false;
        let mut s = shape_word(font, w, st, rng, true, scale);
        slant(&mut s, font.slant_deg + st.slant_add_deg + 1.3 * st.mess * rng.gauss());
        acc.append(&s, x, 0.0);
        x += s.width;
    }
    acc.width = x;
    acc
}
