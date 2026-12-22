//! Page strokes → G-code for the GRBL pen plotter.
//!
//! Page coordinates (mm, y down) are mapped to machine work coordinates by a
//! `Registration` (found by touching two known points of the page with the pen).

use crate::geom::{p, simplify, stroke_len, Affine, BBox, Stroke, P};
use crate::layout::Page;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Machine {
    /// Pen clear of the paper (work Z, mm). On the JinGan plotter this is the
    /// spring "rest" position at the top: with the motors off the spring
    /// holds the pen there, so the program parks Z there before releasing.
    pub z_up: f64,
    /// Pen touching the paper.
    pub z_down: f64,
    /// Short hop height above `z_down` for moves shorter than `hop_max_mm`.
    pub z_hop: f64,
    pub hop_max_mm: f64,
    /// Height while parked (for flipping pages).
    pub z_park: f64,
    /// Drawing feed, mm/min (ballpoint pen: 1200–2400 works well).
    pub feed_draw: f64,
    /// Pen-up travel feed, mm/min.
    pub feed_travel: f64,
    /// Z feed, mm/min, and slow final approach to the paper.
    pub feed_z: f64,
    pub feed_z_land: f64,
    /// Last `land_mm` of the pen-down move happen slowly (no blots, no bounce).
    pub land_mm: f64,
    /// Bed size (work area) used for a safety check, mm.
    pub bed_w: f64,
    pub bed_h: f64,
    /// Where to park the carriage after a page (work coords), so the notebook can be flipped.
    pub park: Option<(f64, f64)>,
    /// Page X grows with machine +X (false = mirrored).
    pub x_right: bool,
    /// Page "up" (towards the top edge) is machine +Y.
    pub y_up: bool,
    /// +Z moves the pen DOWN (JinGan: checked on the machine 2026-12-22).
    pub z_plus_down: bool,
    /// How far below the rest (top) position the pen touches the paper, mm.
    /// 0 = not measured yet. Z heights are kept relative to the rest
    /// position because the Z count is lost whenever the motors are released.
    pub pen_depth: f64,
}

impl Machine {
    /// +1 if "up" is +Z, −1 if "up" is −Z.
    pub fn up_sign(&self) -> f64 {
        if self.z_plus_down { -1.0 } else { 1.0 }
    }
    /// Absolute Z heights for a session whose rest (top) Z is `rest`.
    pub fn set_rest(&mut self, rest: f64) {
        self.z_up = rest;
        self.z_down = rest - self.up_sign() * self.pen_depth;
    }
}

