fn main() {
    if let Err(error) = eeraser::app::run() {
        eprintln!("Eeraser failed to start: {error}");
        std::process::exit(1);
    }
}
