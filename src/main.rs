#![windows_subsystem = "windows"]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(error) = rosu::app::run(&args) {
        if args.is_empty() {
            rosu::window::show_error(&error);
        } else {
            eprintln!("{error}");
        }
        std::process::exit(1);
    }
}