impl Default for Machine {
    fn default() -> Self {
        Machine {
            z_up: 2.0,
            z_down: 0.0,
            z_hop: 1.0,
            hop_max_mm: 6.0,
            z_park: 6.0,
            feed_draw: 1800.0,
            feed_travel: 4000.0,
            // slow enough for the small Z motor fighting the spring: at the
            // board's rapid rate (8000 mm/min) it lost steps and left the pen down
            feed_z: 400.0,
            feed_z_land: 150.0,
            land_mm: 0.4,
            bed_w: 290.0,
            bed_h: 200.0,
            park: None,
            x_right: true,
            y_up: false,
            z_plus_down: true,
            pen_depth: 0.0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Registration {
    /// page mm → machine work mm
    pub t: Affine,
    /// measured scale error of the two-point fit (1.0 = perfect)
    pub scale_seen: f64,
    /// Machine XY box the carriage may visit (around the touched corners).
    /// Jobs reaching outside it are refused: they would mean a wrong fit.
    #[serde(default)]
    pub allowed: Option<(P, P)>,
    /// Set when the fit had to mirror the page against the X/Y settings.
    #[serde(default)]
    pub note: Option<String>,
    /// Four touched corners (machine XY): top-left, top-right, bottom-right,
    /// bottom-left, and the page size. When set, page points are mapped
    /// bilinearly into this quadrilateral, so a skewed or unevenly scaled
    /// placement (uncalibrated axes, a page not quite square to the carriage)
    /// is followed exactly at the corners.
    #[serde(default)]
    pub quad: Option<([P; 4], P)>,
}

impl Registration {
    /// Simple registration: pen placed over page point `page_pt`, whose machine
    /// position is `mach_pt`; page axes aligned with the machine axes.
    pub fn one_point(m: &Machine, page_pt: P, mach_pt: P) -> Registration {
        let sx = if m.x_right { 1.0 } else { -1.0 };
        let sy = if m.y_up { -1.0 } else { 1.0 }; // page y grows downwards
        let t = Affine { a: sx, b: 0.0, c: mach_pt.x - sx * page_pt.x, d: 0.0, e: sy, f: mach_pt.y - sy * page_pt.y };
        Registration { t, scale_seen: 1.0, allowed: None, note: None, quad: None }
    }

    /// Two-point registration: compensates a rotated / shifted notebook.
    /// Scale is fixed to 1 (steps/mm are calibrated separately); the measured
    /// scale is reported so a mis-click is noticed.
    ///
    /// With two OPPOSITE corners of a `size` page the fit also checks itself:
    /// the right fit puts the other two corners inside the box spanned by the
    /// touched ones, a mirrored fit throws them far outside. If the X/Y
    /// settings give the mirrored one, the other is used and `note` says so.
    pub fn two_points(m: &Machine, pa: P, ma: P, pb: P, mb: P, size: P) -> Registration {
        let lo = p(ma.x.min(mb.x), ma.y.min(mb.y));
        let hi = p(ma.x.max(mb.x), ma.y.max(mb.y));
        let corners = [p(0.0, 0.0), p(size.x, 0.0), p(0.0, size.y), size];
        let out_of_box = |r: &Registration| -> f64 {
            corners
                .iter()
                .map(|c| {
                    let q = r.apply(*c);
                    (lo.x - q.x).max(q.x - hi.x).max(lo.y - q.y).max(q.y - hi.y).max(0.0)
                })
                .fold(0.0, f64::max)
        };
        let diagonal = (pa.x - pb.x).abs() > 1.0 && (pa.y - pb.y).abs() > 1.0;
        let mut r = Self::fit2(m.x_right, m.y_up, pa, ma, pb, mb);
        if diagonal {
            let other = Self::fit2(!m.x_right, m.y_up, pa, ma, pb, mb);
            let (e1, e2) = (out_of_box(&r), out_of_box(&other));
            if e2 + 5.0 < e1 {
                r = other;
                r.note = Some("Привязка вышла зеркальной для текущих направлений осей — программа развернула её сама. Проверьте галочки направлений X/Y.".into());
            }
            let margin = 8.0 + out_of_box(&r);
            r.allowed = Some((p(lo.x - margin, lo.y - margin), p(hi.x + margin, hi.y + margin)));
        }
        r
    }

    fn fit2(x_right: bool, y_up: bool, pa: P, ma: P, pb: P, mb: P) -> Registration {
        let sx = if x_right { 1.0 } else { -1.0 };
        let sy = if y_up { -1.0 } else { 1.0 };
        let fa = p(pa.x * sx, pa.y * sy);
        let fb = p(pb.x * sx, pb.y * sy);
        let dp = fb.sub(fa);
        let dm = mb.sub(ma);
        let ang = dm.y.atan2(dm.x) - dp.y.atan2(dp.x);
        let scale_seen = if dp.len() > 1e-9 { dm.len() / dp.len() } else { 1.0 };
        let (s, c) = ang.sin_cos();
        // machine = R * flip(page) + T, with T making `pa` land on `ma`
        let r = Affine { a: c, b: -s, c: 0.0, d: s, e: c, f: 0.0 };
        let flip = Affine::scale(sx, sy);
        let rf = r.compose(flip);
        let pa_m = rf.apply(pa);
        let t = Affine::translate(ma.x - pa_m.x, ma.y - pa_m.y).compose(rf);
        Registration { t, scale_seen, allowed: None, note: None, quad: None }
    }

    /// Page mm → machine mm.
    pub fn apply(&self, q: P) -> P {
        match &self.quad {
            Some(([tl, tr, br, bl], size)) => {
                let u = q.x / size.x;
                let v = q.y / size.y;
                let top = tl.add(tr.sub(*tl).mul(u));
                let bot = bl.add(br.sub(*bl).mul(u));
                top.add(bot.sub(top).mul(v))
            }
            None => self.t.apply(q),
        }
    }

    /// Four corners touched with the pen: top-left, top-right, bottom-right,
    /// bottom-left of a page of `size` mm. Checks the shape and reports what
    /// looks wrong (a mis-aimed corner, corners in the wrong order).
    pub fn four_points(c: [P; 4], size: P) -> Registration {
        let [tl, tr, br, bl] = c;
        let t = Affine { a: (tr.x - tl.x) / size.x, b: (bl.x - tl.x) / size.y, c: tl.x, d: (tr.y - tl.y) / size.x, e: (bl.y - tl.y) / size.y, f: tl.y };
        let sides = [(tl.dist(tr), size.x, "верхняя"), (bl.dist(br), size.x, "нижняя"), (tl.dist(bl), size.y, "левая"), (tr.dist(br), size.y, "правая")];
        let scale_seen = sides.iter().map(|(m, e, _)| m / e).sum::<f64>() / 4.0;
        let mut notes = Vec::new();
        // all turns the same way = a proper (non-crossed) quadrilateral
        let turn = |a: P, b: P, c: P| (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
        let turns = [turn(tl, tr, br), turn(tr, br, bl), turn(br, bl, tl), turn(bl, tl, tr)];
        if !(turns.iter().all(|t| *t > 0.0) || turns.iter().all(|t| *t < 0.0)) {
            notes.push("Углы перепутаны или один отмечен не там: стороны пересекаются. Отметьте по порядку: верхний левый → верхний правый → нижний правый → нижний левый.".to_string());
        }
        for (m, e, name) in sides {
            if (m / e - 1.0).abs() > 0.03 {
                notes.push(format!("{name} сторона {m:.1} мм вместо {e:.0} — проверьте её углы."));
            }
        }
        let lo = p(c.iter().map(|q| q.x).fold(f64::MAX, f64::min), c.iter().map(|q| q.y).fold(f64::MAX, f64::min));
        let hi = p(c.iter().map(|q| q.x).fold(f64::MIN, f64::max), c.iter().map(|q| q.y).fold(f64::MIN, f64::max));
        let m = 3.0;
        Registration {
            t,
            scale_seen,
            allowed: Some((p(lo.x - m, lo.y - m), p(hi.x + m, hi.y + m))),
            note: if notes.is_empty() { None } else { Some(notes.join("\n")) },
            quad: Some((c, size)),
        }
    }

    /// Refuse a job whose XY moves leave the allowed box (`extra` points, such
    /// as the park position the user jogged to, are allowed too).
    pub fn check_job(&self, lines: &[String], extra: &[P]) -> Result<(), String> {
        let Some((mut lo, mut hi)) = self.allowed else {
            return Err("Нет проверенной привязки: отметьте два ПРОТИВОПОЛОЖНЫХ угла страницы (по диагонали).".into());
        };
        for q in extra {
            lo = p(lo.x.min(q.x - 1.0), lo.y.min(q.y - 1.0));
            hi = p(hi.x.max(q.x + 1.0), hi.y.max(q.y + 1.0));
        }
        let (mut x, mut y) = (None::<f64>, None::<f64>);
        for l in lines {
            let u = l.trim().to_ascii_uppercase();
            if u.starts_with(';') {
                continue;
            }
            let num = |k: char| -> Option<f64> {
                let i = u.find(k)?;
                u[i + 1..].chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect::<String>().parse().ok()
            };
            if let Some(v) = num('X') {
                x = Some(v);
            }
            if let Some(v) = num('Y') {
                y = Some(v);
            }
            if let (Some(xv), Some(yv)) = (x, y) {
                if xv < lo.x || xv > hi.x || yv < lo.y || yv > hi.y {
                    return Err(format!(
                        "Задание не отправлено: каретка поехала бы в X {xv:.1}, Y {yv:.1}, а это за пределами отмеченных углов (X {:.0}…{:.0}, Y {:.0}…{:.0}). Скорее всего привязка неверна — отметьте углы заново.",
                        lo.x, hi.x, lo.y, hi.y
                    ));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct JobInfo {
    pub lines: usize,
    pub strokes: usize,
    pub draw_mm: f64,
    pub travel_mm: f64,
    pub est_minutes: f64,
    pub bbox_min: P,
    pub bbox_max: P,
    pub warnings: Vec<String>,
}

fn f3(v: f64) -> String {
    let s = format!("{:.3}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s == "-0" { "0".into() } else { s }
}

/// Generate G-code for the strokes of one page, starting from stroke `from`.
pub fn page_gcode(page: &Page, m: &Machine, reg: &Registration, from: usize) -> (Vec<String>, JobInfo) {
    let mut g = Vec::new();
    let mut info = JobInfo::default();
    g.push(format!("; handplot page {} (sheet {}, {:?})", page.number, page.sheet, page.side));
    g.push("G21".into());
    g.push("G90".into());
    g.push(format!("G1 Z{} F{}", f3(m.z_up), f3(m.feed_z)));
    let mut pen: Option<P> = None; // current position (machine)
    let mut bbox = BBox::empty();
    let mut z_is = m.z_up;
    let up = if m.z_up >= m.z_down { 1.0 } else { -1.0 };
    for (i, st) in page.strokes.iter().enumerate().skip(from) {
        let ms: Stroke = st.iter().map(|q| reg.apply(*q)).collect();
        let ms = simplify(&ms, 0.015);
        if ms.len() < 2 {
            continue;
        }
        for q in &ms {
            bbox.add(*q);
        }
        let start = ms[0];
        let hop = pen.map(|c| c.dist(start) <= m.hop_max_mm).unwrap_or(false);
        let lift = if hop { m.z_down + up * m.z_hop } else { m.z_up };
        if (lift - z_is) * up > 1e-6 {
            g.push(format!("G1 Z{} F{}", f3(lift), f3(m.feed_z)));
        }
        if let Some(c) = pen {
            info.travel_mm += c.dist(start);
        }
        g.push(format!("; s{}", i));
        g.push(format!("G0 X{} Y{}", f3(start.x), f3(start.y)));
        // soft landing
        g.push(format!("G1 Z{} F{}", f3(m.z_down + up * m.land_mm), f3(m.feed_z)));
        g.push(format!("G1 Z{} F{}", f3(m.z_down), f3(m.feed_z_land)));
        let mut first = true;
        for q in &ms[1..] {
            if first {
                g.push(format!("G1 X{} Y{} F{}", f3(q.x), f3(q.y), f3(m.feed_draw)));
                first = false;
            } else {
                g.push(format!("G1 X{} Y{}", f3(q.x), f3(q.y)));
            }
        }
        info.draw_mm += stroke_len(&ms);
        info.strokes += 1;
        // lift: small hop if the next stroke is close, else full
        let next_start = page.strokes.get(i + 1).map(|s| reg.apply(s[0]));
        let end = *ms.last().unwrap();
        let near = next_start.map(|n| n.dist(end) <= m.hop_max_mm).unwrap_or(false);
        let z = if near { m.z_down + up * m.z_hop } else { m.z_up };
        g.push(format!("G1 Z{} F{}", f3(z), f3(m.feed_z)));
        z_is = z;
        pen = Some(end);
    }
    // park at the top (rest) position: nothing to strain if the motors are released
    g.push(format!("G1 Z{} F{}", f3(m.z_up), f3(m.feed_z)));
    if let Some((px, py)) = m.park {
        g.push(format!("G0 X{} Y{}", f3(px), f3(py)));
    }
    g.push("; end".into());
    info.lines = g.iter().filter(|l| !l.starts_with(';')).count();
    let lifts = info.strokes as f64 * 2.0 * (m.z_up - m.z_down).abs();
    info.est_minutes = info.draw_mm / m.feed_draw + info.travel_mm / m.feed_travel + lifts / m.feed_z + info.strokes as f64 * 0.004;
    if !bbox.is_empty() {
        info.bbox_min = bbox.min;
        info.bbox_max = bbox.max;
    }
    if (reg.scale_seen - 1.0).abs() > 0.02 {
        info.warnings.push(format!(
            "Две точки привязки дают масштаб {:.3} вместо 1.000 — проверьте, что перо стояло точно на метках (или откалибруйте шаги/мм).",
            reg.scale_seen
        ));
    }
    (g, info)
}

/// Outline of the written area traced with the pen UP — to check placement.
pub fn trace_outline(page: &Page, m: &Machine, reg: &Registration) -> Vec<String> {
    let b = BBox::of(&page.strokes);
    let mut g = vec!["G21".to_string(), "G90".into(), format!("G1 Z{} F{}", f3(m.z_up), f3(m.feed_z))];
    if b.is_empty() {
        return g;
    }
    for q in [b.min, p(b.max.x, b.min.y), b.max, p(b.min.x, b.max.y), b.min] {
        let mq = reg.apply(q);
        g.push(format!("G1 X{} Y{} F{}", f3(mq.x), f3(mq.y), f3(m.feed_travel.min(2500.0))));
    }
    g
}

/// Square of `size` mm drawn at page point — first ink test.
pub fn test_square(m: &Machine, reg: &Registration, at: P, size: f64) -> Vec<String> {
    let pts = [at, p(at.x + size, at.y), p(at.x + size, at.y + size), p(at.x, at.y + size), at];
    let page = Page { number: 0, sheet: 0, side: crate::layout::Side::Front, strokes: vec![pts.to_vec()] };
    page_gcode(&page, m, reg, 0).0
}

/// Steps/mm correction: commanded vs measured travel.
pub fn corrected_steps(current: f64, commanded_mm: f64, measured_mm: f64) -> f64 {
    if measured_mm <= 0.0 { current } else { current * commanded_mm / measured_mm }
}

#[cfg(test)]
mod reg_tests {
    use super::*;

    fn machine() -> Machine {
        // JinGan as measured: +X right, +Y towards the user, +Z down
        let mut m = Machine { x_right: true, y_up: false, z_plus_down: true, pen_depth: 4.0, ..Default::default() };
        m.set_rest(10.0);
        m
    }

    #[test]
    fn diagonal_corners_fix_a_mirror_and_bound_jobs() {
        let size = p(148.0, 210.0);
        // the notebook lies with its top edge away from the user, top-left corner at
        // machine (20, 20); +Y goes towards the user = down the page
        let truth = |q: P| p(20.0 + q.x, 20.0 + q.y);
        let (pa, pb) = (p(0.0, 0.0), size);
        let (ma, mb) = (truth(pa), truth(pb));
        // settings claim +Y goes AWAY (wrong): plain two-point fit would be mirrored
        let wrong = Machine { y_up: true, ..machine() };
        let r = Registration::two_points(&wrong, pa, ma, pb, mb, size);
        assert!(r.note.is_some(), "mirror not detected");
        for c in [p(148.0, 0.0), p(0.0, 210.0), p(70.0, 100.0)] {
            assert!(r.apply(c).dist(truth(c)) < 1e-6, "{c:?}");
        }
        // right settings: no note, same result
        let r2 = Registration::two_points(&machine(), pa, ma, pb, mb, size);
        assert!(r2.note.is_none());
        assert!(r2.apply(p(148.0, 0.0)).dist(truth(p(148.0, 0.0))) < 1e-6);
        // a job inside passes, a job far outside is refused
        let page = Page { number: 1, sheet: 1, side: crate::layout::Side::Front, strokes: vec![vec![p(10.0, 10.0), p(100.0, 150.0)]] };
        let (g, _) = page_gcode(&page, &machine(), &r2, 0);
        assert!(r2.check_job(&g, &[]).is_ok());
        assert!(r2.check_job(&["G0 X400 Y10".to_string()], &[]).is_err());
        // the park position the user jogged to is allowed
        assert!(r2.check_job(&["G0 X300 Y10".to_string()], &[p(300.0, 10.0)]).is_ok());
    }

    #[test]
    fn z_goes_down_with_plus_z() {
        let m = machine();
        assert_eq!((m.z_up, m.z_down), (10.0, 14.0));
        let reg = Registration::one_point(&m, p(0.0, 0.0), p(0.0, 0.0));
        let page = Page { number: 1, sheet: 1, side: crate::layout::Side::Front, strokes: vec![vec![p(1.0, 1.0), p(5.0, 1.0)], vec![p(6.0, 1.0), p(9.0, 1.0)]] };
        let (g, _) = page_gcode(&page, &m, &reg, 0);
        let zs: Vec<f64> = g.iter().filter_map(|l| l.split_whitespace().find_map(|w| w.strip_prefix('Z')).and_then(|v| v.parse().ok())).collect();
        // every Z stays between rest (10, top) and the paper (14) — never above the rest
        assert!(zs.iter().all(|z| (10.0 - 1e-9..=14.0 + 1e-9).contains(z)), "{zs:?}");
        // land softly from above: 13.6 then 14
        assert!(g.iter().any(|l| l.starts_with("G1 Z13.6")), "{g:?}");
        // short hop between close strokes goes UP (to 13), not into the paper
        assert!(g.iter().any(|l| l.starts_with("G1 Z13 ")), "{g:?}");
        assert!(g.iter().rev().find(|l| l.starts_with("G1 Z")).unwrap().starts_with("G1 Z10 "));
        // no rapid Z moves at all: the Z motor loses steps at the board's rapid rate
        assert!(!g.iter().any(|l| l.starts_with("G0") && l.contains('Z')), "{g:?}");
    }
}

#[cfg(test)]
mod quad_tests {
    use super::*;

    #[test]
    fn four_corners_follow_a_skewed_page() {
        let size = p(148.0, 210.0);
        // X axis 2 % short, page skewed 1.5 mm and rotated a little
        let truth = |q: P| p(30.0 + q.x * 0.98 + q.y * 0.007, 15.0 + q.y + q.x * 0.02);
        let c = [truth(p(0.0, 0.0)), truth(p(148.0, 0.0)), truth(size), truth(p(0.0, 210.0))];
        let r = Registration::four_points(c, size);
        assert!(r.note.is_none(), "{:?}", r.note);
        for q in [p(0.0, 0.0), p(148.0, 210.0), p(74.0, 105.0), p(10.0, 200.0)] {
            assert!(r.apply(q).dist(truth(q)) < 1e-9);
        }
        let page = Page { number: 1, sheet: 1, side: crate::layout::Side::Front, strokes: vec![vec![p(1.0, 1.0), p(147.0, 209.0)]] };
        let mut m = Machine::default();
        m.pen_depth = 3.0;
        m.set_rest(0.0);
        let (g, _) = page_gcode(&page, &m, &r, 0);
        assert!(r.check_job(&g, &[]).is_ok());
        // crossed order is reported
        let bad = Registration::four_points([c[0], c[2], c[1], c[3]], size);
        assert!(bad.note.unwrap().contains("пересекаются"));
        // a mis-aimed corner is reported
        let mut off = c;
        off[1].x += 10.0;
        assert!(Registration::four_points(off, size).note.unwrap().contains("верхняя"));
    }
}

/// Which way the top edge of the page points, seen standing in front of the plotter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PageTop {
    #[default]
    Away,
    Right,
    Toward,
    Left,
}

impl PageTop {
    pub const ALL: [PageTop; 4] = [PageTop::Away, PageTop::Right, PageTop::Toward, PageTop::Left];
    pub fn name(self) -> &'static str {
        match self {
            PageTop::Away => "от себя",
            PageTop::Right => "вправо",
            PageTop::Toward => "к себе",
            PageTop::Left => "влево",
        }
    }
}

/// Four touched points in any order → top-left, top-right, bottom-right,
/// bottom-left of the page, knowing the machine axes and where the page top is.
pub fn sort_corners(pts: [P; 4], m: &Machine, top: PageTop) -> [P; 4] {
    // viewer frame: x to the right, y towards the user (= down for an upright page)
    let view = |q: P| {
        let vx = if m.x_right { q.x } else { -q.x };
        let vy = if m.y_up { -q.y } else { q.y };
        p(vx, vy)
    };
    // page frame: x along the page's top edge, y down the page
    let page = |q: P| {
        let v = view(q);
        match top {
            PageTop::Away => v,
            PageTop::Right => p(v.y, -v.x),
            PageTop::Toward => p(-v.x, -v.y),
            PageTop::Left => p(-v.y, v.x),
        }
    };
    let f: Vec<P> = pts.iter().map(|q| page(*q)).collect();
    let pick = |key: &dyn Fn(P) -> f64, used: &[usize]| -> usize {
        (0..4).filter(|i| !used.contains(i)).min_by(|a, b| key(f[*a]).partial_cmp(&key(f[*b])).unwrap()).unwrap()
    };
    let tl = pick(&|q| q.x + q.y, &[]);
    let br = pick(&|q| -(q.x + q.y), &[tl]);
    let tr = pick(&|q| q.y - q.x, &[tl, br]);
    let bl = (0..4).find(|i| ![tl, br, tr].contains(i)).unwrap();
    [pts[tl], pts[tr], pts[br], pts[bl]]
}

/// Measured page size from sorted corners: (width, height) mm.
pub fn corners_size(c: &[P; 4]) -> P {
    let [tl, tr, br, bl] = *c;
    p((tl.dist(tr) + bl.dist(br)) / 2.0, (tl.dist(bl) + tr.dist(br)) / 2.0)
}

/// The whole page edge traced with the pen UP, through the touched corners.
pub fn trace_page(m: &Machine, reg: &Registration, size: P) -> Vec<String> {
    let mut g = vec!["G21".to_string(), "G90".into(), format!("G1 Z{} F{}", f3(m.z_up), f3(m.feed_z))];
    for q in [p(0.0, 0.0), p(size.x, 0.0), size, p(0.0, size.y), p(0.0, 0.0)] {
        let mq = reg.apply(q);
        g.push(format!("G1 X{} Y{} F{}", f3(mq.x), f3(mq.y), f3(m.feed_travel.min(2500.0))));
    }
    g
}

#[cfg(test)]
mod sort_tests {
    use super::*;

    #[test]
    fn corners_sorted_from_any_order() {
        let m = Machine { x_right: true, y_up: false, ..Default::default() };
        // the user's real points (screenshot 2026-12-22), entered in a wrong order
        let pts = [p(-43.0, -96.8), p(81.0, -96.8), p(-43.0, 97.2), p(78.0, 97.2)];
        let c = sort_corners(pts, &m, PageTop::Away);
        assert_eq!(c, [p(-43.0, -96.8), p(81.0, -96.8), p(78.0, 97.2), p(-43.0, 97.2)]);
        let r = Registration::four_points(c, corners_size(&c));
        assert!(r.note.is_none(), "{:?}", r.note);
        let s = corners_size(&c);
        assert!((s.x - 122.5).abs() < 0.1 && (s.y - 194.0).abs() < 0.1, "{s:?}");
        // page lying sideways, top to the right: top-left is the far-right point
        let c2 = sort_corners(pts, &m, PageTop::Right);
        assert_eq!(c2[0], p(81.0, -96.8));
        assert_eq!(c2[1], p(78.0, 97.2));
        // shuffled input gives the same answer
        let c3 = sort_corners([pts[3], pts[0], pts[2], pts[1]], &m, PageTop::Away);
        assert_eq!(c3, c);
    }
}
