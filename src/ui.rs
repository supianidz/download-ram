use std::io::{self, BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Gauge, Paragraph, Wrap};
use ratatui::{Frame, Terminal};

use crate::meminfo::{format_kb_as_gib, read_mem_total_kb};
use crate::models::{CAPACITIES, DISCOUNT_PCT, DdrGeneration, RamBrand, RamPackage, format_idr};
use crate::qris::{generate_qris_payload, render_qr_lines};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectRow {
    Brand,
    Ddr,
    Speed,
    Capacity,
}

impl SelectRow {
    fn next(self) -> Self {
        match self {
            SelectRow::Brand => SelectRow::Ddr,
            SelectRow::Ddr => SelectRow::Speed,
            SelectRow::Speed => SelectRow::Capacity,
            SelectRow::Capacity => SelectRow::Brand,
        }
    }

    fn prev(self) -> Self {
        match self {
            SelectRow::Brand => SelectRow::Capacity,
            SelectRow::Ddr => SelectRow::Brand,
            SelectRow::Speed => SelectRow::Ddr,
            SelectRow::Capacity => SelectRow::Speed,
        }
    }
}

enum HelperStatus {
    Idle,
    WaitingAuth(Receiver<Result<Child, String>>),
    Failed(String),
}

enum Screen {
    SelectPackage,
    QrisPayment {
        payload: String,
        qr_lines: Vec<String>,
    },
    Downloading {
        started_at: Instant,
        progress: u16,
        helper_status: HelperStatus,
    },
    Active {
        helper_child: Child,
        activated_at: Instant,
    },
}

struct App {
    original_mem_kb: u64,
    brand_idx: usize,
    ddr_idx: usize,
    speed_idx: usize,
    cap_idx: usize,
    active_row: SelectRow,
    screen: Screen,
    should_quit: bool,
}

impl App {
    fn new() -> Self {
        let original_mem_kb = read_mem_total_kb().unwrap_or(16 * 1024 * 1024);
        Self {
            original_mem_kb,
            brand_idx: 2, // Default to Kingston
            ddr_idx: 2, // Default to DDR5
            speed_idx: 2, // Default to 6400 MT/s
            cap_idx: 2, // Default to +32 GB
            active_row: SelectRow::Brand,
            screen: Screen::SelectPackage,
            should_quit: false,
        }
    }

    fn selected_package(&self) -> RamPackage {
        let brand = RamBrand::ALL[self.brand_idx];
        let ddr = DdrGeneration::ALL[self.ddr_idx];
        let speeds = ddr.speeds();
        let speed = speeds[self.speed_idx.min(speeds.len() - 1)];
        let capacity = CAPACITIES[self.cap_idx];
        RamPackage {
            brand,
            ddr,
            speed,
            capacity,
        }
    }

    fn move_left(&mut self) {
        match self.active_row {
            SelectRow::Brand => {
                self.brand_idx = if self.brand_idx == 0 {
                    RamBrand::ALL.len() - 1
                } else {
                    self.brand_idx - 1
                };
            }
            SelectRow::Ddr => {
                self.ddr_idx = if self.ddr_idx == 0 {
                    DdrGeneration::ALL.len() - 1
                } else {
                    self.ddr_idx - 1
                };
                self.speed_idx = 0;
            }
            SelectRow::Speed => {
                let len = DdrGeneration::ALL[self.ddr_idx].speeds().len();
                self.speed_idx = if self.speed_idx == 0 {
                    len - 1
                } else {
                    self.speed_idx - 1
                };
            }
            SelectRow::Capacity => {
                self.cap_idx = if self.cap_idx == 0 {
                    CAPACITIES.len() - 1
                } else {
                    self.cap_idx - 1
                };
            }
        }
    }

