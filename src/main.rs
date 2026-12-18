//! CLI binary for Chaos Substrate.
fn main() {
    if let Err(err) = chaos_substrate::entry::cli::run() {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}
