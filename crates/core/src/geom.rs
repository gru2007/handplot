//! Basic 2D geometry: points, strokes, affine transforms, splines.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct P {
    pub x: f64,
    pub y: f64,
}

pub const fn p(x: f64, y: f64) -> P {
    P { x, y }
}

impl P {
    pub fn add(self, o: P) -> P {
        p(self.x + o.x, self.y + o.y)
    }
    pub fn sub(self, o: P) -> P {
        p(self.x - o.x, self.y - o.y)
    }
    pub fn mul(self, k: f64) -> P {
        p(self.x * k, self.y * k)
    }
    pub fn len(self) -> f64 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
    pub fn dist(self, o: P) -> f64 {
        self.sub(o).len()
    }
    pub fn norm(self) -> P {
        let l = self.len();
        if l < 1e-12 {
            p(0.0, 0.0)
        } else {
            self.mul(1.0 / l)
        }
    }
    pub fn perp(self) -> P {
        p(-self.y, self.x)
    }
    pub fn lerp(self, o: P, t: f64) -> P {
        p(self.x + (o.x - self.x) * t, self.y + (o.y - self.y) * t)
    }
}

/// A continuous pen-down path (polyline), in whatever unit the context uses.
pub type Stroke = Vec<P>;

/// 2x3 affine transform: x' = a*x + b*y + c ; y' = d*x + e*y + f
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Default for Affine {
    fn default() -> Self {
        Affine::IDENTITY
    }
}