    fn move_right(&mut self) {
        match self.active_row {
            SelectRow::Brand => {
                self.brand_idx = (self.brand_idx + 1) % RamBrand::ALL.len();
            }
            SelectRow::Ddr => {
                self.ddr_idx = (self.ddr_idx + 1) % DdrGeneration::ALL.len();
                self.speed_idx = 0;
            }
            SelectRow::Speed => {
                let len = DdrGeneration::ALL[self.ddr_idx].speeds().len();
                self.speed_idx = (self.speed_idx + 1) % len;
            }
            SelectRow::Capacity => {
                self.cap_idx = (self.cap_idx + 1) % CAPACITIES.len();
            }
        }
    }

    fn enter_qris(&mut self) {
        let pkg = self.selected_package();
        let payload = generate_qris_payload(pkg.price_idr());
        let qr_lines = render_qr_lines(&payload).unwrap_or_else(|e| {
            vec![format!("Gagal membuat QR: {e}")]
        });
        self.screen = Screen::QrisPayment { payload, qr_lines };
    }

    fn start_download(&mut self) {
        self.screen = Screen::Downloading {
            started_at: Instant::now(),
            progress: 0,
            helper_status: HelperStatus::Idle,
        };
    }

    fn spawn_helper_async(pkg: RamPackage) -> Receiver<Result<Child, String>> {
        let (tx, rx) = mpsc::channel();
        let ui_pid = std::process::id();

        thread::spawn(move || {
            let exe = match std::env::current_exe() {
                Ok(path) => path,
                Err(e) => {
                    let _ = tx.send(Err(format!("Gagal mendeteksi path binary: {e}")));
                    return;
                }
            };

            let mut cmd = Command::new("pkexec");
            cmd.arg(&exe)
                .arg("--helper")
                .arg("--pid")
                .arg(ui_pid.to_string())
                .arg("--add-gb")
                .arg(pkg.capacity.gb.to_string())
                .arg("--ddr")
                .arg(pkg.ddr.as_str())
                .arg("--speed")
                .arg(pkg.speed.mts.to_string())
                .arg("--brand")
                .arg(pkg.brand.as_str())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send(Err(format!(
                        "Gagal menjalankan pkexec (pastikan polkit terpasang): {e}"
                    )));
                    return;
                }
            };

            let stdout = match child.stdout.take() {
                Some(s) => s,
                None => {
                    let _ = tx.send(Err("Gagal membaca stdout dari helper.".into()));
                    return;
                }
            };

            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let ready = match reader.read_line(&mut line) {
                Ok(n) if n > 0 && line.trim() == "READY" => true,
                _ => false,
            };

            if ready {
                let _ = tx.send(Ok(child));
            } else {
                let mut err_msg = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = io::Read::read_to_string(&mut stderr, &mut err_msg);
                }
                let status = child.wait().ok();
                let err_msg = err_msg.trim();
                let detail = if !err_msg.is_empty() {
                    err_msg.to_string()
                } else if let Some(st) = status {
                    format!("Otorisasi pkexec dibatalkan atau gagal (exit status: {st}).")
                } else {
                    "Otorisasi pkexec dibatalkan atau gagal.".to_string()
                };
                let _ = tx.send(Err(detail));
            }
        });

        rx
    }

    fn on_tick(&mut self) {
        let pkg = self.selected_package();

        if let Screen::Downloading {
            started_at,
            progress,
            helper_status,
        } = &mut self.screen
        {
            // Animate progress from 0 to 100 over ~4.2 seconds
            let elapsed_ms = started_at.elapsed().as_millis() as u64;
            let computed = ((elapsed_ms * 100) / 4200).min(100) as u16;
            if computed > *progress {
                *progress = computed;
            }

            if *progress >= 100 {
                match helper_status {
                    HelperStatus::Idle => {
                        let rx = Self::spawn_helper_async(pkg);
                        *helper_status = HelperStatus::WaitingAuth(rx);
                    }
                    HelperStatus::WaitingAuth(rx) => {
                        if let Ok(result) = rx.try_recv() {
                            match result {
                                Ok(child) => {
                                    self.screen = Screen::Active {
                                        helper_child: child,
                                        activated_at: Instant::now(),
                                    };
                                }
                                Err(msg) => {
                                    *helper_status = HelperStatus::Failed(msg);
                                }
                            }
                        }
                    }
                    HelperStatus::Failed(_) => {}
                }
            }
        }
    }

    fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        // Global Ctrl+C exits cleanly
        if modifiers.contains(KeyModifiers::CONTROL) && matches!(code, KeyCode::Char('c')) {
            self.should_quit = true;
            return;
        }

        let selected_pkg = self.selected_package();

        match &mut self.screen {
            Screen::SelectPackage => match code {
                KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
                KeyCode::Up | KeyCode::Char('k') => self.active_row = self.active_row.prev(),
                KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                    self.active_row = self.active_row.next();
                }
                KeyCode::Left | KeyCode::Char('h') => self.move_left(),
                KeyCode::Right | KeyCode::Char('l') => self.move_right(),
                KeyCode::Enter => self.enter_qris(),
                _ => {}
            },
            Screen::QrisPayment { .. } => match code {
                KeyCode::Char('q') => self.should_quit = true,
                KeyCode::Esc | KeyCode::Backspace => self.screen = Screen::SelectPackage,
                KeyCode::Enter => self.start_download(),
                _ => {}
            },
            Screen::Downloading { helper_status, .. } => match code {
                KeyCode::Char('q') => self.should_quit = true,
                KeyCode::Esc => {
                    if matches!(helper_status, HelperStatus::Failed(_)) {
                        self.screen = Screen::SelectPackage;
                    }
                }
                KeyCode::Char('r') | KeyCode::Enter => {
                    if matches!(helper_status, HelperStatus::Failed(_)) {
                        *helper_status =
                            HelperStatus::WaitingAuth(Self::spawn_helper_async(selected_pkg));
                    }
                }
                _ => {}
            },
            Screen::Active { .. } => match code {
                KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
                _ => {}
            },
        }
    }
}

