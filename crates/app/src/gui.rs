//! The window: notebook preview with page flipping, plotter control,
//! registration (two touch points), page-by-page printing, font tools.

use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, Sense, Stroke as EStroke, TextureHandle, TextureOptions, Vec2};
use handplot_core::{
    compose, doc,
    font::{builtin, HandFont},
    gcode::{corners_size, page_gcode, sort_corners, test_square, trace_outline, trace_page, PageTop, Registration},
    geom::{p, P},
    grbl::{list_ports, FromPlotter, PortInfo, Status, ToPlotter, Worker},
    layout::{Page, Side},
    render, template, Settings,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Notebook,
    Editor,
    Font,
}

struct Flip {
    from: usize,
    to: usize,
    start: Instant,
}

enum Prompt {
    None,
    /// Page finished: ask to flip / re-register.
    NextPage { done: usize },
    Info(String),
}

pub struct App {
    s: Settings,
    font: HandFont,
    src_path: Option<PathBuf>,
    src: String,
    edit: String,
    pages: Vec<Page>,
    /// selected page (0-based)
    sel: usize,
    textures: HashMap<(usize, bool), TextureHandle>,
    flip: Option<Flip>,
    tab: Tab,
    // plotter
    worker: Worker,
    ports: Vec<PortInfo>,
    port: String,
    connected: bool,
    status: Option<Status>,
    wpos: Option<[f64; 3]>,
    log: Vec<String>,
    console: String,
    progress: Option<(usize, usize, String)>,
    printing: Option<usize>,
    last_stroke: Option<usize>,
    jog_step: f64,
    /// touched page corners, machine XY, in the order they were touched
    corners: Vec<P>,
    /// where the page top points (for sorting the corners)
    page_top: PageTop,
    reg: Option<Registration>,
    reg_for_page: Option<usize>,
    prompt: Prompt,
    error: Option<String>,
    font_preview: String,
    font_tex: Option<TextureHandle>,
    inbox_checked: Instant,
    /// last thing the plotter refused, shown inside the plotter panel
    plot_err: Option<String>,
    /// work Z of the pen's spring rest (top) position, known after connect
    z_rest: Option<f64>,
    /// motors energised (set by any motion, cleared by Released)
    holding: bool,
    last_cmd: Instant,
}

