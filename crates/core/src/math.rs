//! Tiny TeX-like formula layout written by hand: fractions, indices,
//! square roots, Greek letters. Input examples:
//!   `i = \frac{dq}{dt} = I = const`
//!   `\sigma = \sigma_n + \sigma_p`
//!   `L_n = \sqrt{D_n \tau_n}`

use crate::font::HandFont;
use crate::geom::{p, Stroke};
use crate::rng::Rng;
use crate::text::{shape_text, shape_word, slant, HandStyle, Shaped};

#[derive(Debug, Clone)]
enum Node {
    Ch(char),
    Group(Vec<Node>),
    Frac(Box<Node>, Box<Node>),
    Sqrt(Box<Node>),
    Script { base: Box<Node>, sub: Option<Box<Node>>, sup: Option<Box<Node>> },
    Text(String),
    Space(f64),
    Over(Box<Node>),
    /// ∫ ∑ ∏ — written tall, limits above and below
    BigOp(char),
}

fn cmd_char(name: &str) -> Option<char> {
    Some(match name {
        "sigma" => 'σ',
        "rho" => 'ρ',
        "mu" => 'μ',
        "tau" => 'τ',
        "Delta" => 'Δ',
        "partial" => '∂',
        "Phi" | "phi" | "varphi" => 'Φ',
        "infty" => '∞',
        "pi" => 'π',
        "lambda" => 'λ',
        "alpha" => 'α',
        "epsilon" | "varepsilon" => 'ε',
        "omega" => 'ω',
        "Omega" => 'Ω',
        "eta" => 'η',
        "cdot" => '·',
        "times" => '×',
        "to" | "rightarrow" => '→',
        "le" | "leq" => '≤',
        "ge" | "geq" => '≥',
        "pm" => '±',
        "approx" => '≈',
        "lbrace" => '{',
        "rbrace" => '}',
        _ => return None,
    })
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn seq(&mut self, close: Option<char>) -> Vec<Node> {
        let mut out: Vec<Node> = Vec::new();
        while let Some(c) = self.peek() {
            if Some(c) == close {
                self.i += 1;
                break;
            }
            match c {
                '_' | '^' => {
                    self.i += 1;
                    let arg = self.atom();
                    let base = out.pop().unwrap_or(Node::Group(vec![]));
                    let (b, mut sub, mut sup) = match base {
                        Node::Script { base, sub, sup } => (base, sub, sup),
                        other => (Box::new(other), None, None),
                    };
                    if c == '_' {
                        sub = Some(Box::new(arg));
                    } else {
                        sup = Some(Box::new(arg));
                    }
                    out.push(Node::Script { base: b, sub, sup });
                }
                ' ' => {
                    self.i += 1;
                }
                _ => out.push(self.atom()),
            }
        }
        out
    }
    fn atom(&mut self) -> Node {
        let Some(c) = self.peek() else { return Node::Group(vec![]) };
        self.i += 1;
        match c {
            '{' => Node::Group(self.seq(Some('}'))),
            '\\' => {
                let mut name = String::new();
                while let Some(n) = self.peek() {
                    if n.is_alphabetic() {
                        name.push(n);
                        self.i += 1;
                    } else {
                        break;
                    }
                }
                if name.is_empty() {
                    let n = self.peek().unwrap_or(' ');
                    self.i += 1;
                    return match n {
                        ',' => Node::Space(0.2),
                        ';' => Node::Space(0.4),
                        '!' => Node::Space(-0.1),
                        _ => Node::Ch(n),
                    };
                }
                match name.as_str() {
                    "frac" => {
                        let a = self.atom();
                        let b = self.atom();
                        Node::Frac(Box::new(a), Box::new(b))
                    }
                    "sqrt" => Node::Sqrt(Box::new(self.atom())),
                    "overline" | "bar" | "vec" => Node::Over(Box::new(self.atom())),
                    "text" | "mathrm" | "t" => {
                        // raw text until the matching brace
                        let mut depth = 0;
                        let mut t = String::new();
                        if self.peek() == Some('{') {
                            self.i += 1;
                        }
                        while let Some(n) = self.peek() {
                            self.i += 1;
                            if n == '{' {
                                depth += 1;
                            } else if n == '}' {
                                if depth == 0 {
                                    break;
                                }
                                depth -= 1;
                            }
                            t.push(n);
                        }
                        Node::Text(t)
                    }
                    // sizing commands: the hand just writes the bracket
                    "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr" | "middle" | "displaystyle" | "textstyle" | "limits" | "nolimits" => {
                        if self.peek() == Some('.') {
                            self.i += 1;
                        }
                        Node::Group(vec![])
                    }
                    "mathbf" | "mathit" | "boldsymbol" | "operatorname" | "mathsf" => self.atom(),
                    "cdots" | "ldots" | "dots" => Node::Text("…".into()),
                    "int" => Node::BigOp('∫'),
                    "oint" => Node::BigOp('∮'),
                    "sum" => Node::BigOp('Σ'),
                    "prod" => Node::BigOp('Π'),
                    "sin" | "cos" | "tg" | "tan" | "ctg" | "cot" | "ln" | "lg" | "log" | "exp" | "max" | "min" | "lim" | "arctg" | "arcsin" | "arccos" | "sh" | "ch" => {
                        Node::Group(vec![Node::Text(name.clone()), Node::Space(0.25)])
                    }
                    "quad" => Node::Space(1.0),
                    "qquad" => Node::Space(2.0),
                    _ => match cmd_char(&name) {
                        Some(ch) => Node::Ch(ch),
                        None => Node::Text(name),
                    },
                }
            }
            c => Node::Ch(c),
        }
    }
}