struct TerminalGuard;

impl TerminalGuard {
    fn init() -> io::Result<(Self, Terminal<CrosstermBackend<io::Stdout>>)> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        Ok((Self, terminal))
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

pub fn run() -> io::Result<()> {
    // Ensure terminal is restored even on panic
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        default_hook(info);
    }));

    let (_guard, mut terminal) = TerminalGuard::init()?;
    let mut app = App::new();

    loop {
        terminal.draw(|frame| draw_ui(frame, &mut app))?;

        if app.should_quit {
            break;
        }

        if event::poll(Duration::from_millis(50))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            app.handle_key(key.code, key.modifiers);
        }

        app.on_tick();
    }

    // Exiting UI process: helper monitors our PID and automatically cleans up /proc/meminfo & udev.
    // Drop Active screen explicitly before returning.
    if let Screen::Active {
        mut helper_child, ..
    } = app.screen
    {
        // Note: helper runs as root via pkexec; it watches our PID and cleans up within ~250ms
        // as soon as this process exits. Avoid blocking on wait() because helper waits for us to exit.
        let _ = helper_child.try_wait();
    }

    Ok(())
}

fn draw_ui(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let pkg = app.selected_package();

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(3),
        ])
        .split(area);

    // Header
    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            " ⚡ DOWNLOAD RAM™ ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            "Linux Cloud Memory Store — Instant Kernel DRAM Injection",
            Style::default().fg(Color::Cyan),
        ),
    ]))
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    frame.render_widget(header, outer[0]);

    // Body
    match &mut app.screen {
        Screen::SelectPackage => draw_select_screen(frame, outer[1], app, pkg),
        Screen::QrisPayment { payload, qr_lines } => {
            draw_qris_screen(frame, outer[1], pkg, payload, qr_lines)
        }
        Screen::Downloading {
            progress,
            helper_status,
            ..
        } => draw_download_screen(frame, outer[1], pkg, *progress, helper_status),
        Screen::Active {
            helper_child,
            activated_at,
        } => {
            let helper_alive = helper_child.try_wait().ok().flatten().is_none();
            draw_active_screen(
                frame,
                outer[1],
                app.original_mem_kb,
                pkg,
                helper_alive,
                activated_at.elapsed().as_secs(),
            );
        }
    }

    // Footer hints
    let footer_text = match &app.screen {
        Screen::SelectPackage => {
            "[↑/↓/Tab] Pilih Kategori   [←/→] Ubah Opsi   [Enter] Lanjut Bayar QRIS   [q] Keluar"
        }
        Screen::QrisPayment { .. } => {
            "[Enter] Konfirmasi Pembayaran QRIS   [Esc/Backspace] Kembali   [q] Keluar"
        }
        Screen::Downloading { helper_status, .. } => match helper_status {
            HelperStatus::Failed(_) => "[r/Enter] Coba Lagi pkexec   [Esc] Kembali   [q] Keluar",
            _ => "Mengunduh & memasang modul RAM virtual...   [Ctrl+C / q] Batalkan",
        },
        Screen::Active { .. } => {
            "[q / Esc / Ctrl+C] Keluar & Kembalikan RAM Asli Secara Otomatis"
        }
    };

    let footer = Paragraph::new(footer_text)
        .alignment(Alignment::Center)
        .style(Style::default().fg(Color::Gray))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::DarkGray)),
        );
    frame.render_widget(footer, outer[2]);
}