impl Affine {
    pub const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 0.0, e: 1.0, f: 0.0 };
    pub fn translate(x: f64, y: f64) -> Affine {
        Affine { c: x, f: y, ..Affine::IDENTITY }
    }
    pub fn scale(sx: f64, sy: f64) -> Affine {
        Affine { a: sx, e: sy, ..Affine::IDENTITY }
    }
    pub fn rotate(rad: f64) -> Affine {
        let (s, c) = rad.sin_cos();
        Affine { a: c, b: -s, c: 0.0, d: s, e: c, f: 0.0 }
    }
    /// Shear in x proportional to y (italic slant). `k` = tan(angle).
    pub fn shear_x(k: f64) -> Affine {
        Affine { b: k, ..Affine::IDENTITY }
    }
    /// self ∘ other  (apply `other` first, then `self`)
    pub fn then(self, after: Affine) -> Affine {
        after.compose(self)
    }
    pub fn compose(self, o: Affine) -> Affine {
        // self * o
        Affine {
            a: self.a * o.a + self.b * o.d,
            b: self.a * o.b + self.b * o.e,
            c: self.a * o.c + self.b * o.f + self.c,
            d: self.d * o.a + self.e * o.d,
            e: self.d * o.b + self.e * o.e,
            f: self.d * o.c + self.e * o.f + self.f,
        }
    }
    pub fn apply(&self, q: P) -> P {
        p(self.a * q.x + self.b * q.y + self.c, self.d * q.x + self.e * q.y + self.f)
    }
    pub fn apply_stroke(&self, s: &[P]) -> Stroke {
        s.iter().map(|q| self.apply(*q)).collect()
    }
    pub fn invert(&self) -> Option<Affine> {
        let det = self.a * self.e - self.b * self.d;
        if det.abs() < 1e-12 {
            return None;
        }
        let ia = self.e / det;
        let ib = -self.b / det;
        let id = -self.d / det;
        let ie = self.a / det;
        Some(Affine {
            a: ia,
            b: ib,
            c: -(ia * self.c + ib * self.f),
            d: id,
            e: ie,
            f: -(id * self.c + ie * self.f),
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BBox {
    pub min: P,
    pub max: P,
}

impl BBox {
    pub fn empty() -> BBox {
        BBox { min: p(f64::INFINITY, f64::INFINITY), max: p(f64::NEG_INFINITY, f64::NEG_INFINITY) }
    }
    pub fn add(&mut self, q: P) {
        self.min.x = self.min.x.min(q.x);
        self.min.y = self.min.y.min(q.y);
        self.max.x = self.max.x.max(q.x);
        self.max.y = self.max.y.max(q.y);
    }
    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x
    }
    pub fn of(strokes: &[Stroke]) -> BBox {
        let mut b = BBox::empty();
        for s in strokes {
            for q in s {
                b.add(*q);
            }
        }
        b
    }
    pub fn w(&self) -> f64 {
        if self.is_empty() { 0.0 } else { self.max.x - self.min.x }
    }
    pub fn h(&self) -> f64 {
        if self.is_empty() { 0.0 } else { self.max.y - self.min.y }
    }
}

/// Centripetal Catmull-Rom through `pts`, `n` samples per segment.
pub fn catmull_rom(pts: &[P], n: usize) -> Stroke {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(pts.len() * n);
    let m = pts.len();
    for i in 0..m - 1 {
        let p0 = if i == 0 { pts[0].add(pts[0].sub(pts[1])) } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < m { pts[i + 2] } else { p2.add(p2.sub(p1)) };
        let t0 = 0.0;
        let t1 = t0 + p0.dist(p1).sqrt().max(1e-4);
        let t2 = t1 + p1.dist(p2).sqrt().max(1e-4);
        let t3 = t2 + p2.dist(p3).sqrt().max(1e-4);
        for k in 0..n {
            let t = t1 + (t2 - t1) * (k as f64) / (n as f64);
            let a1 = p0.mul((t1 - t) / (t1 - t0)).add(p1.mul((t - t0) / (t1 - t0)));
            let a2 = p1.mul((t2 - t) / (t2 - t1)).add(p2.mul((t - t1) / (t2 - t1)));
            let a3 = p2.mul((t3 - t) / (t3 - t2)).add(p3.mul((t - t2) / (t3 - t2)));
            let b1 = a1.mul((t2 - t) / (t2 - t0)).add(a2.mul((t - t0) / (t2 - t0)));
            let b2 = a2.mul((t3 - t) / (t3 - t1)).add(a3.mul((t - t1) / (t3 - t1)));
            out.push(b1.mul((t2 - t) / (t2 - t1)).add(b2.mul((t - t1) / (t2 - t1))));
        }
    }
    out.push(*pts.last().unwrap());
    out
}

/// Cubic Hermite between a (tangent ta) and b (tangent tb).
pub fn hermite(a: P, ta: P, b: P, tb: P, n: usize) -> Stroke {
    (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            a.mul(h00).add(ta.mul(h10)).add(b.mul(h01)).add(tb.mul(h11))
        })
        .collect()
}

pub fn stroke_len(s: &[P]) -> f64 {
    s.windows(2).map(|w| w[0].dist(w[1])).sum()
}

/// Resample a polyline to (approximately) equal spacing `step`.
pub fn resample(s: &[P], step: f64) -> Stroke {
    if s.len() < 2 || !(step > 0.0) {
        return s.to_vec();
    }
    // never produce absurd point counts (bad input must not eat the RAM)
    let total: f64 = s.windows(2).map(|w| w[0].dist(w[1])).filter(|l| l.is_finite()).sum();
    let step = step.max(total / 200_000.0);
    let mut out = vec![s[0]];
    let mut carry = 0.0;
    for w in s.windows(2) {
        let (a, b) = (w[0], w[1]);
        let l = a.dist(b);
        if !(l >= 1e-12) || !l.is_finite() {
            continue;
        }
        let mut t = step - carry;
        while t <= l {
            out.push(a.lerp(b, t / l));
            t += step;
        }
        carry = l - (t - step);
    }
    let last = *s.last().unwrap();
    if out.last().unwrap().dist(last) > 1e-9 {
        out.push(last);
    }
    out
}

/// Ramer–Douglas–Peucker simplification.
pub fn simplify(s: &[P], eps: f64) -> Stroke {
    if s.len() < 3 {
        return s.to_vec();
    }
    let mut keep = vec![false; s.len()];
    keep[0] = true;
    keep[s.len() - 1] = true;
    let mut stack = vec![(0usize, s.len() - 1)];
    while let Some((i, j)) = stack.pop() {
        let (a, b) = (s[i], s[j]);
        let ab = b.sub(a);
        let l = ab.len();
        let mut best = (0.0, 0usize);
        for k in i + 1..j {
            let d = if l < 1e-12 {
                s[k].dist(a)
            } else {
                (ab.x * (a.y - s[k].y) - ab.y * (a.x - s[k].x)).abs() / l
            };
            if d > best.0 {
                best = (d, k);
            }
        }
        if best.0 > eps {
            keep[best.1] = true;
            stack.push((i, best.1));
            stack.push((best.1, j));
        }
    }
    s.iter().zip(keep).filter(|(_, k)| *k).map(|(q, _)| *q).collect()
}

/// Points on an ellipse arc. Angles in degrees, counter-clockwise (y up).
pub fn arc(cx: f64, cy: f64, rx: f64, ry: f64, a0: f64, sweep: f64, n: usize) -> Stroke {
    (0..=n)
        .map(|i| {
            let a = (a0 + sweep * i as f64 / n as f64).to_radians();
            p(cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect()
}

/// Split a polyline into dashes.
pub fn dashed(s: &[P], dash: f64, gap: f64) -> Vec<Stroke> {
    let r = resample(s, (dash.min(gap) / 4.0).max(0.05));
    let mut out = Vec::new();
    let mut cur: Stroke = Vec::new();
    let mut acc = 0.0;
    let mut on = true;
    for w in r.windows(2) {
        let l = w[0].dist(w[1]);
        if on {
            if cur.is_empty() {
                cur.push(w[0]);
            }
            cur.push(w[1]);
        }
        acc += l;
        let lim = if on { dash } else { gap };
        if acc >= lim {
            acc = 0.0;
            if on && cur.len() > 1 {
                out.push(std::mem::take(&mut cur));
            }
            cur.clear();
            on = !on;
        }
    }
    if on && cur.len() > 1 {
        out.push(cur);
    }
    out
}
