mod cli;
mod gui;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // macOS passes -psn_… when launched from Finder
    // `handplot lecture.md` (or a file dropped on the app) opens the window with it
    let file_arg = args.len() == 2 && std::path::Path::new(&args[1]).is_file();
    if args.len() > 1 && !args[1].starts_with("-psn") && !file_arg {
        if let Err(e) = cli::run(args) {
            eprintln!("Ошибка: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = gui::run(if file_arg { Some(args[1].clone().into()) } else { None }) {
        eprintln!("Ошибка окна: {e}");
        std::process::exit(1);
    }
}