fn is_op(c: char) -> bool {
    matches!(c, '=' | '+' | '-' | '−' | '≤' | '≥' | '→' | '≈' | '±' | '<' | '>' | '×')
}

struct Ctx<'a> {
    font: &'a HandFont,
    st: &'a HandStyle,
}

fn hline(x0: f64, x1: f64, y: f64, rng: &mut Rng, mess: f64) -> Stroke {
    let wob = 0.03 * mess;
    vec![p(x0, y + wob * rng.gauss()), p((x0 + x1) / 2.0, y + wob * rng.gauss()), p(x1, y + wob * rng.gauss())]
}

fn lay(ctx: &Ctx, n: &Node, scale: f64, rng: &mut Rng) -> Shaped {
    match n {
        Node::Ch(c) => {
            let mut s = shape_word(ctx.font, &c.to_string(), ctx.st, rng, false, scale);
            slant(&mut s, ctx.font.slant_deg * 0.6 + 1.5 * ctx.st.mess * rng.gauss());
            if is_op(*c) {
                let pad = 0.45 * scale;
                let mut o = Shaped::default();
                o.append(&s, pad, 0.0);
                o.width = s.width + 2.0 * pad;
                return o;
            }
            s.width += 0.06 * scale;
            s
        }
        Node::Text(t) => shape_text(ctx.font, t, ctx.st, rng, scale),
        Node::Space(w) => Shaped { width: w * scale, ..Default::default() },
        Node::BigOp(c) => {
            let m = ctx.st.mess;
            let j = |rng: &mut Rng| 0.04 * m * rng.gauss() * scale;
            let mut o = Shaped::default();
            match c {
                '∫' | '∮' => {
                    // a tall, slanted S: little hook at the top, long stem, hook at the bottom
                    let (top, bot) = (2.3 * scale, -1.2 * scale);
                    let pts = vec![
                        p(0.95 * scale + j(rng), top - 0.25 * scale),
                        p(0.8 * scale, top),
                        p(0.62 * scale + j(rng), top - 0.2 * scale),
                        p(0.5 * scale + j(rng), (top + bot) * 0.5),
                        p(0.38 * scale + j(rng), bot + 0.2 * scale),
                        p(0.2 * scale, bot),
                        p(0.05 * scale + j(rng), bot + 0.25 * scale),
                    ];
                    o.strokes.push(crate::geom::catmull_rom(&pts, 6));
                    if *c == '∮' {
                        let (cx, cy, r) = (0.5 * scale, (top + bot) * 0.5, 0.28 * scale);
                        o.strokes.push((0..=16).map(|i| {
                            let a = i as f64 / 16.0 * std::f64::consts::TAU;
                            p(cx + r * a.cos(), cy + r * a.sin())
                        }).collect());
                    }
                    o.width = 1.15 * scale;
                }
                _ => {
                    let mut s = shape_word(ctx.font, &c.to_string(), ctx.st, rng, false, scale * 1.5);
                    s.width += 0.15 * scale;
                    o = s;
                }
            }
            o.finish()
        }
        Node::Group(items) => {
            let mut acc = Shaped::default();
            let mut x = 0.0;
            for it in items {
                let b = lay(ctx, it, scale, rng);
                acc.append(&b, x, 0.0);
                x += b.width;
            }
            acc.width = x;
            acc
        }
        Node::Script { base, sub, sup } if matches!(**base, Node::BigOp(_)) => {
            let b = lay(ctx, base, scale, rng);
            let ss = scale * 0.62;
            let mut acc = Shaped::default();
            let up = sup.as_ref().map(|s| lay(ctx, s, ss, rng));
            let dn = sub.as_ref().map(|s| lay(ctx, s, ss, rng));
            let w = b.width.max(up.as_ref().map_or(0.0, |s| s.width)).max(dn.as_ref().map_or(0.0, |s| s.width));
            acc.append(&b, (w - b.width) / 2.0, 0.0);
            if let Some(u) = up {
                acc.append(&u, (w - u.width) / 2.0 + 0.15 * scale, b.asc + 0.15 * scale - u.desc.min(0.0));
            }
            if let Some(d) = dn {
                acc.append(&d, (w - d.width) / 2.0 - 0.1 * scale, b.desc - 0.2 * scale - d.asc.max(0.7 * ss));
            }
            acc.width = w + 0.15 * scale;
            acc.finish()
        }
        Node::Script { base, sub, sup } => {
            let b = lay(ctx, base, scale, rng);
            let mut acc = Shaped::default();
            acc.append(&b, 0.0, 0.0);
            let mut w = b.width;
            let ss = scale * 0.68;
            let mut extra: f64 = 0.0;
            if let Some(sup) = sup {
                let s = lay(ctx, sup, ss, rng);
                let dy = (b.asc - 0.45 * scale).max(0.75 * scale);
                acc.append(&s, b.width - 0.02 * scale, dy);
                extra = extra.max(s.width);
            }
            if let Some(sub) = sub {
                let s = lay(ctx, sub, ss, rng);
                acc.append(&s, b.width - 0.08 * scale, -0.42 * scale);
                extra = extra.max(s.width);
            }
            w += extra + 0.04 * scale;
            acc.width = w;
            acc
        }
        Node::Frac(a, b) => {
            let num = lay(ctx, a, scale, rng);
            let den = lay(ctx, b, scale, rng);
            let bw = num.width.max(den.width) + 0.4 * scale;
            let axis = 0.5 * scale;
            let gap = 0.28 * scale;
            let mut acc = Shaped::default();
            acc.append(&num, (bw - num.width) / 2.0, axis + gap - num.desc.min(0.0));
            acc.append(&den, (bw - den.width) / 2.0, axis - gap - den.asc.max(scale));
            acc.strokes.push(hline(0.05 * scale, bw - 0.05 * scale, axis, rng, ctx.st.mess));
            let mut o = Shaped::default();
            let pad = 0.12 * scale;
            o.append(&acc, pad, 0.0);
            o.width = bw + 2.0 * pad;
            o.finish()
        }
        Node::Sqrt(a) => {
            let inner = lay(ctx, a, scale, rng);
            let top = inner.asc.max(scale) + 0.25 * scale;
            let bot = inner.desc.min(0.0) - 0.1 * scale;
            let lead = 0.6 * scale;
            let mut acc = Shaped::default();
            acc.strokes.push(vec![
                p(0.0, (top + bot) * 0.45),
                p(0.15 * scale, (top + bot) * 0.5),
                p(0.32 * scale, bot),
                p(0.5 * scale, top),
                p(lead + inner.width + 0.1 * scale, top + 0.02 * scale),
            ]);
            acc.append(&inner, lead, 0.0);
            acc.width = lead + inner.width + 0.2 * scale;
            acc.finish()
        }
        Node::Over(a) => {
            let inner = lay(ctx, a, scale, rng);
            let mut acc = Shaped::default();
            acc.append(&inner, 0.0, 0.0);
            let y = inner.asc.max(scale) + 0.2 * scale;
            acc.strokes.push(hline(0.05 * scale, inner.width, y, rng, ctx.st.mess));
            acc.width = inner.width;
            acc.finish()
        }
    }
}

