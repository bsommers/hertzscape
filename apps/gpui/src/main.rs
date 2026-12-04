use hertzscape_gpui::{APP_NAME, cli, headless, ui};

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match cli::parse(&argv) {
        Ok(a) => a,
        Err(e) if e.is_empty() => {
            print!("{}", cli::USAGE);
            return;
        }
        Err(e) => {
            eprintln!("{APP_NAME}: {e}\n\n{}", cli::USAGE);
            std::process::exit(2);
        }
    };
    if args.headless_check {
        match headless::run(&args) {
            Ok(report) => println!("{report}"),
            Err(e) => {
                eprintln!("G-01 FAILED: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let link = match headless::open_link(&args, true) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{APP_NAME}: {e}");
            std::process::exit(1);
        }
    };
    ui::run(args, link);
}