const DEFAULT_LECTURE: &str = include_str!("../../../lectures/lecture1.hpl");

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> App {
        cc.egui_ctx.set_visuals(egui::Visuals::light());
        let s = Settings::load();
        let font = s.font();
        let src = DEFAULT_LECTURE.to_string();
        let ports = list_ports();
        let port = s.port.clone().or_else(|| ports.iter().find(|p| p.is_ch340).map(|p| p.path.clone())).unwrap_or_default();
        let mut a = App {
            s,
            font,
            src_path: None,
            edit: src.clone(),
            src,
            pages: Vec::new(),
            sel: 0,
            textures: HashMap::new(),
            flip: None,
            tab: Tab::Notebook,
            worker: Worker::spawn(),
            ports,
            port,
            connected: false,
            status: None,
            wpos: None,
            log: Vec::new(),
            console: String::new(),
            progress: None,
            printing: None,
            last_stroke: None,
            jog_step: 1.0,
            corners: Vec::new(),
            page_top: PageTop::Away,
            reg: None,
            reg_for_page: None,
            prompt: Prompt::None,
            error: None,
            font_preview: "Съешь же ещё этих мягких французских булок, да выпей чаю. $\\rho = \\frac{1}{\\sigma_n + \\sigma_p}$".into(),
            font_tex: None,
            inbox_checked: Instant::now(),
            plot_err: None,
            z_rest: None,
            holding: false,
            last_cmd: Instant::now(),
        };
        a.corners = a.s.corners.clone();
        a.page_top = a.s.page_top;
        a.relayout();
        if let Some(f) = open {
            a.open_file(&f, None);
        }
        a
    }

    /// Load any supported file as the current lecture.
    fn open_file(&mut self, f: &std::path::Path, from_inbox: Option<&str>) {
        match handplot_core::import::import_file(f) {
            Ok(im) => {
                self.src = im.hpl.clone();
                self.edit = im.hpl;
                self.src_path = Some(f.to_path_buf());
                self.sel = 0;
                self.flip = None;
                self.relayout();
                let mut msg = match from_inbox {
                    Some(name) => format!("Пришла лекция «{name}»: {} стр. Можно листать и печатать.", self.pages.len()),
                    None => String::new(),
                };
                if !im.notes.is_empty() {
                    msg += &format!("\n\nПри импорте:\n{}", im.notes.join("\n"));
                }
                if !msg.is_empty() {
                    self.prompt = Prompt::Info(msg.trim().to_string());
                }
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// New files in the inbox (from an AI agent or `handplot queue`) are
    /// opened automatically and moved to inbox/done.
    fn poll_inbox(&mut self) {
        // never swap the lecture while a page is printing or waiting to be flipped
        if self.inbox_checked.elapsed() < Duration::from_millis(1500) || self.progress.is_some() || matches!(self.prompt, Prompt::NextPage { .. }) {
            return;
        }
        self.inbox_checked = Instant::now();
        let dir = Settings::inbox();
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && !p.file_name().and_then(|n| n.to_str()).map(|n| n.starts_with('.')).unwrap_or(true))
            .filter(|p| matches!(p.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref(), Some("hpl" | "md" | "markdown" | "docx" | "txt" | "svg")))
            .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
            .collect();
        files.sort();
        // oldest first: queued lectures open in the order they were sent
        if files.is_empty() {
            return;
        }
        let (_, f) = files.remove(0);
        let done = dir.join("done");
        let _ = std::fs::create_dir_all(&done);
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let moved = done.join(&name);
        if std::fs::rename(&f, &moved).is_ok() {
            self.open_file(&moved, Some(&name));
        }
    }

    fn relayout(&mut self) {
        self.pages = compose(&self.src, &self.font, &self.s);
        self.textures.clear();
        self.font_tex = None;
        if self.sel >= self.pages.len() {
            self.sel = self.pages.len().saturating_sub(1);
        }
    }

    fn texture(&mut self, ctx: &egui::Context, i: usize, hi: bool) -> Option<TextureHandle> {
        let page = self.pages.get(i)?;
        let key = (i, hi);
        if !self.textures.contains_key(&key) {
            let (w, h, data) = render::page_rgba(page, &self.s.page, if hi { 6.0 } else { 1.2 }, true);
            let img = ColorImage::from_rgba_premultiplied([w as usize, h as usize], &data);
            let t = ctx.load_texture(format!("page{i}{hi}"), img, TextureOptions::LINEAR);
            self.textures.insert(key, t);
        }
        self.textures.get(&key).cloned()
    }

    fn both(&self) -> bool {
        self.s.page.both_sides && !self.s.page.loose_sheets
    }

    /// (left, right) page indices of the spread that shows page `i`.
    fn spread_of(&self, i: usize) -> (Option<usize>, Option<usize>) {
        if !self.both() {
            return (None, Some(i));
        }
        let s = (i + 1) / 2;
        let left = if s > 0 { Some(2 * s - 1) } else { None };
        let right = if 2 * s < self.pages.len() { Some(2 * s) } else { None };
        (left, right)
    }

    fn go(&mut self, to: usize) {
        if to >= self.pages.len() || to == self.sel {
            return;
        }
        let same_spread = self.spread_of(to) == self.spread_of(self.sel);
        if !same_spread {
            self.flip = Some(Flip { from: self.sel, to, start: Instant::now() });
        }
        self.sel = to;
    }

    fn next_spread(&mut self) {
        let (_, r) = self.spread_of(self.sel);
        let target = if self.both() { r.map(|r| r + 1).unwrap_or(self.sel + 1) } else { self.sel + 1 };
        self.go(target.min(self.pages.len().saturating_sub(1)));
    }

    fn prev_spread(&mut self) {
        let (l, _) = self.spread_of(self.sel);
        let target = if self.both() { l.map(|l| l.saturating_sub(1)) } else { self.sel.checked_sub(1) };
        if let Some(t) = target {
            self.go(t);
        }
    }

    fn send(&mut self, m: ToPlotter) {
        if !matches!(m, ToPlotter::Pause | ToPlotter::Resume) {
            self.plot_err = None;
        }
        self.last_cmd = Instant::now();
        if matches!(m, ToPlotter::Jog { .. } | ToPlotter::Job { .. } | ToPlotter::Commands(_)) {
            self.holding = true;
        }
        let _ = self.worker.tx.send(m);
    }

    fn poll_plotter(&mut self) {
        while let Ok(m) = self.worker.rx.try_recv() {
            match m {
                FromPlotter::Connected { banner } => {
                    self.connected = true;
                    // corners are kept (saved in the settings); they stay right
                    // while the plotter was not switched off and the carriage
                    // was not pushed by hand — the panel says so
                    self.log.push(format!("Подключено. {}", banner.unwrap_or_default()));
                }
                FromPlotter::Disconnected => {
                    self.connected = false;
                    self.log.push("Отключено".into());
                }
                FromPlotter::Status(s, w) => {
                    if w.is_some() {
                        self.wpos = w;
                    }
                    self.status = Some(s);
                }
                FromPlotter::Reply(r) => self.log.push(r),
                FromPlotter::Released(z) => {
                    self.z_rest = Some(z);
                    self.holding = false;
                    self.s.machine.set_rest(z);
                    self.log.push(format!("Моторы отпущены, ручка вверху (Z {z:.2})."));
                }
                FromPlotter::Progress { done, total, last_comment } => {
                    if let Some(c) = &last_comment {
                        if let Some(n) = c.strip_prefix('s').and_then(|n| n.parse().ok()) {
                            self.last_stroke = Some(n);
                        }
                    }
                    let label = self.progress.as_ref().map(|p| p.2.clone()).unwrap_or_default();
                    self.progress = Some((done, total, label));
                }
                FromPlotter::JobDone(label) => {
                    self.log.push(format!("Готово: {label}"));
                    self.progress = None;
                    if let Some(pg) = self.printing.take() {
                        self.last_stroke = None;
                        self.prompt = Prompt::NextPage { done: pg };
                    }
                }
                FromPlotter::Failed(e) => {
                    self.plot_err = Some(e.clone());
                    self.log.push(format!("ОШИБКА: {e}"));
                    self.error = Some(e);
                    self.progress = None;
                }
                FromPlotter::Log(lines) => {
                    self.log.extend(lines);
                }
            }
        }
        if self.log.len() > 3000 {
            self.log.drain(..1000);
        }
    }

    fn start_job(&mut self, label: String, lines: Vec<String>) {
        if !self.connected {
            self.error = Some("Сначала подключите плоттер.".into());
            return;
        }
        if let Some(reg) = &self.reg {
            if reg.note.as_deref().map(|n| n.contains("пересекаются")).unwrap_or(false) {
                self.error = Some("Углы отмечены неправильно (стороны пересекаются) — задание не отправлено. Проверьте углы кнопкой «к углу».".into());
                return;
            }
            let park: Vec<P> = self.s.machine.park.map(|(x, y)| p(x, y)).into_iter().collect();
            if let Err(e) = reg.check_job(&lines, &park) {
                self.error = Some(e);
                return;
            }
        }
        if self.s.machine.pen_depth <= 0.0 && !label.starts_with("обвод") {
            self.error = Some("Сначала задайте высоту касания: раздел «Перо».".into());
            return;
        }
        let total = lines.iter().filter(|l| !l.starts_with(';')).count();
        self.progress = Some((0, total, label.clone()));
        self.send(ToPlotter::Job { label, lines });
    }

    fn registration(&self) -> Option<Registration> {
        self.reg.clone()
    }

    fn print_page(&mut self, i: usize, from: usize) {
        let Some(reg) = self.registration() else {
            self.error = Some("Сначала сделайте привязку: два противоположных угла страницы.".into());
            return;
        };
        let (g, info) = page_gcode(&self.pages[i], &self.s.machine, &reg, from);
        if !info.warnings.is_empty() {
            self.log.extend(info.warnings.iter().cloned());
        }
        self.printing = Some(i);
        self.start_job(format!("страница {} (≈{:.0} мин)", i + 1, info.est_minutes), g);
    }

    // ───────────────────────────── UI pieces ─────────────────────────────

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Notebook, "📓 Тетрадь");
            ui.selectable_value(&mut self.tab, Tab::Editor, "✏ Текст лекции");
            ui.selectable_value(&mut self.tab, Tab::Font, "🖋 Почерк");
            ui.separator();
            if ui.button("Открыть лекцию…").on_hover_text("hpl, Markdown, docx, txt или SVG-схема").clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter("лекция", &["hpl", "md", "markdown", "docx", "txt", "svg"]).pick_file() {
                    self.open_file(&f, None);
                }
            }
            if ui.button("Экспорт…").on_hover_text("PNG, SVG и G-code всех страниц + текст").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.export_all(&dir);
                }
            }
            ui.separator();
            if ui.button("🎲 Другой вариант почерка").on_hover_text("Новая случайность: буквы и строки лягут по-другому").clicked() {
                self.s.seed = self.s.seed.wrapping_add(1);
                self.relayout();
            }
            ui.label(format!("{} стр.", self.pages.len()));
        });
    }

    fn export_all(&mut self, dir: &std::path::Path) {
        let reg = self.reg.clone().unwrap_or_else(|| Registration::one_point(&self.s.machine, p(0.0, 0.0), p(0.0, self.s.page.height_mm)));
        for pg in &self.pages {
            let base = dir.join(format!("page-{:02}", pg.number));
            if let Err(e) = render::page_png(pg, &self.s.page, 8.0, &base.with_extension("png")) {
                self.error = Some(e);
            }
            let _ = std::fs::write(base.with_extension("svg"), render::page_svg(pg, &self.s.page, true));
            let _ = std::fs::write(base.with_extension("nc"), page_gcode(pg, &self.s.machine, &reg, 0).0.join("\n"));
        }
        let _ = std::fs::write(dir.join("lecture.txt"), doc::to_plain_text(&doc::parse(&self.src)));
        self.prompt = Prompt::Info(format!("Сохранено в {}", dir.display()));
    }

    fn style_panel(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Почерк");
            let st = &mut self.s.style;
            changed |= ui.add(egui::Slider::new(&mut st.x_height_mm, 1.6..=4.0).text("высота строчных, мм")).changed();
            changed |= ui.add(egui::Slider::new(&mut st.line_pitch_mm, 5.0..=12.0).text("шаг строк, мм")).changed();
            changed |= ui.add(egui::Slider::new(&mut st.mess, 0.0..=1.0).text("неровность")).changed();
            changed |= ui.add(egui::Slider::new(&mut st.lazy, 0.0..=1.2).text("небрежность (гирлянды)")).changed();
            changed |= ui.add(egui::Slider::new(&mut st.width, 0.8..=2.4).text("ширина букв")).changed();
            changed |= ui.add(egui::Slider::new(&mut st.slant_add_deg, -15.0..=15.0).text("доп. наклон, °")).changed();
            changed |= ui.add(egui::Slider::new(&mut st.letter_spacing, -0.1..=0.5).text("между буквами")).changed();
            changed |= ui.add(egui::Slider::new(&mut st.word_spacing, 0.3..=3.0).text("между словами")).changed();
            changed |= ui.add(egui::Slider::new(&mut st.spread, 0.0..=1.0).text("растягивать строки до края")).changed();
            changed |= ui.add(egui::Slider::new(&mut st.wander_mm, 0.0..=25.0).text("начало строк гуляет, мм")).changed();
            changed |= ui.add(egui::Slider::new(&mut st.math_scale, 0.8..=2.0).text("формулы крупнее, ×")).changed();
            changed |= ui.checkbox(&mut st.join, "соединять буквы").changed();
            if ui.button("Почерк по образцам (сбросить ползунки)").on_hover_text("вернуть настройки почерка, подобранные по фото тетради").clicked() {
                *st = handplot_core::text::HandStyle::default();
                changed = true;
            }
            ui.separator();
            ui.heading("Тетрадь");
            let pg = &mut self.s.page;
            ui.horizontal(|ui| {
                ui.label("лист, мм");
                changed |= ui.add(egui::DragValue::new(&mut pg.width_mm).range(80.0..=300.0)).changed();
                ui.label("×");
                changed |= ui.add(egui::DragValue::new(&mut pg.height_mm).range(80.0..=300.0)).changed();
            });
            ui.horizontal(|ui| {
                if ui.button("A5").clicked() {
                    pg.width_mm = 148.0;
                    pg.height_mm = 210.0;
                    changed = true;
                }
                if ui.button("A4").clicked() {
                    pg.width_mm = 210.0;
                    pg.height_mm = 297.0;
                    changed = true;
                }
            });
            changed |= ui.add(egui::Slider::new(&mut pg.cell_mm, 4.0..=10.0).text("клетка, мм")).changed();
            changed |= ui.add(egui::Slider::new(&mut pg.margin_spiral, 0.0..=25.0).text("поле у пружины")).changed();
            changed |= ui.add(egui::Slider::new(&mut pg.margin_outer, 0.0..=20.0).text("внешнее поле")).changed();
            changed |= ui.add(egui::Slider::new(&mut pg.margin_top, 0.0..=25.0).text("сверху")).changed();
            changed |= ui.add(egui::Slider::new(&mut pg.margin_bottom, 0.0..=25.0).text("снизу")).changed();
            changed |= ui.checkbox(&mut pg.both_sides, "писать на обеих сторонах листа").changed();
            changed |= ui.checkbox(&mut pg.loose_sheets, "отдельные листы (без пружины)").changed();
            ui.separator();
            ui.label(egui::RichText::new("←/→ — листать, клик по странице — выбрать её для печати.").small());
        });
        if changed {
            self.relayout();
            self.s.save();
        }
    }

    fn notebook(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if ui.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
            self.next_spread();
        }
        if ui.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
            self.prev_spread();
        }
        if self.pages.is_empty() {
            ui.label("Пустая лекция");
            return;
        }
        // thumbnails strip
        egui::Panel::bottom("thumbs").exact_size(118.0).show(ui, |ui| {
            egui::ScrollArea::horizontal().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for i in 0..self.pages.len() {
                        if let Some(t) = self.texture(&ctx, i, false) {
                            let size = Vec2::new(70.0, 70.0 * self.s.page.height_mm as f32 / self.s.page.width_mm as f32);
                            let r = ui.add(egui::Image::new(&t).fit_to_exact_size(size).sense(Sense::click()));
                            if i == self.sel {
                                ui.painter().rect_stroke(r.rect.expand(2.0), 3.0, EStroke::new(2.0, Color32::from_rgb(30, 90, 200)), egui::StrokeKind::Outside);
                            }
                            if r.clicked() {
                                self.go(i);
                            }
                            r.on_hover_text(format!("стр. {}", i + 1));
                        }
                    }
                });
            });
        });
        egui::CentralPanel::default_margins().show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("◀").clicked() {
                    self.prev_spread();
                }
                let pg = &self.pages[self.sel];
                let side = match (pg.side, self.both()) {
                    (_, false) => "лист".to_string(),
                    (Side::Front, true) => "лицевая (справа от пружины)".into(),
                    (Side::Back, true) => "оборот (слева от пружины)".into(),
                };
                ui.label(egui::RichText::new(format!("Страница {} из {} · лист {} · {}", self.sel + 1, self.pages.len(), pg.sheet, side)).strong());
                if ui.button("▶").clicked() {
                    self.next_spread();
                }
            });
            let avail = ui.available_rect_before_wrap();
            let (pw, ph) = (self.s.page.width_mm as f32, self.s.page.height_mm as f32);
            let n = if self.both() { 2.0 } else { 1.0 };
            let gap = if self.both() { 14.0 } else { 0.0 };
            let scale = ((avail.width() - gap - 20.0) / (pw * n)).min((avail.height() - 10.0) / ph).max(0.5);
            let (w, h) = (pw * scale, ph * scale);
            let total_w = w * n + gap;
            let origin = Pos2::new(avail.center().x - total_w / 2.0, avail.top() + 4.0);
            let left_rect = Rect::from_min_size(origin, Vec2::new(w, h));
            let right_rect = if self.both() { Rect::from_min_size(origin + Vec2::new(w + gap, 0.0), Vec2::new(w, h)) } else { left_rect };
            let painter = ui.painter().clone();
            // notebook shadow + spine
            painter.rect_filled(Rect::from_min_max(left_rect.min, right_rect.max).expand(6.0), 6.0, Color32::from_gray(205));
            let draw_page = |this: &mut App, idx: Option<usize>, rect: Rect, squash: f32, anchor_left: bool| {
                let Some(i) = idx else {
                    painter.rect_filled(rect, 2.0, Color32::from_rgb(232, 230, 222));
                    return;
                };
                let Some(t) = this.texture(&ctx, i, true) else { return };
                let wq = rect.width() * squash;
                let r = if anchor_left { Rect::from_min_size(rect.min, Vec2::new(wq, rect.height())) } else { Rect::from_min_size(Pos2::new(rect.max.x - wq, rect.min.y), Vec2::new(wq, rect.height())) };
                let shade = (200.0 + 55.0 * squash) as u8;
                painter.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::from_gray(shade));
                if i == this.sel && this.flip.is_none() {
                    painter.rect_stroke(r, 2.0, EStroke::new(2.0, Color32::from_rgb(30, 90, 200)), egui::StrokeKind::Outside);
                }
            };
            // flip animation
            let mut animating = false;
            if let Some(f) = self.flip.as_ref().map(|f| Flip { from: f.from, to: f.to, start: f.start }) {
                let t = (f.start.elapsed().as_secs_f32() / 0.5).min(1.0);
                let forward = f.to > f.from;
                let (fl, fr) = self.spread_of(f.from);
                let (tl, tr) = self.spread_of(f.to);
                if t >= 1.0 {
                    self.flip = None;
                } else if self.both() {
                    animating = true;
                    if forward {
                        // under: old left + new right; turning sheet: old right shrinks, then new left grows
                        draw_page(self, fl, left_rect, 1.0, true);
                        draw_page(self, tr, right_rect, 1.0, true);
                        if t < 0.5 {
                            draw_page(self, fr, right_rect, 1.0 - t * 2.0, true);
                        } else {
                            draw_page(self, tl, left_rect, (t - 0.5) * 2.0, false);
                        }
                    } else {
                        draw_page(self, tl, left_rect, 1.0, true);
                        draw_page(self, fr, right_rect, 1.0, true);
                        if t < 0.5 {
                            draw_page(self, fl, left_rect, 1.0 - t * 2.0, false);
                        } else {
                            draw_page(self, tr, right_rect, (t - 0.5) * 2.0, true);
                        }
                    }
                } else {
                    animating = true;
                    let k = if forward { 1.0 - t } else { t };
                    draw_page(self, Some(f.to), left_rect, 1.0, true);
                    draw_page(self, Some(if forward { f.from } else { f.to }), left_rect, k.max(0.001), true);
                }
            }
            if !animating {
                let (l, r) = self.spread_of(self.sel);
                if self.both() {
                    draw_page(self, l, left_rect, 1.0, true);
                }
                draw_page(self, r.or(Some(self.sel)), right_rect, 1.0, true);
            }
            if self.both() {
                // spiral rings
                let x = left_rect.max.x + gap / 2.0;
                let mut y = left_rect.min.y + 8.0;
                while y < left_rect.max.y - 4.0 {
                    painter.circle_stroke(Pos2::new(x, y), 5.0, EStroke::new(2.2, Color32::from_gray(120)));
                    y += 8.5 * scale;
                }
            }
            // click to select page
            let resp = ui.allocate_rect(Rect::from_min_max(left_rect.min, right_rect.max), Sense::click());
            if resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let (l, r) = self.spread_of(self.sel);
                    if self.both() && left_rect.contains(pos) {
                        if let Some(l) = l {
                            self.sel = l;
                        }
                    } else if let Some(r) = r {
                        self.sel = r;
                    }
                }
            }
            if animating {
                ctx.request_repaint();
            }
        });
    }

    fn plotter_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Плоттер");
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("port")
                    .width(170.0)
                    .selected_text(if self.port.is_empty() { "порт…" } else { &self.port })
                    .show_ui(ui, |ui| {
                        for p in &self.ports {
                            let label = format!("{}{}", if p.is_ch340 { "★ " } else { "" }, p.path);
                            ui.selectable_value(&mut self.port, p.path.clone(), label).on_hover_text(&p.desc);
                        }
                    });
                if ui.button("⟳").on_hover_text("обновить список портов").clicked() {
                    self.ports = list_ports();
                }
            });
            ui.horizontal(|ui| {
                if !self.connected {
                    if ui.button("Подключить").clicked() && !self.port.is_empty() {
                        self.s.port = Some(self.port.clone());
                        self.s.save();
                        let port = self.port.clone();
                        self.send(ToPlotter::Connect(port));
                    }
                } else if ui.button("Отключить").clicked() {
                    self.send(ToPlotter::Disconnect);
                }
                let (txt, col) = match &self.status {
                    Some(s) if self.connected => {
                        let c = if s.state.starts_with("Idle") {
                            Color32::from_rgb(20, 140, 60)
                        } else if s.state.starts_with("Alarm") || s.rx_fault.unwrap_or(0) != 0 {
                            Color32::RED
                        } else {
                            Color32::from_rgb(200, 120, 0)
                        };
                        (s.state.clone(), c)
                    }
                    _ => ("не подключён".into(), Color32::GRAY),
                };
                ui.colored_label(col, txt);
            });
            if let Some(w) = self.wpos {
                ui.monospace(format!("X {:8.2}  Y {:8.2}  Z {:6.2}", w[0], w[1], w[2]));
            }
            if let Some(e) = &self.plot_err {
                ui.colored_label(Color32::RED, format!("Последняя команда не выполнена: {e}"));
            }
            let mut unlock = false;
            if let Some(s) = &self.status {
                if s.rx_fault.unwrap_or(0) != 0 {
                    ui.colored_label(Color32::RED, "RXFault: проверьте кабель, выключите питание до погасания индикатора и включите снова.");
                } else if self.connected && s.raw.contains("StopLock") {
                    ui.colored_label(
                        Color32::RED,
                        "Плоттер остановлен аварийно (StopLock). Снять блокировку нельзя: нажмите «Отключить», выключите питание плоттера до погасания индикатора, включите, подключитесь снова и сделайте привязку заново.",
                    );
                } else if self.connected && s.state.starts_with("Alarm") {
                    ui.colored_label(Color32::RED, "Авария (Alarm): положение могло сбиться. Снимите блокировку и заново сделайте привязку.");
                    unlock = ui.button("Снять блокировку ($X)").clicked();
                }
            }
            if unlock {
                self.send(ToPlotter::Commands(vec!["$X".into()]));
                self.reg = None;
                self.corners.clear();
            }
            ui.separator();

            ui.label(egui::RichText::new("Ручное перемещение").strong());
            if !self.connected {
                ui.colored_label(Color32::from_rgb(200, 120, 0), "Сначала выберите порт (★ usbserial) и нажмите «Подключить».");
            }
            ui.label(egui::RichText::new("Стрелки двигают каретку по листу, Z+ / Z− — держатель ручки вверх / вниз (за один щелчок не больше 2 мм). Шаг выберите ниже.").small());
            ui.horizontal(|ui| {
                ui.label("шаг");
                for st in [0.1, 1.0, 10.0] {
                    ui.selectable_value(&mut self.jog_step, st, format!("{st} мм"));
                }
            });
            let st = self.jog_step;
            let feed = if st >= 10.0 { 3000.0 } else { 800.0 };
            let mm = self.s.machine.clone();
            // arrows as seen standing in front of the plotter
            let dx_right = if mm.x_right { st } else { -st };
            let dy_away = if mm.y_up { st } else { -st };
            let zs = st.min(2.0);
            // never push the pen above its spring rest (it would strain the motor)
            let z_up_room = match (self.z_rest, self.wpos) {
                (Some(r), Some(w)) => ((w[2] - r) * -mm.up_sign()).max(0.0),
                _ => 0.0,
            };
            let mut jog = None;
            egui::Grid::new("jog").show(ui, |ui| {
                ui.label("");
                if ui.button(" ↑ ").on_hover_text("каретку от себя").clicked() {
                    jog = Some((0.0, dy_away, 0.0, feed));
                }
                ui.label("");
                if ui.add_enabled(z_up_room > 0.005, egui::Button::new("ручка ⇡")).on_hover_text("поднять ручку (выше верхнего положения нельзя)").on_disabled_hover_text("ручка уже в верхнем положении").clicked() {
                    jog = Some((0.0, 0.0, mm.up_sign() * zs.min(z_up_room), 300.0));
                }
                ui.end_row();
                if ui.button(" ← ").on_hover_text("каретку влево").clicked() {
                    jog = Some((-dx_right, 0.0, 0.0, feed));
                }
                ui.label("");
                if ui.button(" → ").on_hover_text("каретку вправо").clicked() {
                    jog = Some((dx_right, 0.0, 0.0, feed));
                }
                if ui.button("ручка ⇣").on_hover_text("опустить ручку на шаг (не больше 2 мм); у бумаги берите шаг 0.1").clicked() {
                    jog = Some((0.0, 0.0, -mm.up_sign() * zs, 200.0));
                }
                ui.end_row();
                ui.label("");
                if ui.button(" ↓ ").on_hover_text("каретку к себе").clicked() {
                    jog = Some((0.0, -dy_away, 0.0, feed));
                }
                ui.end_row();
            });
            if let Some((dx, dy, dz, feed)) = jog {
                self.send(ToPlotter::Jog { dx, dy, dz, feed });
            }
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(if self.holding { "моторы под током" } else { "моторы отпущены" }).small());
                if ui
                    .add_enabled(self.connected && self.holding && self.progress.is_none(), egui::Button::new("Отпустить моторы"))
                    .on_hover_text("ручка уйдёт вверх, ток с моторов снимется (тихо). Каретку тогда можно сдвинуть рукой — не трогайте её, если привязка уже сделана. Сами отпускаются через 10 с, если ручка вверху и плоттер стоит (во время печати страницы — нет).")
                    .clicked()
                {
                    self.send(ToPlotter::Release);
                }
            });

            ui.separator();
            ui.label(egui::RichText::new("Перо").strong());
            let unset = self.s.machine.pen_depth <= 0.0;
            if unset {
                ui.colored_label(
                    Color32::from_rgb(200, 120, 0),
                    "Высота касания ещё не задана: кнопкой «ручка ⇣» опустите ручку, пока кончик не коснётся бумаги (у бумаги шаг 0.1), и нажмите «Здесь касание».",
                );
            }
            let wz = self.wpos.map(|w| w[2]);
            let rest = self.z_rest;
            let m = &mut self.s.machine;
            let mut ch = false;
            ui.horizontal(|ui| {
                ui.label("касание ниже верха на");
                ch |= ui.add(egui::DragValue::new(&mut m.pen_depth).speed(0.05).range(0.0..=30.0).suffix(" мм")).changed();
                if ui
                    .add_enabled(wz.is_some() && rest.is_some(), egui::Button::new("Здесь касание"))
                    .on_hover_text("запомнить текущую высоту ручки как касание бумаги")
                    .clicked()
                {
                    m.pen_depth = (wz.unwrap() - rest.unwrap()).abs();
                    ch = true;
                }
            });
            if let Some(r) = rest {
                if ch {
                    m.set_rest(r);
                }
            }
            ui.horizontal(|ui| {
                ui.label("письмо, мм/мин");
                ch |= ui.add(egui::DragValue::new(&mut m.feed_draw).speed(20.0).range(200.0..=6000.0)).changed();
                ui.label("переезд");
                ch |= ui.add(egui::DragValue::new(&mut m.feed_travel).speed(20.0).range(300.0..=8000.0)).changed();
            });
            let (zu, zd, fz, up) = (m.z_up, m.z_down, m.feed_z, if m.z_up >= m.z_down { 1.0 } else { -1.0 });
            if ch {
                self.s.save();
            }
            let ready = !unset && rest.is_some();
            ui.horizontal(|ui| {
                if ui.add_enabled(rest.is_some(), egui::Button::new("Ручка вверх")).clicked() {
                    self.send(ToPlotter::Commands(vec!["G21".into(), "G90".into(), format!("G1 Z{zu:.3} F{fz:.0}")]));
                }
                if ui.add_enabled(ready, egui::Button::new("Ручка на бумагу")).on_disabled_hover_text("сначала задайте высоту касания").clicked() {
                    self.send(ToPlotter::Commands(vec!["G21".into(), "G90".into(), format!("G1 Z{:.3} F{fz:.0}", zd + up * 0.4), format!("G1 Z{zd:.3} F150")]));
                }
            });

            ui.separator();
            ui.label(egui::RichText::new(format!("Привязка к странице {}", self.sel + 1)).strong());
            ui.label(
                egui::RichText::new(
                    "Ручка вверху. Наведите кончик на любой угол страницы → «Запомнить угол», и так 4 угла в любом порядке. Какой угол какой, программа поймёт сама; укажите только, куда смотрит верх страницы. За отмеченные углы каретка не поедет.",
                )
                .small(),
            );
            ui.horizontal(|ui| {
                ui.label("верх страницы:");
                for t in PageTop::ALL {
                    ui.selectable_value(&mut self.page_top, t, t.name());
                }
            });
            let rest = self.z_rest;
            let mut goto = None;
            let mut remove = None;
            let mut refine = None;
            ui.horizontal(|ui| {
                let n = self.corners.len();
                if ui
                    .add_enabled(self.wpos.is_some() && n < 4, egui::Button::new(if n < 4 { format!("Запомнить угол ({}/4)", n + 1) } else { "4 угла отмечены".to_string() }))
                    .on_hover_text("запомнить текущее положение кончика как угол страницы")
                    .clicked()
                {
                    let w = self.wpos.unwrap();
                    self.corners.push(p(w[0], w[1]));
                }
                if n > 0 && ui.small_button("сбросить все").clicked() {
                    self.corners.clear();
                }
            });
            // names once all four are there
            let sorted = if self.corners.len() == 4 {
                Some(sort_corners([self.corners[0], self.corners[1], self.corners[2], self.corners[3]], &self.s.machine, self.page_top))
            } else {
                None
            };
            let names = ["верхний левый", "верхний правый", "нижний правый", "нижний левый"];
            for (i, q) in self.corners.iter().enumerate() {
                ui.horizontal(|ui| {
                    let name = sorted.and_then(|c| c.iter().position(|x| x == q)).map(|k| names[k]).unwrap_or("угол");
                    ui.monospace(format!("{}. {:7.1}, {:7.1}", i + 1, q.x, q.y));
                    ui.label(name);
                    if ui.add_enabled(rest.is_some() && self.progress.is_none(), egui::Button::new("к углу")).on_hover_text("ручка поднимется, каретка поедет к этому углу").clicked() {
                        goto = Some(*q);
                    }
                    if ui.add_enabled(self.wpos.is_some(), egui::Button::new("уточнить")).on_hover_text("заменить этот угол текущим положением кончика").clicked() {
                        refine = Some(i);
                    }
                    if ui.small_button("удалить").on_hover_text("удалить угол").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = refine {
                let w = self.wpos.unwrap();
                self.corners[i] = p(w[0], w[1]);
            }
            if let Some(i) = remove {
                self.corners.remove(i);
            }
            if let (Some(q), Some(r)) = (goto, rest) {
                let fz = self.s.machine.feed_z;
                let ft = self.s.machine.feed_travel.min(2500.0);
                self.send(ToPlotter::Commands(vec!["G21".into(), "G90".into(), format!("G1 Z{r:.3} F{fz:.0}"), format!("G1 X{:.3} Y{:.3} F{ft:.0}", q.x, q.y)]));
            }
            let (pw, ph) = (self.s.page.width_mm, self.s.page.height_mm);
            if let (Some(c), 4) = (sorted, self.corners.len()) {
                let size = corners_size(&c);
                let r = Registration::four_points(c, p(pw, ph));
                let off = (size.x / pw - 1.0).abs() > 0.03 || (size.y / ph - 1.0).abs() > 0.03;
                if off {
                    ui.colored_label(
                        Color32::from_rgb(200, 120, 0),
                        format!(
                            "По станку между углами {:.0} × {:.0} мм, а страница {:.0} × {:.0}. Если углы стоят по краю листа — ничего делать не нужно: страница впишется точно в углы. Значит, шаги/мм станка неточные (примерно $100={:.1}, $101={:.1} вместо 80 — проверьте линейкой).",
                            size.x,
                            size.y,
                            pw,
                            ph,
                            80.0 * pw / size.x,
                            80.0 * ph / size.y
                        ),
                    );
                    ui.label(egui::RichText::new("Если же лист другого размера или вы отметили не края листа:").small());
                    let mut field = None;
                    if ui
                        .button(format!("Это вся страница — размер {:.0} × {:.0}", size.x, size.y))
                        .on_hover_text("тетрадь другого размера: страница станет такой, поля у краёв останутся")
                        .clicked()
                    {
                        field = Some(false);
                    }
                    if ui
                        .button(format!("Это только поле для письма — писать в {:.0} × {:.0}", size.x, size.y))
                        .on_hover_text("вся страница не помещается в ход каретки: текст разложится внутри отмеченных углов, без своих полей (поля остаются за углами). Вернуть поля можно в разделе «Тетрадь».")
                        .clicked()
                    {
                        field = Some(true);
                    }
                    if let Some(only_field) = field {
                        let pg = &mut self.s.page;
                        pg.width_mm = (size.x * 2.0).round() / 2.0;
                        pg.height_mm = (size.y * 2.0).round() / 2.0;
                        if only_field {
                            pg.margin_spiral = 2.0;
                            pg.margin_outer = 2.0;
                            pg.margin_top = 2.0;
                            pg.margin_bottom = 2.0;
                        }
                        self.s.save();
                        self.relayout();
                    }
                } else if let Some(n) = &r.note {
                    ui.colored_label(Color32::from_rgb(200, 80, 0), n);
                } else {
                    ui.colored_label(Color32::from_rgb(20, 140, 60), format!("углы в порядке: {:.0} × {:.0} мм ✓", size.x, size.y));
                }
                self.reg = Some(r);
                self.reg_for_page = Some(self.sel);
            } else {
                self.reg = None;
            }
            if self.corners != self.s.corners || self.page_top != self.s.page_top {
                self.s.corners = self.corners.clone();
                self.s.page_top = self.page_top;
                self.s.save();
            }
            if !self.corners.is_empty() {
                ui.label(egui::RichText::new("Углы сохраняются. Если плоттер выключали или каретку двигали рукой — проверьте их кнопкой «к углу» или отметьте заново.").small());
            }
            let have_reg = self.reg.is_some();
            ui.horizontal(|ui| {
                if ui.add_enabled(have_reg, egui::Button::new("Обвести страницу")).on_hover_text("ручка поднята: каретка пройдёт по краю страницы через отмеченные углы").clicked() {
                    let g = trace_page(&self.s.machine, self.reg.as_ref().unwrap(), p(pw, ph));
                    self.start_job("обвод страницы".into(), g);
                }
                if ui.add_enabled(have_reg, egui::Button::new("Обвести текст")).on_hover_text("ручка поднята: рамка вокруг того, что будет написано на этой странице").clicked() {
                    let g = trace_outline(&self.pages[self.sel], &self.s.machine, self.reg.as_ref().unwrap());
                    self.start_job("обвод текста".into(), g);
                }
                if ui.add_enabled(have_reg, egui::Button::new("Тест: квадрат 5 мм")).clicked() {
                    let (x0, _) = self.s.page.text_x(self.pages[self.sel].side);
                    let g = test_square(&self.s.machine, self.reg.as_ref().unwrap(), p(x0, 4.0), 5.0);
                    self.start_job("тестовый квадрат".into(), g);
                }
            });
            ui.horizontal(|ui| {
                if ui.add_enabled(self.wpos.is_some(), egui::Button::new("Парковка = здесь")).on_hover_text("Сюда каретка отъедет после страницы, чтобы перелистнуть").clicked() {
                    let w = self.wpos.unwrap();
                    self.s.machine.park = Some((w[0], w[1]));
                    self.s.save();
                }
                if let Some((x, y)) = self.s.machine.park {
                    ui.monospace(format!("{x:.0}, {y:.0}"));
                }
            });

            ui.separator();
            ui.label(egui::RichText::new("Печать").strong());
            let busy = self.progress.is_some();
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy && have_reg, egui::Button::new(format!("▶ Печатать стр. {}", self.sel + 1))).clicked() {
                    self.print_page(self.sel, 0);
                }
                if let Some(k) = self.last_stroke {
                    if ui.add_enabled(!busy && have_reg, egui::Button::new(format!("продолжить со штриха {k}"))).clicked() {
                        self.print_page(self.sel, k);
                    }
                }
            });
            if let Some((d, t, label)) = self.progress.clone() {
                ui.add(egui::ProgressBar::new(d as f32 / t.max(1) as f32).text(format!("{label}: {d}/{t}")));
                ui.horizontal(|ui| {
                    if ui.button("⏸ Пауза").on_hover_text("доделает несколько штрихов, поднимет перо и будет ждать").clicked() {
                        self.send(ToPlotter::Pause);
                    }
                    if ui.button("⏵ Дальше").on_hover_text("опустит перо и продолжит с того же места").clicked() {
                        self.send(ToPlotter::Resume);
                    }
                    if ui.button("⏹ Стоп").on_hover_text("остановит печать и поднимет перо; продолжить можно со штриха k").clicked() {
                        self.send(ToPlotter::Abort);
                    }
                    if ui
                        .button(egui::RichText::new("⛔ Авария").color(Color32::RED))
                        .on_hover_text("мгновенная остановка моторов. На этом плоттере после неё нужно выключить и включить питание и заново сделать привязку")
                        .clicked()
                    {
                        self.send(ToPlotter::EmergencyStop);
                    }
                });
            }
            let pg = &self.pages[self.sel];
            let reg = self.reg.clone().unwrap_or_else(|| Registration::one_point(&self.s.machine, p(0.0, 0.0), p(0.0, 0.0)));
            let (_, info) = page_gcode(pg, &self.s.machine, &reg, 0);
            ui.label(egui::RichText::new(format!("{} штрихов, {:.1} м линий, ≈{:.0} мин", info.strokes, info.draw_mm / 1000.0, info.est_minutes)).small());
            if self.reg.is_some() {
                for w in &info.warnings {
                    ui.colored_label(Color32::from_rgb(200, 80, 0), w);
                }
            }

            ui.separator();
            ui.collapsing("Станок", |ui| {
                let m = &mut self.s.machine;
                let mut ch = false;
                ui.horizontal(|ui| {
                    ui.label("поле, мм");
                    ch |= ui.add(egui::DragValue::new(&mut m.bed_w)).changed();
                    ui.label("×");
                    ch |= ui.add(egui::DragValue::new(&mut m.bed_h)).changed();
                });
                ch |= ui.add(egui::Slider::new(&mut m.z_hop, 0.3..=3.0).text("короткий подъём, мм")).changed();
                ch |= ui.add(egui::Slider::new(&mut m.land_mm, 0.0..=1.5).text("мягкая посадка, мм")).changed();
                ch |= ui.add(egui::Slider::new(&mut m.feed_z_land, 30.0..=600.0).text("посадка, мм/мин")).changed();
                ch |= ui.checkbox(&mut m.x_right, "+X станка едет вправо (если стоять перед плоттером)").changed();
                ch |= ui.checkbox(&mut m.y_up, "+Y станка едет от себя").changed();
                ch |= ui.checkbox(&mut m.z_plus_down, "+Z опускает ручку").changed();
                if ch {
                    self.s.save();
                }
                ui.label(egui::RichText::new("Шаги/мм: проедьте 40 мм, измерьте линейкой и введите в консоль $100=… / $101=… (новое = текущее × 40 / измерено).").small());
            });
            ui.collapsing("Консоль GRBL", |ui| {
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut self.console).hint_text("$I, $$, $G, G0 X10…").desired_width(170.0));
                    let go = ui.button("→").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    if go && !self.console.trim().is_empty() {
                        let c = self.console.trim().to_string();
                        if c == "?" {
                            self.send(ToPlotter::Commands(vec![]));
                        } else {
                            self.send(ToPlotter::Commands(vec![c]));
                        }
                        self.console.clear();
                    }
                });
                egui::ScrollArea::vertical().max_height(220.0).stick_to_bottom(true).show(ui, |ui| {
                    for l in self.log.iter().rev().take(300).collect::<Vec<_>>().into_iter().rev() {
                        ui.label(egui::RichText::new(l).monospace().small());
                    }
                });
            });
        });
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("syntax").default_size(300.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("Разметка");
                ui.label(egui::RichText::new(SYNTAX).monospace().small());
            });
        });
        egui::CentralPanel::default_margins().show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Применить").clicked() {
                    self.src = self.edit.clone();
                    self.relayout();
                }
                if ui.button("Сохранить как…").clicked() {
                    if let Some(f) = rfd::FileDialog::new().set_file_name("lecture.hpl").save_file() {
                        if let Err(e) = std::fs::write(&f, &self.edit) {
                            self.error = Some(e.to_string());
                        }
                        self.src_path = Some(f);
                    }
                }
                if let Some(p) = &self.src_path {
                    ui.label(p.display().to_string());
                }
            });
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut self.edit).code_editor().desired_width(f32::INFINITY).desired_rows(40));
            });
        });
    }

    fn font_tab(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default_margins().show(ui, |ui| {
            ui.heading(format!("Почерк: {}", self.font.name));
            ui.horizontal(|ui| {
                if ui.button("Встроенный (по фото тетради)").clicked() {
                    self.font = builtin();
                    self.s.font_path = None;
                    self.s.save();
                    self.relayout();
                }
                if ui.button("Загрузить шрифт JSON…").clicked() {
                    if let Some(f) = rfd::FileDialog::new().add_filter("шрифт", &["json"]).pick_file() {
                        self.s.font_path = Some(f.display().to_string());
                        self.font = self.s.font();
                        self.s.save();
                        self.relayout();
                    }
                }
                if ui.button("Экспорт JSON…").on_hover_text("Формат для другого ИИ-агента или ручной правки").clicked() {
                    if let Some(f) = rfd::FileDialog::new().set_file_name("handfont.json").save_file() {
                        let _ = std::fs::write(f, self.font.to_json());
                    }
                }
            });
            ui.separator();
            ui.label(egui::RichText::new("Свой почерк из шаблона").strong());
            ui.label("1. Сохраните шаблон (4 листа A4) и распечатайте. 2. Впишите каждую букву в 3 клетки синей ручкой. 3. Сфотографируйте листы сверху целиком и выберите фото по порядку.");
            ui.horizontal(|ui| {
                if ui.button("Сохранить шаблон…").clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        for pg in 0..template::page_count(3) {
                            let _ = std::fs::write(dir.join(format!("template-{}.svg", pg + 1)), template::template_svg(3, pg));
                        }
                        self.prompt = Prompt::Info(format!("Шаблон сохранён в {}", dir.display()));
                    }
                }
                if ui.button("Импорт фото шаблона…").clicked() {
                    if let Some(files) = rfd::FileDialog::new().add_filter("фото", &["jpg", "jpeg", "png"]).pick_files() {
                        let mut files = files;
                        files.sort();
                        match template::import_pages(&files, 3, "Мой почерк") {
                            Ok((font, rep)) => {
                                let dir = Settings::path().parent().unwrap().to_path_buf();
                                let _ = std::fs::create_dir_all(&dir);
                                let fp = dir.join("my-hand.json");
                                let _ = std::fs::write(&fp, font.to_json());
                                self.s.font_path = Some(fp.display().to_string());
                                self.font = self.s.font();
                                self.s.save();
                                self.relayout();
                                self.prompt = Prompt::Info(format!(
                                    "Импортировано {} знаков ({} образцов), пустых клеток {}, наклон {:.1}°.\n{}",
                                    rep.glyphs,
                                    rep.samples,
                                    rep.empty_cells,
                                    rep.slant_deg,
                                    rep.notes.join("\n")
                                ));
                            }
                            Err(e) => self.error = Some(e),
                        }
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Проба:");
                if ui.add(egui::TextEdit::singleline(&mut self.font_preview).desired_width(f32::INFINITY)).changed() {
                    self.font_tex = None;
                }
            });
            if self.font_tex.is_none() {
                let mut src = String::from("@header Образец | почерка\n\n");
                let chars: Vec<char> = "абвгдеёжзийклмнопрстуфхцчшщъыьэюяАБВГДЕЖЗИКЛМНОПРСТУФХЦЧШЩЭЮЯ0123456789".chars().collect();
                for chunk in chars.chunks(22) {
                    src += &format!(">{}\n\n", chunk.iter().map(|c| format!("{c} ")).collect::<String>());
                }
                src += &format!("{}\n", self.font_preview);
                let mut s = self.s.clone();
                s.page.both_sides = false;
                let pages = compose(&src, &self.font, &s);
                if let Some(pg) = pages.first() {
                    let (w, h, data) = render::page_rgba(pg, &s.page, 5.0, true);
                    self.font_tex = Some(ui.ctx().load_texture("font", ColorImage::from_rgba_premultiplied([w as usize, h as usize], &data), TextureOptions::LINEAR));
                }
            }
            if let Some(t) = &self.font_tex {
                let avail = ui.available_size();
                let ar = self.s.page.height_mm as f32 / self.s.page.width_mm as f32;
                let w = avail.x.min(avail.y / ar);
                ui.add(egui::Image::new(t).fit_to_exact_size(Vec2::new(w, w * ar)));
            }
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(e) = self.error.clone() {
            let mut close = false;
            egui::Window::new("Внимание").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_TOP, [0.0, 40.0]).show(ctx, |ui| {
                ui.label(&e);
                if ui.button("Понятно").clicked() {
                    close = true;
                }
            });
            if close {
                self.error = None;
            }
        }
        match &self.prompt {
            Prompt::None => {}
            Prompt::Info(t) => {
                let t = t.clone();
                let mut close = false;
                egui::Window::new("Готово").collapsible(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                    ui.label(t);
                    close = ui.button("OK").clicked();
                });
                if close {
                    self.prompt = Prompt::None;
                }
            }
            Prompt::NextPage { done } => {
                let done = *done;
                let next = done + 1;
                let mut action = 0;
                egui::Window::new("Страница готова").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                    ui.label(egui::RichText::new(format!("Страница {} написана, каретка в парковке.", done + 1)).strong());
                    if next < self.pages.len() {
                        let pg = &self.pages[next];
                        let how = match (pg.side, self.both()) {
                            (Side::Back, true) => "Переверните лист: следующая — ОБОРОТ (левая сторона, пружина справа). Отогните тетрадь, чтобы страница лежала ровно.",
                            (Side::Front, true) => "Перелистните: следующая — лицевая сторона нового листа (пружина слева).",
                            _ => "Положите следующий лист.",
                        };
                        ui.label(format!("Дальше: страница {} (лист {}). {}", next + 1, pg.sheet, how));
                        ui.label(egui::RichText::new("Если тетрадь сдвинулась — сделайте привязку заново (A и B).").small());
                        ui.horizontal(|ui| {
                            if ui.button("Привязать заново").clicked() {
                                action = 1;
                            }
                            if ui.button(format!("Привязка та же — печатать стр. {}", next + 1)).clicked() {
                                action = 2;
                            }
                            if ui.button("Позже").clicked() {
                                action = 3;
                            }
                        });
                    } else {
                        ui.label("Это была последняя страница лекции. 🎉");
                        if ui.button("Закрыть").clicked() {
                            action = 3;
                        }
                    }
                });
                match action {
                    1 => {
                        self.corners.clear();
                        self.reg = None;
                        self.go(next);
                        self.prompt = Prompt::None;
                    }
                    2 => {
                        self.go(next);
                        self.prompt = Prompt::None;
                        self.print_page(next, 0);
                    }
                    3 => self.prompt = Prompt::None,
                    _ => {}
                }
            }
        }
    }
}