fn draw_select_screen(frame: &mut Frame, area: Rect, app: &App, pkg: RamPackage) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(5),
        ])
        .split(area);

    // Current system RAM banner
    let sys_info = Paragraph::new(Line::from(vec![
        Span::styled("RAM Fisik Terdeteksi: ", Style::default().fg(Color::Gray)),
        Span::styled(
            format_kb_as_gib(app.original_mem_kb),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("   →   "),
        Span::styled("Target Total RAM: ", Style::default().fg(Color::Gray)),
        Span::styled(
            format_kb_as_gib(app.original_mem_kb + pkg.capacity.gb * 1024 * 1024),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
    ]))
    .alignment(Alignment::Center)
    .block(Block::default().borders(Borders::ALL).title(" Sistem Saat Ini "));
    frame.render_widget(sys_info, chunks[0]);

    // 1. Brand row
    let brand_spans: Vec<Span> = RamBrand::ALL
        .iter()
        .enumerate()
        .flat_map(|(i, b)| {
            let selected = i == app.brand_idx;
            let style = option_style(selected, app.active_row == SelectRow::Brand);
            vec![Span::styled(format!("  {}  ", b.as_str()), style), Span::raw("  ")]
        })
        .collect();
    let brand_block = Paragraph::new(Line::from(brand_spans))
        .alignment(Alignment::Center)
        .block(row_block(" 1. Merk Memori ", app.active_row == SelectRow::Brand));
    frame.render_widget(brand_block, chunks[1]);

    // 2. DDR Generation row
    let ddr_spans: Vec<Span> = DdrGeneration::ALL
        .iter()
        .enumerate()
        .flat_map(|(i, d)| {
            let selected = i == app.ddr_idx;
            let style = option_style(selected, app.active_row == SelectRow::Ddr);
            vec![Span::styled(format!("  {}  ", d.as_str()), style), Span::raw("  ")]
        })
        .collect();
    let ddr_block = Paragraph::new(Line::from(ddr_spans))
        .alignment(Alignment::Center)
        .block(row_block(" 2. Generasi DDR ", app.active_row == SelectRow::Ddr));
    frame.render_widget(ddr_block, chunks[2]);

    // 3. Clock Speed row
    let speeds = pkg.ddr.speeds();
    let speed_spans: Vec<Span> = speeds
        .iter()
        .enumerate()
        .flat_map(|(i, s)| {
            let selected = i == app.speed_idx;
            let style = option_style(selected, app.active_row == SelectRow::Speed);
            vec![Span::styled(format!("  {}  ", s.label), style), Span::raw("  ")]
        })
        .collect();
    let speed_block = Paragraph::new(Line::from(speed_spans))
        .alignment(Alignment::Center)
        .block(row_block(
            " 3. Kecepatan Clock (MT/s) ",
            app.active_row == SelectRow::Speed,
        ));
    frame.render_widget(speed_block, chunks[3]);

    // 4. Capacity row
    let cap_spans: Vec<Span> = CAPACITIES
        .iter()
        .enumerate()
        .flat_map(|(i, c)| {
            let selected = i == app.cap_idx;
            let style = option_style(selected, app.active_row == SelectRow::Capacity);
            vec![Span::styled(format!("  {}  ", c.label), style), Span::raw("  ")]
        })
        .collect();
    let cap_block = Paragraph::new(Line::from(cap_spans))
        .alignment(Alignment::Center)
        .block(row_block(
            " 4. Kapasitas Tambahan ",
            app.active_row == SelectRow::Capacity,
        ));
    frame.render_widget(cap_block, chunks[4]);

    // Summary & Price card
    let summary_lines = vec![
        Line::from(vec![
            Span::styled("Paket Dipilih : ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!(
                    "{} {} {} @ {}",
                    pkg.brand.series_name(),
                    pkg.capacity.label,
                    pkg.ddr,
                    pkg.speed.label
                ),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("Profil Timing : ", Style::default().fg(Color::Gray)),
            Span::styled(pkg.ddr.timing_profile(), Style::default().fg(Color::Cyan)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Total Harga   : ", Style::default().fg(Color::Gray)),
            Span::styled(
                format_idr(pkg.market_price_idr()),
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::CROSSED_OUT),
            ),
            Span::raw(" "),
            Span::styled(
                format!(" -{DISCOUNT_PCT}% "),
                Style::default()
                    .fg(Color::White)
                    .bg(Color::Red)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                format_idr(pkg.price_idr()),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
    ];

    let summary = Paragraph::new(summary_lines)
        .alignment(Alignment::Center)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Green))
                .title(" Ringkasan Pesanan "),
        );
    frame.render_widget(summary, chunks[5]);
}

fn draw_qris_screen(
    frame: &mut Frame,
    area: Rect,
    pkg: RamPackage,
    payload: &str,
    qr_lines: &[String],
) {
    let qr_width = qr_lines
        .first()
        .map(|l| l.chars().count() as u16)
        .unwrap_or(30)
        + 4;

    let use_horizontal = area.width >= qr_width + 36;
    let chunks = if use_horizontal {
        Layout::default()
            .direction(Direction::Horizontal)
            .margin(1)
            .constraints([Constraint::Length(qr_width.min(area.width)), Constraint::Min(30)])
            .split(area)
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .margin(1)
            .constraints([Constraint::Min(15), Constraint::Length(12)])
            .split(area)
    };

    // QR Code panel (Black foreground on White background for reliable phone scanning)
    let qr_text: Vec<Line> = qr_lines
        .iter()
        .map(|line| {
            Line::from(Span::styled(
                line.as_str(),
                Style::default().fg(Color::Black).bg(Color::White),
            ))
        })
        .collect();

    let qr_widget = Paragraph::new(qr_text)
        .alignment(Alignment::Center)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::White))
                .title(" QRIS Dinamis (EMVCo) "),
        );
    frame.render_widget(qr_widget, chunks[0]);

    // Payment details panel
    let crc = &payload[payload.len().saturating_sub(4)..];
    let info_lines = vec![
        Line::from(Span::styled(
            "DOWNLOAD RAM STORE",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "NMID: ID2026000000001  |  MCC: 5732 (Computer Store)",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("Item     : ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{} {} ({})", pkg.capacity.label, pkg.ddr, pkg.speed.label),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("Nominal  : ", Style::default().fg(Color::Gray)),
            Span::styled(
                format_idr(pkg.price_idr()),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("Currency : ", Style::default().fg(Color::Gray)),
            Span::raw("IDR (360) — Indonesia"),
        ]),
        Line::from(vec![
            Span::styled("CRC-16   : ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("0x{crc} (CCITT-FALSE Valid ✓)"),
                Style::default().fg(Color::Yellow),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Scan QRIS di atas dengan HP Anda, lalu tekan [ENTER] untuk konfirmasi pembayaran.",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "Catatan: QRIS ini valid secara struktur EMVCo & CRC-16, namun menggunakan ID merchant parodi/fiktif (tidak menarik saldo sungguhan).",
            Style::default().fg(Color::DarkGray),
        )),
    ];

    let info_widget = Paragraph::new(info_lines)
        .wrap(Wrap { trim: true })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan))
                .title(" Detail Pembayaran "),
        );
    frame.render_widget(info_widget, chunks[1]);
}

