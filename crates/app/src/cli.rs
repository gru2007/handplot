//! Command-line interface (also handy for remote debugging over SSH).

use handplot_core::{
    compose, doc,
    gcode::{page_gcode, Registration},
    geom::p,
    grbl::{list_ports, Link},
    render, template, Settings,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

const HELP: &str = "handplot — рукописные лекции на перьевом плоттере

  handplot [файл]                       окно программы (можно сразу с лекцией)
  Лекция: .hpl, .md (Markdown + $формулы$), .docx, .txt, .svg (схема)

  handplot render <лекция> <папка>      страницы в PNG + SVG + G-code + текст
  handplot import <лекция> <out.hpl>    перевести md/docx/txt/svg в разметку .hpl
  handplot queue <лекция>               отправить в открытое окно на печать
  handplot cmd --port … 'G91 G0 X1' …   команды GRBL с полным журналом обмена
  handplot specimen <файл.png>          образец почерка (все буквы)
  handplot list                         последовательные порты (CH340 первым)
  handplot status --port <порт>         состояние: ?, $I, $$, $G
  handplot send --port <порт> <файл.nc> [--dry-run]
                                        отправить проверенный G-code
  handplot template <папка> [образцов]  шаблон почерка (SVG, A4)
  handplot import-font <out.json> <фото1> [фото2 …] [--samples N]
                                        шрифт из фото заполненного шаблона
  handplot font-export <out.json>       встроенный почерк в JSON (формат для ИИ-агента)
  handplot docx <лекция.hpl> <out.docx> [--pages [--no-grid]]
                                        Word: печатный текст с формулами Word и рисунками,
                                        или --pages: рукописные страницы картинками
  handplot sim [--speed 10] [--fault rxfault:N|alarm:N|silent:N]
                                        эмулятор GRBL на виртуальном порту (без плоттера)
";

/// Any supported input (hpl, md, docx, txt, svg) as lecture markup;
/// import notes go to stderr.
fn read_any(file: &str) -> Result<String, String> {
    let im = handplot_core::import::import_file(Path::new(file))?;
    for n in &im.notes {
        eprintln!("Внимание: {n}");
    }
    Ok(im.hpl)
}

fn arg_value(args: &[String], key: &str) -> Option<String> {
    args.iter().position(|a| a == key).and_then(|i| args.get(i + 1).cloned())
}

pub fn run(args: Vec<String>) -> Result<(), String> {
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("help");
    let settings = Settings::load();
    match cmd {
        "render" => {
            let src = read_any(args.get(2).ok_or(HELP)?)?;
            let out = PathBuf::from(args.get(3).ok_or(HELP)?);
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            let font = settings.font();
            let pages = compose(&src, &font, &settings);
            let reg = Registration::one_point(&settings.machine, p(0.0, 0.0), p(0.0, settings.page.height_mm));
            for pg in &pages {
                let base = out.join(format!("page-{:02}", pg.number));
                render::page_png(pg, &settings.page, 8.0, &base.with_extension("png"))?;
                std::fs::write(base.with_extension("svg"), render::page_svg(pg, &settings.page, true)).map_err(|e| e.to_string())?;
                let (g, info) = page_gcode(pg, &settings.machine, &reg, 0);
                std::fs::write(base.with_extension("nc"), g.join("\n")).map_err(|e| e.to_string())?;
                println!(
                    "стр. {:2} (лист {}, {:?}): {} штрихов, {:.0} мм письма, ≈{:.1} мин",
                    pg.number, pg.sheet, pg.side, info.strokes, info.draw_mm, info.est_minutes
                );
            }
            std::fs::write(out.join("lecture.txt"), doc::to_plain_text(&doc::parse(&src))).map_err(|e| e.to_string())?;
            println!("Готово: {} стр. в {}", pages.len(), out.display());
            Ok(())
        }
        "specimen" => {
            let font = settings.font();
            let mut src = String::from("@header Образец почерка | 21.12.26\n\n");
            let chars: Vec<char> = font.glyphs.keys().flat_map(|k| k.chars()).collect();
            for chunk in chars.chunks(22) {
                let s: String = chunk.iter().map(|c| format!("{c} ")).collect();
                src += &format!(">{s}\n\n");
            }
            src += "Съешь же ещё этих мягких французских булок, да выпей чаю. Широкая электрификация южных губерний даст мощный толчок подъёму сельского хозяйства.\n\n";
            src += "$$ j = \\sigma E, \\quad \\rho = \\frac{1}{\\sigma_n + \\sigma_p} $$ [box] (1.1)\n";
            let pages = compose(&src, &font, &settings);
            let out = PathBuf::from(args.get(2).cloned().unwrap_or("specimen.png".into()));
            render::page_png(&pages[0], &settings.page, 10.0, &out)?;
            println!("{}", out.display());
            Ok(())
        }
        "list" => {
            for p in list_ports() {
                println!("{}{}  {}", if p.is_ch340 { "* " } else { "  " }, p.path, p.desc);
            }
            Ok(())
        }
        "status" => {
            let port = arg_value(&args, "--port").or(settings.port.clone()).ok_or("укажите --port /dev/cu.usbserial-…")?;
            let mut l = Link::open(&port).map_err(|e| e.to_string())?;
            if let Some(b) = &l.banner {
                println!("Баннер: {b}");
            }
            let st = l.status(Duration::from_secs(2));
            for line in l.log.drain(..) {
                println!("{line}");
            }
            let st = st.map_err(|e| e.to_string())?;
            println!("Состояние: {}  ({})", st.state, st.raw);
            if st.state.starts_with("Idle") {
                for q in ["$I", "$$", "$G"] {
                    match l.command(q, Duration::from_secs(3)) {
                        Ok(lines) => {
                            println!("{q}:");
                            for x in lines {
                                println!("  {x}");
                            }
                        }
                        Err(e) => println!("{q}: {e}"),
                    }
                }
            }
            Ok(())
        }
        "cmd" => {
            // one-off commands with the full exchange printed (remote debugging)
            let port = arg_value(&args, "--port").or(settings.port.clone()).ok_or("укажите --port /dev/cu.usbserial-…")?;
            let cmds: Vec<&String> = args.iter().skip(2).filter(|a| !a.starts_with("--") && Some(a.as_str()) != arg_value(&args, "--port").as_deref()).collect();
            let mut l = Link::open(&port).map_err(|e| e.to_string())?;
            let mut res = Ok(());
            for c in cmds {
                // 0x85 / 0x18 / ! / ~ : realtime bytes, as the window sends them
                if let Some(h) = c.strip_prefix("0x") {
                    if let Ok(b) = u8::from_str_radix(h, 16) {
                        let _ = l.realtime(b);
                        std::thread::sleep(Duration::from_millis(30));
                        let _ = l.pump();
                        continue;
                    }
                }
                if let Err(e) = l.command(c, Duration::from_secs(10)) {
                    res = Err(format!("{c}: {e}"));
                    break;
                }
            }
            // let the motion finish, then show where it ended
            let t = std::time::Instant::now();
            while t.elapsed() < Duration::from_secs(15) {
                std::thread::sleep(Duration::from_millis(150));
                match l.status(Duration::from_secs(2)) {
                    Ok(s) if s.state.starts_with("Idle") => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            for line in l.log.drain(..) {
                println!("{line}");
            }
            res
        }
        "send" => {
            let file = args.iter().skip(2).find(|a| !a.starts_with("--") && Some(a.as_str()) != arg_value(&args, "--port").as_deref()).ok_or(HELP)?;
            let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
            let lines: Vec<String> = text.lines().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            let (mut minx, mut miny, mut maxx, mut maxy) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for l in &lines {
                for tok in l.split_whitespace() {
                    if let Some(v) = tok.strip_prefix('X').and_then(|v| v.parse::<f64>().ok()) {
                        minx = minx.min(v);
                        maxx = maxx.max(v);
                    }
                    if let Some(v) = tok.strip_prefix('Y').and_then(|v| v.parse::<f64>().ok()) {
                        miny = miny.min(v);
                        maxy = maxy.max(v);
                    }
                }
            }
            let cmds = lines.iter().filter(|l| !l.starts_with(';')).count();
            println!("{cmds} команд, X {minx:.1}…{maxx:.1}, Y {miny:.1}…{maxy:.1} мм");
            if args.iter().any(|a| a == "--dry-run") {
                println!("--dry-run: ничего не отправлено");
                return Ok(());
            }
            let port = arg_value(&args, "--port").or(settings.port.clone()).ok_or("укажите --port")?;
            let mut l = Link::open(&port).map_err(|e| e.to_string())?;
            let st = l.status(Duration::from_secs(2)).map_err(|e| e.to_string())?;
            if !st.state.starts_with("Idle") {
                return Err(format!("Плоттер не в Idle: {}", st.raw));
            }
            let mut n = 0;
            for line in lines.iter().filter(|l| !l.starts_with(';')) {
                if let Err(e) = l.command(line, Duration::from_secs(30)) {
                    for x in l.log.drain(..).rev().take(10).collect::<Vec<_>>().into_iter().rev() {
                        eprintln!("{x}");
                    }
                    return Err(format!("стоп на строке {} «{line}»: {e}", n + 1));
                }
                n += 1;
                if n % 50 == 0 {
                    eprint!("\r{n}/{cmds}");
                }
            }
            let s = l.wait_idle(Duration::from_secs(900), |_| {}).map_err(|e| e.to_string())?;
            println!("\rГотово: {n}/{cmds}, {}", s.raw);
            Ok(())
        }
        "template" => {
            let out = PathBuf::from(args.get(2).ok_or(HELP)?);
            let samples: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(3);
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            for pg in 0..template::page_count(samples) {
                let f = out.join(format!("template-{}.svg", pg + 1));
                std::fs::write(&f, template::template_svg(samples, pg)).map_err(|e| e.to_string())?;
                println!("{}", f.display());
            }
            Ok(())
        }
        "import-font" => {
            let out = args.get(2).ok_or(HELP)?;
            let samples: usize = arg_value(&args, "--samples").and_then(|s| s.parse().ok()).unwrap_or(3);
            let photos: Vec<PathBuf> = args
                .iter()
                .skip(3)
                .filter(|a| !a.starts_with("--") && a.parse::<usize>().is_err())
                .map(PathBuf::from)
                .collect();
            let name = Path::new(out).file_stem().unwrap().to_string_lossy().to_string();
            let (font, rep) = template::import_pages(&photos, samples, &name)?;
            std::fs::write(out, font.to_json()).map_err(|e| e.to_string())?;
            println!("{} знаков, {} образцов, пустых клеток {}, наклон {:.1}°", rep.glyphs, rep.samples, rep.empty_cells, rep.slant_deg);
            for n in rep.notes {
                println!("{n}");
            }
            Ok(())
        }
        "sim" => sim(&args),
        "import" => {
            let src = read_any(args.get(2).ok_or(HELP)?)?;
            let out = args.get(3).ok_or(HELP)?;
            std::fs::write(out, &src).map_err(|e| e.to_string())?;
            println!("{out}");
            Ok(())
        }
        "queue" => {
            let file = args.get(2).ok_or(HELP)?;
            let src = read_any(file)?;
            let dir = Settings::inbox();
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let stem = Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or("lecture");
            let tmp = dir.join(format!(".{stem}.tmp"));
            let dst = dir.join(format!("{stem}.hpl"));
            // write then rename, so the window never reads a half-written file
            std::fs::write(&tmp, &src).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
            let pages = compose(&src, &settings.font(), &settings);
            println!("В очереди на печать: {} ({} стр.). Окно handplot откроет её само.", dst.display(), pages.len());
            Ok(())
        }
        "docx" => {
            let src = read_any(args.get(2).ok_or(HELP)?)?;
            let out = args.get(3).ok_or(HELP)?;
            let font = settings.font();
            let bytes = if args.iter().any(|a| a == "--pages") {
                let pages = compose(&src, &font, &settings);
                handplot_core::docx::pages_docx(&pages, &settings.page, !args.iter().any(|a| a == "--no-grid"))?
            } else {
                handplot_core::docx::lecture_docx(&doc::parse(&src), &font, &settings.style, &settings.page, settings.seed)?
            };
            std::fs::write(out, &bytes).map_err(|e| e.to_string())?;
            println!("{out} ({} КБ)", bytes.len() / 1024);
            Ok(())
        }
        "font-export" => {
            let out = args.get(2).ok_or(HELP)?;
            std::fs::write(out, handplot_core::font::builtin().to_json()).map_err(|e| e.to_string())?;
            println!("{out}");
            Ok(())
        }
        _ => {
            print!("{HELP}");
            Ok(())
        }
    }
}

/// Software GRBL on a pseudo-terminal: lets the whole program (CLI and
/// window) run against a "plotter" on a computer that has none.
fn sim(args: &[String]) -> Result<(), String> {
    use handplot_core::grbl_sim::Fault;
    let speed: f64 = arg_value(args, "--speed").and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let fault = match arg_value(args, "--fault") {
        None => Fault::None,
        Some(f) => {
            let (k, n) = f.split_once(':').ok_or("--fault вида rxfault:20")?;
            let n: usize = n.parse().map_err(|_| "--fault: число после двоеточия")?;
            match k {
                "rxfault" => Fault::RxFault(n),
                "alarm" => Fault::Alarm(n),
                "silent" => Fault::Silent(n),
                _ => return Err("--fault: rxfault | alarm | silent".into()),
            }
        }
    };
    let (name, _stop) = handplot_core::grbl_sim::serve_pty(fault, speed)?;
    println!("Эмулятор GRBL 1.1f: {name}");
    println!("  ускорение ×{speed}, неисправность: {fault:?}. Ctrl+C — выход.");
    println!("  пример: handplot status --port {name}");
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}
