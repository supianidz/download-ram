mod gui;
mod helper;
mod meminfo;
mod models;
mod qris;
mod ui;

use std::process::ExitCode;

use clap::Parser;

/// Parodi GUI/TUI "Beli & Download RAM" untuk Linux.
#[derive(Parser, Debug)]
#[command(name = "download-ram", version, about)]
struct Cli {
    /// Jalankan dalam mode TUI terminal (Ratatui) alih-alih jendela GUI desktop
    #[arg(long, conflicts_with = "helper")]
    tui: bool,

    /// Jalankan dalam mode privileged helper (dipanggil otomatis via pkexec)
    #[arg(long)]
    helper: bool,

    /// PID proses UI yang dipantau oleh helper
    #[arg(long, requires = "helper")]
    pid: Option<u32>,

    /// Kapasitas RAM tambahan dalam GB
    #[arg(long = "add-gb", requires = "helper")]
    add_gb: Option<u64>,

    /// Generasi DDR (DDR3, DDR4, DDR5)
    #[arg(long, requires = "helper")]
    ddr: Option<String>,

    /// Kecepatan clock dalam MT/s
    #[arg(long, requires = "helper")]
    speed: Option<u32>,

    /// Merk RAM (V-GeN, Crucial, Kingston, Corsair, G.SKILL)
    #[arg(long, requires = "helper")]
    brand: Option<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    if cli.helper {
        let Some(pid) = cli.pid else {
            eprintln!("Error: --pid wajib diisi pada mode --helper");
            return ExitCode::FAILURE;
        };
        let Some(add_gb) = cli.add_gb else {
            eprintln!("Error: --add-gb wajib diisi pada mode --helper");
            return ExitCode::FAILURE;
        };
        let Some(ddr) = cli.ddr else {
            eprintln!("Error: --ddr wajib diisi pada mode --helper");
            return ExitCode::FAILURE;
        };
        let Some(speed) = cli.speed else {
            eprintln!("Error: --speed wajib diisi pada mode --helper");
            return ExitCode::FAILURE;
        };
        let brand = cli.brand.as_deref().unwrap_or("Kingston");

        if let Err(err) = helper::run(pid, add_gb, &ddr, speed, brand) {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    } else if cli.tui {
        if let Err(err) = ui::run() {
            eprintln!("Terjadi kesalahan TUI: {err}");
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    } else {
        if let Err(err) = gui::run() {
            eprintln!("Terjadi kesalahan GUI: {err}");
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    }
}