fn draw_download_screen(
    frame: &mut Frame,
    area: Rect,
    pkg: RamPackage,
    progress: u16,
    helper_status: &HelperStatus,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([Constraint::Length(5), Constraint::Min(10)])
        .split(area);

    let gauge = Gauge::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan))
                .title(format!(
                    " Mengunduh & Memasang {} {} @ {} ",
                    pkg.capacity.label, pkg.ddr, pkg.speed.label
                )),
        )
        .gauge_style(
            Style::default()
                .fg(Color::Green)
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .percent(progress)
        .label(format!("{progress}%"));
    frame.render_widget(gauge, chunks[0]);

    let steps: Vec<(u16, String)> = vec![
        (
            5,
            "Verifying QRIS payment receipt with Cloud Bank...".into(),
        ),
        (
            18,
            format!(
                "Downloading {} ({}) modules from Jakarta Edge CDN...",
                pkg.ddr, pkg.capacity.label
            ),
        ),
        (
            35,
            "Checking virtual silicon wafer & ECC parity checksums...".into(),
        ),
        (
            52,
            format!(
                "Soldering virtual {} DRAM chips to virtual DIMM slot...",
                pkg.ddr
            ),
        ),
        (
            70,
            format!(
                "Configuring XMP/EXPO memory timings ({} @ {})...",
                pkg.ddr.timing_profile(),
                pkg.speed.label
            ),
        ),
        (
            88,
            "Preparing /proc/meminfo overlay & systemd-udevd DMI descriptors...".into(),
        ),
        (
            100,
            "Mounting virtual memory space — meminta otorisasi root via pkexec...".into(),
        ),
    ];

    let mut log_lines: Vec<Line> = steps
        .into_iter()
        .filter(|(threshold, _)| progress >= *threshold)
        .map(|(threshold, text)| {
            let done = progress > threshold || (threshold == 100 && matches!(helper_status, HelperStatus::WaitingAuth(_)));
            let prefix = if done && threshold < 100 {
                Span::styled("[ OK ] ", Style::default().fg(Color::Green))
            } else {
                Span::styled("[ .. ] ", Style::default().fg(Color::Yellow))
            };
            Line::from(vec![prefix, Span::raw(text)])
        })
        .collect();

    if let HelperStatus::WaitingAuth(_) = helper_status {
        log_lines.push(Line::from(""));
        log_lines.push(Line::from(Span::styled(
            "🔐 Silakan masukkan kata sandi pada dialog Polkit (pkexec) untuk mengaktifkan RAM virtual...",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )));
    } else if let HelperStatus::Failed(err) = helper_status {
        log_lines.push(Line::from(""));
        log_lines.push(Line::from(Span::styled(
            format!("✖ Gagal mengaktifkan helper root: {err}"),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )));
        log_lines.push(Line::from(Span::styled(
            "Tekan [r] untuk mencoba lagi atau [Esc] untuk kembali memilih paket.",
            Style::default().fg(Color::Gray),
        )));
    }

    let logs = Paragraph::new(log_lines)
        .wrap(Wrap { trim: true })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Log Instalasi Kernel "),
        );
    frame.render_widget(logs, chunks[1]);
}