impl eframe::App for App {
    fn on_exit(&mut self) {
        // pen up on its spring and motors off before the program goes away
        if self.connected {
            let _ = self.worker.tx.send(ToPlotter::Disconnect);
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(4) {
                if let Ok(FromPlotter::Disconnected) = self.worker.rx.recv_timeout(Duration::from_millis(100)) {
                    break;
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_plotter();
        self.poll_inbox();
        // quiet and cool: with the pen up the spring holds it, so the motors are
        // released after 10 s of nothing; with the pen down (measuring the touch
        // height) only after 2 minutes. Never during a page: releasing between
        // strokes would let the pen pop up and rewrite the board's $1 hundreds
        // of times per page.
        let pen_up = match (self.wpos, self.z_rest) {
            (Some(w), Some(r)) => (w[2] - r).abs() < 0.05,
            _ => false,
        };
        let idle_for = if pen_up { Duration::from_secs(10) } else { Duration::from_secs(120) };
        let idle_state = self.status.as_ref().map(|s| s.state.starts_with("Idle")).unwrap_or(false);
        if self.connected && self.holding && idle_state && self.progress.is_none() && self.last_cmd.elapsed() > idle_for {
            self.send(ToPlotter::Release);
            self.holding = false;
        }
        // a lecture file dragged onto the window opens it (not while printing)
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| p.is_file()).collect());
        if let Some(f) = dropped.last() {
            if self.progress.is_none() {
                self.open_file(f, None);
            }
        }
        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::Panel::right("plotter").default_size(330.0).show(ui, |ui| self.plotter_panel(ui));
        match self.tab {
            Tab::Notebook => {
                egui::Panel::left("style").default_size(250.0).show(ui, |ui| self.style_panel(ui));
                self.notebook(ui);
            }
            Tab::Editor => self.editor(ui),
            Tab::Font => self.font_tab(ui),
        }
        self.dialogs(&ctx);
        ctx.request_repaint_after(Duration::from_millis(if self.connected { 150 } else { 500 }));
    }
}

pub fn run(open: Option<PathBuf>) -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1400.0, 900.0]).with_title("handplot — рукописные лекции"),
        ..Default::default()
    };
    eframe::run_native("handplot", opts, Box::new(move |cc| Ok(Box::new(App::new(cc, open)))))
}