/// Lay out a formula; result is in x-height units (baseline 0, y up).
pub fn layout_math(font: &HandFont, src: &str, st: &HandStyle, rng: &mut Rng, scale: f64) -> Shaped {
    let chars: Vec<char> = src.chars().collect();
    let mut pr = Parser { s: &chars, i: 0 };
    let nodes = pr.seq(None);
    let ctx = Ctx { font, st };
    lay(&ctx, &Node::Group(nodes), scale, rng).finish()
}

fn xml_esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn omml(n: &Node, out: &mut String) {
    let wrap = |tag: &str, n: &Node, out: &mut String| {
        out.push_str(&format!("<m:{tag}>"));
        omml(n, out);
        out.push_str(&format!("</m:{tag}>"));
    };
    match n {
        Node::Ch(c) => {
            let t = if *c == '-' { '−' } else { *c };
            out.push_str(&format!("<m:r><m:t>{}</m:t></m:r>", xml_esc(&t.to_string())));
        }
        Node::Group(v) => v.iter().for_each(|x| omml(x, out)),
        Node::Frac(a, b) => {
            out.push_str("<m:f>");
            wrap("num", a, out);
            wrap("den", b, out);
            out.push_str("</m:f>");
        }
        Node::Sqrt(a) => {
            out.push_str("<m:rad><m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/>");
            wrap("e", a, out);
            out.push_str("</m:rad>");
        }
        Node::Script { base, sub, sup } => {
            let tag = match (sub.is_some(), sup.is_some()) {
                (true, true) => "sSubSup",
                (true, false) => "sSub",
                _ => "sSup",
            };
            out.push_str(&format!("<m:{tag}>"));
            wrap("e", base, out);
            if let Some(s) = sub {
                wrap("sub", s, out);
            }
            if let Some(s) = sup {
                wrap("sup", s, out);
            }
            out.push_str(&format!("</m:{tag}>"));
        }
        Node::Text(t) => out.push_str(&format!("<m:r><m:rPr><m:sty m:val=\"p\"/></m:rPr><m:t xml:space=\"preserve\">{}</m:t></m:r>", xml_esc(t))),
        Node::Space(w) => {
            if *w > 0.0 {
                out.push_str("<m:r><m:t xml:space=\"preserve\"> </m:t></m:r>");
            }
        }
        Node::BigOp(c) => out.push_str(&format!("<m:r><m:t>{c}</m:t></m:r>")),
        Node::Over(a) => {
            out.push_str("<m:bar><m:barPr><m:pos m:val=\"top\"/></m:barPr>");
            wrap("e", a, out);
            out.push_str("</m:bar>");
        }
    }
}

/// The formula as Office Math (OMML) — editable in Word. Returns the
/// contents of an `<m:oMath>` element; `boxed` puts it in a border box.
pub fn to_omml(src: &str, boxed: bool) -> String {
    let chars: Vec<char> = src.chars().collect();
    let mut pr = Parser { s: &chars, i: 0 };
    let node = Node::Group(pr.seq(None));
    let mut s = String::new();
    omml(&node, &mut s);
    if boxed {
        format!("<m:borderBox><m:e>{s}</m:e></m:borderBox>")
    } else {
        s
    }
}