fn draw_active_screen(
    frame: &mut Frame,
    area: Rect,
    original_mem_kb: u64,
    pkg: RamPackage,
    helper_alive: bool,
    uptime_secs: u64,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(9),
            Constraint::Min(8),
        ])
        .split(area);

    let status_banner = if helper_alive {
        Paragraph::new(format!(
            "✓ RAM VIRTUAL AKTIF!  (Aktif selama {}d — Kernel /proc/meminfo & udevd tersinkronisasi)",
            uptime_secs
        ))
        .style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Paragraph::new("⚠ Privileged helper telah berhenti — RAM dikembalikan ke kondisi asli.")
            .style(
                Style::default()
                    .fg(Color::White)
                    .bg(Color::Red)
                    .add_modifier(Modifier::BOLD),
            )
    };
    frame.render_widget(
        status_banner
            .alignment(Alignment::Center)
            .block(Block::default().borders(Borders::ALL)),
        chunks[0],
    );

    let live_total_kb = read_mem_total_kb()
        .unwrap_or(original_mem_kb + pkg.capacity.gb * 1024 * 1024);

    let spec_lines = vec![
        Line::from(vec![
            Span::styled("Kapasitas Asli (Fisik) : ", Style::default().fg(Color::Gray)),
            Span::styled(format_kb_as_gib(original_mem_kb), Style::default().fg(Color::White)),
        ]),
        Line::from(vec![
            Span::styled("Kapasitas Tambahan     : ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{} (DownloadRAM Cloud DIMM)", pkg.capacity.label),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("Total RAM Terbaca OS   : ", Style::default().fg(Color::Gray)),
            Span::styled(
                format_kb_as_gib(live_total_kb),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("Generasi & Kecepatan   : ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{} @ {}", pkg.ddr, pkg.speed.label),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("Profil Timing          : ", Style::default().fg(Color::Gray)),
            Span::raw(pkg.ddr.timing_profile()),
        ]),
    ];

    let specs = Paragraph::new(spec_lines).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Green))
            .title(" Ringkasan Spesifikasi RAM Terpasang "),
    );
    frame.render_widget(specs, chunks[1]);

    let verify_lines = vec![
        Line::from(Span::styled(
            "Buka terminal baru atau aplikasi GUI untuk melihat RAM baru Anda:",
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  • Terminal Memory  : ", Style::default().fg(Color::Cyan)),
            Span::raw("free -h   |   htop   |   neofetch"),
        ]),
        Line::from(vec![
            Span::styled("  • Info DMI / DDR   : ", Style::default().fg(Color::Cyan)),
            Span::raw("udevadm info -q property /sys/devices/virtual/dmi/id | grep MEMORY_DEVICE"),
        ]),
        Line::from(vec![
            Span::styled("  • Aplikasi GUI     : ", Style::default().fg(Color::Cyan)),
            Span::raw("GNOME System Monitor (gnome-system-monitor)"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "ℹ Modifikasi ini bersifat SEMENTARA. Menekan [q], [Ctrl+C], atau menutup aplikasi ini (termasuk kill -9) akan otomatis melepas mount & mengembalikan konfigurasi RAM ke semula.",
            Style::default().fg(Color::Yellow),
        )),
    ];

    let verify = Paragraph::new(verify_lines)
        .wrap(Wrap { trim: true })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan))
                .title(" Cara Verifikasi & Pembersihan Otomatis "),
        );
    frame.render_widget(verify, chunks[2]);
}

fn row_block(title: &str, focused: bool) -> Block<'_> {
    let border_color = if focused { Color::Cyan } else { Color::DarkGray };
    let title_style = if focused {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Gray)
    };
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color))
        .title(Span::styled(title, title_style))
}

fn option_style(selected: bool, row_focused: bool) -> Style {
    match (selected, row_focused) {
        (true, true) => Style::default()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
        (true, false) => Style::default()
            .fg(Color::Black)
            .bg(Color::White)
            .add_modifier(Modifier::BOLD),
        (false, _) => Style::default().fg(Color::Gray),
    }
}