const SYNTAX: &str = r"@header Лекция 1 | 07.09.26
# Заголовок по центру
## Подзаголовок (подчёркнут)
### Подзаголовок без черты

Абзац. Строки склеиваются,
пустая строка — новый абзац.
>Абзац без красной строки.
__подчёркнуто__, формула $\sigma_n$,
неразрывно: $T=0$~К

- пункт списка
1) пункт с номером

$$ j = \sigma E $$ [box] (1.1)
$$ \frac{a}{b} \sqrt{x} x_n^2 $$

::: figure 40     (высота, мм)
line x1 y1 x2 y2 [dash] [->|<->]
path x1 y1 … [closed] [dash]
curve x1 y1 …   (плавно)
rect x y w h
box x y w h Текст / вторая
circle cx cy r
arc cx cy r a0 a1 [->]
dot x y   term x y
hatch x y w h n  (зона)
axes x0 y0 w h $x$ $y$
func x0 y0 w h xmin xmax ymin ymax exp(-x)
res x1 y1 x2 y2  (резистор)
src x y r up|down|left|right (ЭДС)
cell x y [v]     (батарея)
lattice cx cy 3 3 15 Si center=Sb free|hole
text x y [l|c|r] [s=0.8] Текст $f$
:::
---   новая страница
@skip 1   пропустить строку";
