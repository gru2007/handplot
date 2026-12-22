//! SVG → pen strokes. Lets another AI (or any editor) draw schematics,
//! graphs and diagrams as ordinary SVG; they come out as figure commands, so
//! the plotter draws them with the same slightly unsteady hand as the rest,
//! and SVG `<text>` is written in the user's handwriting.
//!
//! Supported: `svg` (viewBox), `g`, `path` (M L H V C S Q T A Z, absolute and
//! relative), `line`, `polyline`, `polygon`, `rect`, `circle`, `ellipse`,
//! `text`/`tspan`, `transform` (matrix, translate, scale, rotate, skewX/Y),
//! `stroke-dasharray` (dashed), `marker-end` / `marker-start` (arrow heads),
//! small filled circles (dots). Fills are drawn as outlines; images and
//! gradients are ignored (a pen cannot paint).

use crate::geom::{p, P};

#[derive(Clone, Copy, Debug)]
struct M([f64; 6]); // a c e / b d f

impl M {
    const ID: M = M([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    fn mul(self, o: M) -> M {
        let [a, b, c, d, e, f] = self.0;
        let [a2, b2, c2, d2, e2, f2] = o.0;
        M([a * a2 + c * b2, b * a2 + d * b2, a * c2 + c * d2, b * c2 + d * d2, a * e2 + c * f2 + e, b * e2 + d * f2 + f])
    }
    fn ap(self, q: P) -> P {
        let [a, b, c, d, e, f] = self.0;
        p(a * q.x + c * q.y + e, b * q.x + d * q.y + f)
    }
    fn scale(self) -> f64 {
        let [a, b, c, d, ..] = self.0;
        ((a * d - b * c).abs()).sqrt()
    }
}

fn nums(s: &str) -> Vec<f64> {
    // numbers in SVG lists may be glued: "1-2", "0.5.5", "1e-3"
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_ascii_digit() || c == '-' || c == '+' || c == '.' {
            let st = i;
            i += 1;
            let mut dot = c == '.';
            while i < b.len() {
                let c2 = b[i] as char;
                if c2.is_ascii_digit() {
                    i += 1;
                } else if c2 == '.' && !dot {
                    dot = true;
                    i += 1;
                } else if (c2 == 'e' || c2 == 'E') && i + 1 < b.len() {
                    i += 1;
                    if b[i] == b'-' || b[i] == b'+' {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            if let Ok(v) = s[st..i].parse() {
                out.push(v);
            }
        } else {
            i += 1;
        }
    }
    out
}

fn parse_transform(s: &str) -> M {
    let mut m = M::ID;
    let mut rest = s;
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let Some(close) = rest[open..].find(')') else { break };
        let v = nums(&rest[open + 1..open + close]);
        let t = match (name, v.len()) {
            ("matrix", 6) => M([v[0], v[1], v[2], v[3], v[4], v[5]]),
            ("translate", 1) => M([1.0, 0.0, 0.0, 1.0, v[0], 0.0]),
            ("translate", 2) => M([1.0, 0.0, 0.0, 1.0, v[0], v[1]]),
            ("scale", 1) => M([v[0], 0.0, 0.0, v[0], 0.0, 0.0]),
            ("scale", 2) => M([v[0], 0.0, 0.0, v[1], 0.0, 0.0]),
            ("rotate", n) if n == 1 || n == 3 => {
                let (s, c) = v[0].to_radians().sin_cos();
                let r = M([c, s, -s, c, 0.0, 0.0]);
                if n == 3 {
                    M([1.0, 0.0, 0.0, 1.0, v[1], v[2]]).mul(r).mul(M([1.0, 0.0, 0.0, 1.0, -v[1], -v[2]]))
                } else {
                    r
                }
            }
            ("skewX", 1) => M([1.0, 0.0, v[0].to_radians().tan(), 1.0, 0.0, 0.0]),
            ("skewY", 1) => M([1.0, v[0].to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
            _ => M::ID,
        };
        m = m.mul(t);
        rest = &rest[open + close + 1..];
    }
    m
}

fn cubic(a: P, b: P, c: P, d: P, out: &mut Vec<P>) {
    let n = ((a.dist(b) + b.dist(c) + c.dist(d)) / 1.5).clamp(6.0, 60.0) as usize;
    for i in 1..=n {
        let t = i as f64 / n as f64;
        let u = 1.0 - t;
        out.push(p(
            u * u * u * a.x + 3.0 * u * u * t * b.x + 3.0 * u * t * t * c.x + t * t * t * d.x,
            u * u * u * a.y + 3.0 * u * u * t * b.y + 3.0 * u * t * t * c.y + t * t * t * d.y,
        ));
    }
}

fn arc_to(p0: P, rx: f64, ry: f64, phi_deg: f64, large: bool, sweep: bool, p1: P, out: &mut Vec<P>) {
    // SVG endpoint → center parameterisation (SVG spec, appendix F.6)
    if rx.abs() < 1e-9 || ry.abs() < 1e-9 {
        out.push(p1);
        return;
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    let (s, c) = phi_deg.to_radians().sin_cos();
    let dx = (p0.x - p1.x) / 2.0;
    let dy = (p0.y - p1.y) / 2.0;
    let x1 = c * dx + s * dy;
    let y1 = -s * dx + c * dy;
    let lam = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry);
    if lam > 1.0 {
        rx *= lam.sqrt();
        ry *= lam.sqrt();
    }
    let num = (rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1).max(0.0);
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut k = if den > 0.0 { (num / den).sqrt() } else { 0.0 };
    if large == sweep {
        k = -k;
    }
    let cx1 = k * rx * y1 / ry;
    let cy1 = -k * ry * x1 / rx;
    let cx = c * cx1 - s * cy1 + (p0.x + p1.x) / 2.0;
    let cy = s * cx1 + c * cy1 + (p0.y + p1.y) / 2.0;
    let ang = |ux: f64, uy: f64, vx: f64, vy: f64| {
        let a = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        a
    };
    let t1 = ang(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut dt = ang((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    if !sweep && dt > 0.0 {
        dt -= std::f64::consts::TAU;
    } else if sweep && dt < 0.0 {
        dt += std::f64::consts::TAU;
    }
    let n = ((dt.abs() * rx.max(ry)) / 1.0).clamp(6.0, 90.0) as usize;
    for i in 1..=n {
        let t = t1 + dt * i as f64 / n as f64;
        let (st, ct) = t.sin_cos();
        out.push(p(cx + c * rx * ct - s * ry * st, cy + s * rx * ct + c * ry * st));
    }
}

/// Path data → list of polylines (subpaths), plus whether each is closed.
fn path_d(d: &str) -> Vec<(Vec<P>, bool)> {
    let mut toks: Vec<(char, Vec<f64>)> = Vec::new();
    let mut cur = String::new();
    let mut cmd = None;
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() && ch != 'e' && ch != 'E' {
            if let Some(c) = cmd {
                toks.push((c, nums(&cur)));
            }
            cmd = Some(ch);
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    if let Some(c) = cmd {
        toks.push((c, nums(&cur)));
    }
    let mut subs: Vec<(Vec<P>, bool)> = Vec::new();
    let mut pts: Vec<P> = Vec::new();
    let mut pos = p(0.0, 0.0);
    let mut start = pos;
    let mut last_ctrl: Option<P> = None;
    let mut last_q: Option<P> = None;
    let flush = |pts: &mut Vec<P>, subs: &mut Vec<(Vec<P>, bool)>, closed: bool| {
        if pts.len() > 1 {
            subs.push((std::mem::take(pts), closed));
        } else {
            pts.clear();
        }
    };
    for (c, v) in toks {
        let rel = c.is_ascii_lowercase();
        let base = |pos: P| if rel { pos } else { p(0.0, 0.0) };
        match c.to_ascii_uppercase() {
            'M' => {
                for (k, w) in v.chunks(2).enumerate() {
                    if w.len() < 2 {
                        break;
                    }
                    let q = base(pos).add(p(w[0], w[1]));
                    if k == 0 {
                        flush(&mut pts, &mut subs, false);
                        start = q;
                    }
                    pts.push(q);
                    pos = q;
                }
                last_ctrl = None;
                last_q = None;
            }
            'L' => {
                for w in v.chunks(2) {
                    if w.len() < 2 {
                        break;
                    }
                    pos = base(pos).add(p(w[0], w[1]));
                    if pts.is_empty() {
                        pts.push(start);
                    }
                    pts.push(pos);
                }
                last_ctrl = None;
                last_q = None;
            }
            'H' => {
                for x in v {
                    pos = p(if rel { pos.x + x } else { x }, pos.y);
                    if pts.is_empty() {
                        pts.push(start);
                    }
                    pts.push(pos);
                }
                last_ctrl = None;
                last_q = None;
            }
            'V' => {
                for y in v {
                    pos = p(pos.x, if rel { pos.y + y } else { y });
                    if pts.is_empty() {
                        pts.push(start);
                    }
                    pts.push(pos);
                }
                last_ctrl = None;
                last_q = None;
            }
            'C' => {
                for w in v.chunks(6) {
                    if w.len() < 6 {
                        break;
                    }
                    let b = base(pos);
                    let (c1, c2, e) = (b.add(p(w[0], w[1])), b.add(p(w[2], w[3])), b.add(p(w[4], w[5])));
                    if pts.is_empty() {
                        pts.push(pos);
                    }
                    cubic(pos, c1, c2, e, &mut pts);
                    last_ctrl = Some(c2);
                    pos = e;
                }
                last_q = None;
            }
            'S' => {
                for w in v.chunks(4) {
                    if w.len() < 4 {
                        break;
                    }
                    let b = base(pos);
                    let c1 = last_ctrl.map(|lc| pos.add(pos.sub(lc))).unwrap_or(pos);
                    let (c2, e) = (b.add(p(w[0], w[1])), b.add(p(w[2], w[3])));
                    if pts.is_empty() {
                        pts.push(pos);
                    }
                    cubic(pos, c1, c2, e, &mut pts);
                    last_ctrl = Some(c2);
                    pos = e;
                }
                last_q = None;
            }
            'Q' | 'T' => {
                let step = if c.to_ascii_uppercase() == 'Q' { 4 } else { 2 };
                for w in v.chunks(step) {
                    if w.len() < step {
                        break;
                    }
                    let b = base(pos);
                    let (q, e) = if step == 4 {
                        (b.add(p(w[0], w[1])), b.add(p(w[2], w[3])))
                    } else {
                        (last_q.map(|lq| pos.add(pos.sub(lq))).unwrap_or(pos), b.add(p(w[0], w[1])))
                    };
                    let c1 = pos.add(q.sub(pos).mul(2.0 / 3.0));
                    let c2 = e.add(q.sub(e).mul(2.0 / 3.0));
                    if pts.is_empty() {
                        pts.push(pos);
                    }
                    cubic(pos, c1, c2, e, &mut pts);
                    last_q = Some(q);
                    pos = e;
                }
                last_ctrl = None;
            }
            'A' => {
                for w in v.chunks(7) {
                    if w.len() < 7 {
                        break;
                    }
                    let e = base(pos).add(p(w[5], w[6]));
                    if pts.is_empty() {
                        pts.push(pos);
                    }
                    arc_to(pos, w[0], w[1], w[2], w[3] != 0.0, w[4] != 0.0, e, &mut pts);
                    pos = e;
                }
                last_ctrl = None;
                last_q = None;
            }
            'Z' => {
                if !pts.is_empty() {
                    pts.push(start);
                }
                flush(&mut pts, &mut subs, true);
                pos = start;
                last_ctrl = None;
                last_q = None;
            }
            _ => {}
        }
    }
    flush(&mut pts, &mut subs, false);
    subs
}

enum Item {
    Line { pts: Vec<P>, dash: bool, arrow_end: bool, arrow_start: bool },
    Dot { c: P, r: f64, outline: Vec<P> },
    Text { at: P, size: f64, anchor: char, text: String },
}

fn attr<'a>(n: &roxmltree::Node<'a, 'a>, name: &str) -> Option<String> {
    if let Some(v) = n.attribute(name) {
        return Some(v.to_string());
    }
    // style="stroke-dasharray: 4 2; …"
    n.attribute("style").and_then(|st| {
        st.split(';').find_map(|kv| {
            let (k, v) = kv.split_once(':')?;
            (k.trim() == name).then(|| v.trim().to_string())
        })
    })
}

/// Attribute looked up on the element and its ancestors (inherited styles).
fn inherited(n: &roxmltree::Node, name: &str) -> Option<String> {
    let mut cur = Some(*n);
    while let Some(c) = cur {
        if let Some(v) = attr(&c, name) {
            return Some(v);
        }
        cur = c.parent_element();
    }
    None
}

fn len_attr(n: &roxmltree::Node, name: &str) -> f64 {
    n.attribute(name).and_then(|v| nums(v).first().copied()).unwrap_or(0.0)
}

fn walk(n: roxmltree::Node, m: M, items: &mut Vec<Item>) {
    let m = match n.attribute("transform") {
        Some(t) => m.mul(parse_transform(t)),
        None => m,
    };
    if !n.is_element() {
        return;
    }
    if inherited(&n, "display").as_deref() == Some("none") || inherited(&n, "visibility").as_deref() == Some("hidden") {
        return;
    }
    let tag = n.tag_name().name();
    match tag {
        "defs" | "marker" | "clipPath" | "mask" | "pattern" | "symbol" | "style" | "title" | "desc" | "metadata" | "image" | "linearGradient" | "radialGradient" => return,
        _ => {}
    }
    let dash = inherited(&n, "stroke-dasharray").map(|d| d != "none" && !nums(&d).is_empty()).unwrap_or(false);
    let arrow_end = attr(&n, "marker-end").map(|v| v != "none").unwrap_or(false);
    let arrow_start = attr(&n, "marker-start").map(|v| v != "none").unwrap_or(false);
    let filled = inherited(&n, "fill").map(|f| f != "none" && f != "transparent").unwrap_or(true);
    let stroked = inherited(&n, "stroke").map(|s| s != "none").unwrap_or(false);
    let mut push_line = |pts: Vec<P>, items: &mut Vec<Item>| {
        if pts.len() > 1 {
            items.push(Item::Line { pts: pts.into_iter().map(|q| m.ap(q)).collect(), dash, arrow_end, arrow_start });
        }
    };
    match tag {
        "path" => {
            if let Some(d) = n.attribute("d") {
                for (pts, _) in path_d(d) {
                    push_line(pts, items);
                }
            }
        }
        "line" => push_line(vec![p(len_attr(&n, "x1"), len_attr(&n, "y1")), p(len_attr(&n, "x2"), len_attr(&n, "y2"))], items),
        "polyline" | "polygon" => {
            let v = nums(n.attribute("points").unwrap_or(""));
            let mut pts: Vec<P> = v.chunks(2).filter(|w| w.len() == 2).map(|w| p(w[0], w[1])).collect();
            if tag == "polygon" && !pts.is_empty() {
                pts.push(pts[0]);
            }
            push_line(pts, items);
        }
        "rect" => {
            let (x, y, w, h) = (len_attr(&n, "x"), len_attr(&n, "y"), len_attr(&n, "width"), len_attr(&n, "height"));
            if w > 0.0 && h > 0.0 {
                push_line(vec![p(x, y), p(x + w, y), p(x + w, y + h), p(x, y + h), p(x, y)], items);
            }
        }
        "circle" | "ellipse" => {
            let (cx, cy) = (len_attr(&n, "cx"), len_attr(&n, "cy"));
            let (rx, ry) = if tag == "circle" {
                let r = len_attr(&n, "r");
                (r, r)
            } else {
                (len_attr(&n, "rx"), len_attr(&n, "ry"))
            };
            let k = 48;
            let pts: Vec<P> = (0..=k)
                .map(|i| {
                    let a = i as f64 / k as f64 * std::f64::consts::TAU;
                    p(cx + rx * a.cos(), cy + ry * a.sin())
                })
                .collect();
            let r = rx.max(ry) * m.scale();
            if filled && !stroked && r > 0.0 {
                // filled without outline: a dot (wire junction) if it ends up
                // small on paper, otherwise its outline
                items.push(Item::Dot { c: m.ap(p(cx, cy)), r, outline: pts.into_iter().map(|q| m.ap(q)).collect() });
                return;
            }
            push_line(pts, items);
        }
        "text" => {
            let text: String = n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect::<Vec<_>>().join("").split_whitespace().collect::<Vec<_>>().join(" ");
            if text.is_empty() {
                return;
            }
            let x = n.attribute("x").map(|v| nums(v).first().copied().unwrap_or(0.0)).unwrap_or(0.0);
            let y = n.attribute("y").map(|v| nums(v).first().copied().unwrap_or(0.0)).unwrap_or(0.0);
            let size = inherited(&n, "font-size").and_then(|v| nums(&v).first().copied()).unwrap_or(16.0) * m.scale();
            let anchor = match inherited(&n, "text-anchor").as_deref() {
                Some("middle") => 'c',
                Some("end") => 'r',
                _ => 'l',
            };
            items.push(Item::Text { at: m.ap(p(x, y)), size, anchor, text });
            return;
        }
        _ => {}
    }
    for c in n.children() {
        walk(c, m, items);
    }
}

/// Convert an SVG into figure commands (`path`, `dot`, `text`), scaled to fit
/// `max_w` × `max_h` mm. Returns (commands, height mm actually used).
pub fn svg_to_figure(svg: &str, max_w: f64, max_h: f64, xh_mm: f64) -> Result<(Vec<String>, f64), String> {
    let doc = roxmltree::Document::parse(svg).map_err(|e| format!("SVG не читается: {e}"))?;
    let root = doc.root_element();
    let mut items = Vec::new();
    walk(root, M::ID, &mut items);
    if items.is_empty() {
        return Err("в SVG нет линий и подписей".into());
    }
    // extent: viewBox if given, otherwise the drawing itself
    let (vx, vy, vw, vh) = match root.attribute("viewBox").map(nums) {
        Some(v) if v.len() == 4 && v[2] > 0.0 && v[3] > 0.0 => (v[0], v[1], v[2], v[3]),
        _ => {
            let mut mn = p(f64::MAX, f64::MAX);
            let mut mx = p(f64::MIN, f64::MIN);
            let mut grow = |q: P| {
                mn = p(mn.x.min(q.x), mn.y.min(q.y));
                mx = p(mx.x.max(q.x), mx.y.max(q.y));
            };
            for it in &items {
                match it {
                    Item::Line { pts, .. } => pts.iter().for_each(|q| grow(*q)),
                    Item::Dot { c, .. } => grow(*c),
                    Item::Text { at, size, .. } => {
                        grow(*at);
                        grow(p(at.x, at.y - size));
                    }
                }
            }
            (mn.x, mn.y, (mx.x - mn.x).max(1.0), (mx.y - mn.y).max(1.0))
        }
    };
    let k = (max_w / vw).min(max_h / vh);
    let h = vh * k;
    let x0 = (max_w - vw * k) / 2.0; // centred in the text column
    let tr = |q: P| p(x0 + (q.x - vx) * k, h - (q.y - vy) * k);
    let f = |v: f64| format!("{v:.2}");
    let mut out = Vec::new();
    for it in items {
        match it {
            Item::Line { pts, dash, arrow_end, arrow_start } => {
                let mut pts: Vec<P> = pts.into_iter().map(tr).collect();
                pts.dedup_by(|a, b| a.dist(*b) < 0.05);
                if pts.len() < 2 {
                    continue;
                }
                let mut s = String::from("path");
                for q in &pts {
                    s += &format!(" {} {}", f(q.x), f(q.y));
                }
                if dash {
                    s += " dash";
                }
                match (arrow_start, arrow_end) {
                    (true, true) => s += " <->",
                    (false, true) => s += " ->",
                    (true, false) => s += " <-",
                    _ => {}
                }
                out.push(s);
            }
            Item::Dot { c, r, outline } => {
                if r * k > 2.0 {
                    let mut s = String::from("path");
                    for q in outline.into_iter().map(tr) {
                        s += &format!(" {} {}", f(q.x), f(q.y));
                    }
                    out.push(s);
                    continue;
                }
                let c = tr(c);
                out.push(format!("dot {} {} {}", f(c.x), f(c.y), f((r * k).clamp(0.3, 1.2))));
            }
            Item::Text { at, size, anchor, text } => {
                let a = tr(at);
                // SVG font-size ≈ cap height × 1.4; our x-height ≈ font-size × 0.5
                let s = ((size * k * 0.5) / xh_mm).clamp(0.45, 1.6);
                out.push(format!("text {} {} {anchor} s={:.2} {}", f(a.x), f(a.y), s, text));
            }
        }
    }
    Ok((out, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circuit_svg() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100">
          <defs><marker id="a"><path d="M0,0 L10,5 L0,10z"/></marker></defs>
          <g stroke="black" fill="none" transform="translate(10,10)">
            <path d="M0 40 H40 m0 -10 v20 M50 30 v20 M50 40 h40 a10 10 0 1 1 20 0 c10 0 20 10 30 0"/>
            <rect x="140" y="30" width="30" height="20" stroke-dasharray="4 2"/>
            <line x1="0" y1="70" x2="170" y2="70" marker-end="url(#a)"/>
            <circle cx="40" cy="40" r="2" fill="black" stroke="none"/>
            <text x="85" y="20" font-size="10" text-anchor="middle">R<tspan>1</tspan></text>
          </g></svg>"##;
        let (cmds, h) = svg_to_figure(svg, 120.0, 80.0, 2.8).unwrap();
        assert!((h - 60.0).abs() < 1e-6, "{h}");
        assert!(cmds.iter().any(|c| c.starts_with("path") && c.ends_with("dash")));
        assert!(cmds.iter().any(|c| c.ends_with(" ->")));
        assert!(cmds.iter().any(|c| c.starts_with("dot")));
        assert!(cmds.iter().any(|c| c.starts_with("text") && c.ends_with("R1")), "{cmds:?}");
        // the marker shape in <defs> must not be drawn
        assert_eq!(cmds.iter().filter(|c| c.starts_with("path")).count(), 4 + 1 + 1, "{cmds:#?}");
    }
}
