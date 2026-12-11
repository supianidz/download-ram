use std::io::{self, BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, Frame, Layout, Margin, ProgressBar, RichText,
    Stroke, TextureHandle, TextureOptions, Vec2,
};

use crate::meminfo::{format_kb_as_gib, read_mem_total_kb};
use crate::models::{CAPACITIES, DISCOUNT_PCT, DdrGeneration, RamBrand, RamPackage, format_idr};
use crate::qris::{generate_qris_payload, render_qr_rgba};

// Minimalist Swiss-flat light palette (pure white canvas, zero radius)
const BG_WHITE: Color32 = Color32::WHITE;
const BG_SUBTLE: Color32 = Color32::from_rgb(249, 250, 251);
const INK_PRIMARY: Color32 = Color32::from_rgb(17, 24, 39); // #111827
const INK_SECONDARY: Color32 = Color32::from_rgb(75, 85, 99); // #4B5563
const INK_MUTED: Color32 = Color32::from_rgb(156, 163, 175); // #9CA3AF
const BORDER_SUBTLE: Color32 = Color32::from_rgb(229, 231, 235); // #E5E7EB
const BORDER_STRONG: Color32 = Color32::from_rgb(209, 213, 219); // #D1D5DB
const ACCENT_GREEN: Color32 = Color32::from_rgb(5, 150, 105); // #059669
const ACCENT_GREEN_BG: Color32 = Color32::from_rgb(236, 253, 245);
const ACCENT_GREEN_DARK: Color32 = Color32::from_rgb(6, 95, 70);
const ACCENT_RED: Color32 = Color32::from_rgb(220, 38, 38); // #DC2626
const ACCENT_RED_BG: Color32 = Color32::from_rgb(254, 242, 242);
const ACCENT_AMBER_BG: Color32 = Color32::from_rgb(255, 251, 235);
const ACCENT_AMBER_BORDER: Color32 = Color32::from_rgb(217, 119, 6);
const ACCENT_AMBER_TEXT: Color32 = Color32::from_rgb(146, 64, 14);

enum HelperStatus {
    Idle,
    WaitingAuth(Receiver<Result<Child, String>>),
    Failed(String),
}

enum GuiScreen {
    SelectPackage,
    QrisPayment {
        payload: String,
        qr_texture: Option<TextureHandle>,
        qr_error: Option<String>,
    },
    Downloading {
        started_at: Instant,
        progress: f32,
        helper_status: HelperStatus,
    },
    Active {
        helper_child: Child,
        activated_at: Instant,
        copied_feedback: Option<(String, Instant)>,
    },
}

struct DownloadRamApp {
    original_mem_kb: u64,
    brand_idx: usize,
    ddr_idx: usize,
    speed_idx: usize,
    cap_idx: usize,
    screen: GuiScreen,
}

impl DownloadRamApp {
    fn new() -> Self {
        let original_mem_kb = read_mem_total_kb().unwrap_or(16 * 1024 * 1024);
        Self {
            original_mem_kb,
            brand_idx: 2, // Kingston
            ddr_idx: 2,   // DDR5
            speed_idx: 2, // 6400 MT/s
            cap_idx: 2,   // +32 GB
            screen: GuiScreen::SelectPackage,
        }
    }

    fn current_step(&self) -> usize {
        match self.screen {
            GuiScreen::SelectPackage => 0,
            GuiScreen::QrisPayment { .. } => 1,
            GuiScreen::Downloading { .. } => 2,
            GuiScreen::Active { .. } => 3,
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

    fn open_qris(&mut self, ctx: &egui::Context) {
        let pkg = self.selected_package();
        let payload = generate_qris_payload(pkg.price_idr());

        let (qr_texture, qr_error) = match render_qr_rgba(&payload, 6) {
            Ok((w, h, rgba)) => {
                let image = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                let handle = ctx.load_texture("qris_code", image, TextureOptions::NEAREST);
                (Some(handle), None)
            }
            Err(e) => (None, Some(format!("Gagal membuat QRIS: {e}"))),
        };

        self.screen = GuiScreen::QrisPayment {
            payload,
            qr_texture,
            qr_error,
        };
    }

    fn start_download(&mut self) {
        self.screen = GuiScreen::Downloading {
            started_at: Instant::now(),
            progress: 0.0,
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
}

impl eframe::App for DownloadRamApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let pkg = self.selected_package();
        let step = self.current_step();

        let mut go_to_qris = false;
        let mut go_to_select = false;
        let mut go_to_download = false;
        let mut retry_pkexec = false;
        let mut activate_child: Option<Child> = None;

        // 1. Minimalist Top Navigation Bar with 4-Step Indicator
        egui::TopBottomPanel::top("top_nav")
            .frame(
                Frame::NONE
                    .fill(BG_WHITE)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(24, 14)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("DOWNLOAD RAM")
                            .size(15.0)
                            .strong()
                            .color(INK_PRIMARY),
                    );
                    ui.label(
                        RichText::new("/ LINUX")
                            .size(12.0)
                            .monospace()
                            .color(INK_MUTED),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let steps = ["04 AKTIF", "03 PASANG", "02 QRIS", "01 PAKET"];
                        for (rev_idx, label) in steps.iter().enumerate() {
                            let idx = 3 - rev_idx;
                            let color = if idx == step {
                                INK_PRIMARY
                            } else if idx < step {
                                ACCENT_GREEN
                            } else {
                                INK_MUTED
                            };
                            let mut text = RichText::new(*label).size(11.0).monospace().color(color);
                            if idx == step {
                                text = text.strong();
                            }
                            ui.label(text);
                            if rev_idx < 3 {
                                ui.label(RichText::new("·").color(BORDER_STRONG));
                            }
                        }
                    });
                });
            });

        // 2. Sticky Flat Bottom Action Bar
        egui::TopBottomPanel::bottom("bottom_bar")
            .frame(
                Frame::NONE
                    .fill(BG_WHITE)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(24, 14)),
            )
            .show(ctx, |ui| match &self.screen {
                GuiScreen::SelectPackage => {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("HARGA PROMO")
                                        .size(10.0)
                                        .monospace()
                                        .color(INK_MUTED),
                                );
                                ui.label(
                                    RichText::new(format_idr(pkg.market_price_idr()))
                                        .size(11.0)
                                        .monospace()
                                        .strikethrough()
                                        .color(INK_MUTED),
                                );
                                Frame::NONE
                                    .fill(ACCENT_RED)
                                    .corner_radius(CornerRadius::ZERO)
                                    .inner_margin(Margin::symmetric(5, 1))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(format!("-{DISCOUNT_PCT}%"))
                                                .size(10.0)
                                                .strong()
                                                .monospace()
                                                .color(BG_WHITE),
                                        );
                                    });
                            });
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format_idr(pkg.price_idr()))
                                        .size(20.0)
                                        .strong()
                                        .monospace()
                                        .color(INK_PRIMARY),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {} · {} · {}",
                                        pkg.brand.series_name(),
                                        pkg.capacity.label,
                                        pkg.ddr,
                                        pkg.speed.label
                                    ))
                                    .size(12.0)
                                    .color(INK_SECONDARY),
                                );
                            });
                        });

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if primary_button(ui, "LANJUT BAYAR QRIS →", 200.0, 40.0, INK_PRIMARY) {
                                go_to_qris = true;
                            }
                        });
                    });
                }
                GuiScreen::QrisPayment { .. } => {
                    ui.horizontal(|ui| {
                        if secondary_button(ui, "← KEMBALI", 120.0, 40.0) {
                            go_to_select = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if primary_button(
                                ui,
                                "KONFIRMASI & DOWNLOAD →",
                                230.0,
                                40.0,
                                ACCENT_GREEN,
                            ) {
                                go_to_download = true;
                            }
                        });
                    });
                }
                GuiScreen::Downloading { helper_status, .. } => {
                    ui.horizontal(|ui| {
                        if let HelperStatus::Failed(_) = helper_status {
                            if secondary_button(ui, "← KEMBALI", 120.0, 38.0) {
                                go_to_select = true;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if primary_button(
                                    ui,
                                    "COBA LAGI (PKEXEC)",
                                    190.0,
                                    38.0,
                                    INK_PRIMARY,
                                ) {
                                    retry_pkexec = true;
                                }
                            });
                        } else {
                            ui.label(
                                RichText::new("Proses pemasangan berjalan otomatis — jangan tutup jendela.")
                                    .size(12.0)
                                    .color(INK_SECONDARY),
                            );
                        }
                    });
                }
                GuiScreen::Active { .. } => {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(
                                "Modifikasi sementara — tutup jendela atau klik matikan untuk reset RAM.",
                            )
                            .size(12.0)
                            .color(INK_SECONDARY),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if primary_button(
                                ui,
                                "MATIKAN & KEMBALIKAN RAM",
                                230.0,
                                38.0,
                                ACCENT_RED,
                            ) {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        });
                    });
                }
            });

        // 3. Pure White Central Content Canvas
        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(BG_WHITE)
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(24, 20)),
            )
            .show(ctx, |ui| match &mut self.screen {
                GuiScreen::SelectPackage => {
                    draw_select_package(
                        ui,
                        self.original_mem_kb,
                        &mut self.brand_idx,
                        &mut self.ddr_idx,
                        &mut self.speed_idx,
                        &mut self.cap_idx,
                    );
                }
                GuiScreen::QrisPayment {
                    payload,
                    qr_texture,
                    qr_error,
                } => {
                    draw_qris_payment(
                        ui,
                        pkg,
                        payload,
                        qr_texture.as_ref(),
                        qr_error.as_deref(),
                    );
                }
                GuiScreen::Downloading {
                    started_at,
                    progress,
                    helper_status,
                } => {
                    let elapsed = started_at.elapsed().as_secs_f32();
                    *progress = (elapsed / 4.0).clamp(0.0, 1.0);

                    if *progress < 1.0 {
                        ctx.request_repaint_after(Duration::from_millis(33));
                    } else {
                        match helper_status {
                            HelperStatus::Idle => {
                                *helper_status =
                                    HelperStatus::WaitingAuth(Self::spawn_helper_async(pkg));
                                ctx.request_repaint_after(Duration::from_millis(50));
                            }
                            HelperStatus::WaitingAuth(rx) => {
                                ctx.request_repaint_after(Duration::from_millis(50));
                                if let Ok(result) = rx.try_recv() {
                                    match result {
                                        Ok(child) => activate_child = Some(child),
                                        Err(err) => *helper_status = HelperStatus::Failed(err),
                                    }
                                }
                            }
                            HelperStatus::Failed(_) => {}
                        }
                    }

                    draw_downloading(ui, pkg, *progress, helper_status);
                }
                GuiScreen::Active {
                    helper_child,
                    activated_at,
                    copied_feedback,
                } => {
                    ctx.request_repaint_after(Duration::from_millis(500));
                    let helper_alive = helper_child.try_wait().ok().flatten().is_none();
                    draw_active(
                        ui,
                        ctx,
                        self.original_mem_kb,
                        pkg,
                        helper_alive,
                        activated_at.elapsed().as_secs(),
                        copied_feedback,
                    );
                }
            });

        // Apply state transitions
        if go_to_qris {
            self.open_qris(ctx);
        } else if go_to_select {
            self.screen = GuiScreen::SelectPackage;
        } else if go_to_download {
            self.start_download();
        } else if retry_pkexec {
            if let GuiScreen::Downloading { helper_status, .. } = &mut self.screen {
                *helper_status = HelperStatus::WaitingAuth(Self::spawn_helper_async(pkg));
            }
        } else if let Some(child) = activate_child {
            self.screen = GuiScreen::Active {
                helper_child: child,
                activated_at: Instant::now(),
                copied_feedback: None,
            };
        }
    }
}

fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(11.0)
            .strong()
            .monospace()
            .color(INK_MUTED),
    );
}

fn flat_box(fill: Color32, border: Color32) -> Frame {
    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::same(16))
}

fn primary_button(
    ui: &mut egui::Ui,
    label: &str,
    width: f32,
    height: f32,
    bg: Color32,
) -> bool {
    let btn = egui::Button::new(
        RichText::new(label)
            .size(12.5)
            .strong()
            .monospace()
            .color(BG_WHITE),
    )
    .fill(bg)
    .stroke(Stroke::new(1.0_f32, bg))
    .corner_radius(CornerRadius::ZERO)
    .min_size(Vec2::new(width, height));

    ui.add(btn).clicked()
}

fn secondary_button(ui: &mut egui::Ui, label: &str, width: f32, height: f32) -> bool {
    let btn = egui::Button::new(
        RichText::new(label)
            .size(12.5)
            .strong()
            .monospace()
            .color(INK_PRIMARY),
    )
    .fill(BG_WHITE)
    .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
    .corner_radius(CornerRadius::ZERO)
    .min_size(Vec2::new(width, height));

    ui.add(btn).clicked()
}

fn segmented_row(ui: &mut egui::Ui, labels: &[&str], selected_idx: usize) -> Option<usize> {
    let count = labels.len();
    if count == 0 {
        return None;
    }

    let gap = 8.0_f32;
    let total_width = ui.available_width();
    let cell_width = ((total_width - gap * (count.saturating_sub(1) as f32)) / count as f32).max(60.0);
    let mut clicked = None;

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(gap, 0.0);
        ui.spacing_mut().button_padding = Vec2::new(14.0, 10.0);

        ui.horizontal(|ui| {
            for (i, label) in labels.iter().enumerate() {
                let selected = i == selected_idx;
                let (bg, fg, border) = if selected {
                    (INK_PRIMARY, BG_WHITE, INK_PRIMARY)
                } else {
                    (BG_WHITE, INK_PRIMARY, BORDER_STRONG)
                };

                let btn = egui::Button::new(RichText::new(*label).size(13.0).strong().color(fg))
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::ZERO)
                    .min_size(Vec2::new(cell_width, 42.0));

                if ui.add(btn).clicked() {
                    clicked = Some(i);
                }
            }
        });
    });

    clicked
}

fn draw_select_package(
    ui: &mut egui::Ui,
    original_mem_kb: u64,
    brand_idx: &mut usize,
    ddr_idx: &mut usize,
    speed_idx: &mut usize,
    cap_idx: &mut usize,
) {
    let brand = RamBrand::ALL[*brand_idx];
    let ddr = DdrGeneration::ALL[*ddr_idx];
    let speeds = ddr.speeds();
    if *speed_idx >= speeds.len() {
        *speed_idx = 0;
    }
    let pkg = RamPackage {
        brand,
        ddr,
        speed: speeds[*speed_idx],
        capacity: CAPACITIES[*cap_idx],
    };

    // 3-column minimalist KPI bar
    flat_box(BG_SUBTLE, BORDER_SUBTLE).show(ui, |ui| {
        ui.columns(3, |cols| {
            cols[0].vertical(|ui| {
                section_label(ui, "RAM FISIK");
                ui.add_space(2.0);
                ui.label(
                    RichText::new(format_kb_as_gib(original_mem_kb))
                        .size(18.0)
                        .strong()
                        .monospace()
                        .color(INK_PRIMARY),
                );
            });
            cols[1].vertical(|ui| {
                section_label(ui, "TAMBAHAN CLOUD");
                ui.add_space(2.0);
                ui.label(
                    RichText::new(pkg.capacity.label)
                        .size(18.0)
                        .strong()
                        .monospace()
                        .color(INK_PRIMARY),
                );
            });
            cols[2].vertical(|ui| {
                section_label(ui, "ESTIMASI TOTAL");
                ui.add_space(2.0);
                ui.label(
                    RichText::new(format_kb_as_gib(
                        original_mem_kb + pkg.capacity.gb * 1024 * 1024,
                    ))
                    .size(18.0)
                    .strong()
                    .monospace()
                    .color(ACCENT_GREEN),
                );
            });
        });
    });

    ui.add_space(16.0);

    // 1. Brand (5 equal columns)
    section_label(ui, "01 / MERK MEMORI");
    ui.add_space(8.0);
    let brand_labels: Vec<&str> = RamBrand::ALL.iter().map(|b| b.as_str()).collect();
    if let Some(i) = segmented_row(ui, &brand_labels, *brand_idx) {
        *brand_idx = i;
    }

    ui.add_space(16.0);

    // 2. DDR Generation (3 equal columns)
    section_label(ui, "02 / GENERASI MEMORI");
    ui.add_space(8.0);
    let ddr_labels: Vec<&str> = DdrGeneration::ALL.iter().map(|d| d.as_str()).collect();
    if let Some(i) = segmented_row(ui, &ddr_labels, *ddr_idx) {
        *ddr_idx = i;
        *speed_idx = 0;
    }

    ui.add_space(16.0);

    // 3. Clock Speed (4 equal columns)
    section_label(ui, "03 / KECEPATAN CLOCK");
    ui.add_space(8.0);
    let speed_labels: Vec<&str> = DdrGeneration::ALL[*ddr_idx]
        .speeds()
        .iter()
        .map(|s| s.label)
        .collect();
    if let Some(i) = segmented_row(ui, &speed_labels, *speed_idx) {
        *speed_idx = i;
    }

    ui.add_space(16.0);

    // 4. Additional Capacity (5 equal columns)
    section_label(ui, "04 / KAPASITAS TAMBAHAN");
    ui.add_space(8.0);
    let cap_labels: Vec<&str> = CAPACITIES.iter().map(|c| c.label).collect();
    if let Some(i) = segmented_row(ui, &cap_labels, *cap_idx) {
        *cap_idx = i;
    }

    ui.add_space(16.0);

    // Technical spec strip
    flat_box(BG_WHITE, BORDER_SUBTLE).show(ui, |ui| {
        ui.horizontal(|ui| {
            section_label(ui, "SERI / PART");
            ui.add_space(10.0);
            ui.label(
                RichText::new(format!("{} ({})", pkg.brand.series_name(), pkg.part_number()))
                    .size(12.0)
                    .monospace()
                    .color(INK_PRIMARY),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(pkg.ddr.timing_profile())
                        .size(11.5)
                        .monospace()
                        .color(INK_MUTED),
                );
            });
        });
    });
}

fn draw_qris_payment(
    ui: &mut egui::Ui,
    pkg: RamPackage,
    payload: &str,
    qr_texture: Option<&TextureHandle>,
    qr_error: Option<&str>,
) {
    let crc = &payload[payload.len().saturating_sub(4)..];

    ui.columns(2, |cols| {
        // Left: Editorial QRIS box
        cols[0].vertical_centered(|ui| {
            flat_box(BG_WHITE, BORDER_STRONG).show(ui, |ui| {
                ui.label(
                    RichText::new("QRIS DINAMIS")
                        .size(13.0)
                        .strong()
                        .monospace()
                        .color(INK_PRIMARY),
                );
                ui.label(
                    RichText::new("DOWNLOAD RAM STORE · INDONESIA")
                        .size(10.5)
                        .monospace()
                        .color(INK_MUTED),
                );
                ui.add_space(10.0);

                if let Some(tex) = qr_texture {
                    ui.image((tex.id(), Vec2::splat(256.0)));
                } else if let Some(err) = qr_error {
                    ui.colored_label(ACCENT_RED, err);
                }

                ui.add_space(8.0);
                ui.label(
                    RichText::new("NMID ID2026000000001")
                        .size(10.5)
                        .monospace()
                        .color(INK_MUTED),
                );
            });
        });

        // Right: Clean invoice breakdown
        cols[1].vertical(|ui| {
            section_label(ui, "RINGKASAN TAGIHAN");
            ui.add_space(10.0);

            flat_box(BG_WHITE, BORDER_SUBTLE).show(ui, |ui| {
                kv_row(ui, "Merchant", "DOWNLOAD RAM STORE");
                ui.separator();
                kv_row(ui, "Kategori (MCC)", "5732 — Computer Store");
                ui.separator();
                kv_row(ui, "Produk", pkg.brand.series_name());
                ui.separator();
                kv_row(
                    ui,
                    "Spesifikasi",
                    &format!("{} {} @ {}", pkg.capacity.label, pkg.ddr, pkg.speed.label),
                );
                ui.separator();
                kv_row(ui, "Checksum CRC-16", &format!("0x{crc} (CCITT-FALSE ✓)"));
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Harga Pasaran").size(12.5).color(INK_SECONDARY));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        Frame::NONE
                            .fill(ACCENT_RED)
                            .corner_radius(CornerRadius::ZERO)
                            .inner_margin(Margin::symmetric(5, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("-{DISCOUNT_PCT}%"))
                                        .size(10.0)
                                        .strong()
                                        .monospace()
                                        .color(BG_WHITE),
                                );
                            });
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format_idr(pkg.market_price_idr()))
                                .size(12.5)
                                .monospace()
                                .strikethrough()
                                .color(INK_MUTED),
                        );
                    });
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("TOTAL NOMINAL")
                            .size(11.0)
                            .strong()
                            .monospace()
                            .color(INK_MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format_idr(pkg.price_idr()))
                                .size(22.0)
                                .strong()
                                .monospace()
                                .color(ACCENT_GREEN),
                        );
                    });
                });
            });

            ui.add_space(14.0);

            flat_box(ACCENT_AMBER_BG, ACCENT_AMBER_BORDER).show(ui, |ui| {
                ui.label(
                    RichText::new("INSTRUKSI PEMBAYARAN")
                        .size(10.5)
                        .strong()
                        .monospace()
                        .color(ACCENT_AMBER_TEXT),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Scan QRIS di samping dengan kamera HP atau aplikasi e-wallet Anda, lalu klik tombol konfirmasi di bawah untuk memulai pengunduhan.",
                    )
                    .size(12.5)
                    .color(ACCENT_AMBER_TEXT),
                );
            });
        });
    });
}

fn kv_row(ui: &mut egui::Ui, key: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).size(12.5).color(INK_SECONDARY));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(value)
                    .size(12.5)
                    .strong()
                    .color(INK_PRIMARY),
            );
        });
    });
    ui.add_space(4.0);
}

fn draw_downloading(
    ui: &mut egui::Ui,
    pkg: RamPackage,
    progress: f32,
    helper_status: &HelperStatus,
) {
    let pct = (progress * 100.0).round() as u16;

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            section_label(ui, "INSTALASI MODUL VIRTUAL");
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!(
                    "{} {} {} @ {}",
                    pkg.brand.series_name(),
                    pkg.capacity.label,
                    pkg.ddr,
                    pkg.speed.label
                ))
                .size(18.0)
                .strong()
                .color(INK_PRIMARY),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::BOTTOM), |ui| {
            ui.label(
                RichText::new(format!("{pct}%"))
                    .size(22.0)
                    .strong()
                    .monospace()
                    .color(INK_PRIMARY),
            );
        });
    });

    ui.add_space(12.0);

    ui.add(
        ProgressBar::new(progress)
            .desired_height(10.0)
            .corner_radius(CornerRadius::ZERO)
            .fill(INK_PRIMARY)
            .animate(progress < 1.0 || matches!(helper_status, HelperStatus::WaitingAuth(_))),
    );

    ui.add_space(20.0);

    let steps: Vec<(u16, String)> = vec![
        (5, "Verifying QRIS payment receipt with Cloud Bank...".into()),
        (
            18,
            format!(
                "Downloading {} {} ({}) from Jakarta Edge CDN...",
                pkg.brand.series_name(),
                pkg.ddr,
                pkg.capacity.label
            ),
        ),
        (
            35,
            "Checking virtual silicon wafer & ECC parity checksums...".into(),
        ),
        (
            52,
            format!(
                "Soldering virtual {} DRAM chips to motherboard slot...",
                pkg.ddr
            ),
        ),
        (
            70,
            format!(
                "Configuring XMP/EXPO timings ({} @ {})...",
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
            "Mounting virtual memory space — requesting root via pkexec...".into(),
        ),
    ];

    section_label(ui, "KERNEL LOG");
    ui.add_space(8.0);

    flat_box(BG_SUBTLE, BORDER_SUBTLE).show(ui, |ui| {
        for (threshold, text) in steps {
            if pct >= threshold {
                let done = pct > threshold && threshold < 100;
                ui.horizontal(|ui| {
                    if done {
                        ui.label(
                            RichText::new("OK")
                                .monospace()
                                .size(11.5)
                                .strong()
                                .color(ACCENT_GREEN),
                        );
                    } else {
                        ui.label(
                            RichText::new("..")
                                .monospace()
                                .size(11.5)
                                .strong()
                                .color(ACCENT_AMBER_BORDER),
                        );
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(text)
                            .monospace()
                            .size(12.0)
                            .color(INK_PRIMARY),
                    );
                });
                ui.add_space(3.0);
            }
        }
    });

    if let HelperStatus::WaitingAuth(_) = helper_status {
        ui.add_space(14.0);
        flat_box(ACCENT_AMBER_BG, ACCENT_AMBER_BORDER).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Masukkan kata sandi pada dialog Polkit (pkexec) untuk mengaktifkan RAM virtual.",
                    )
                    .size(12.5)
                    .strong()
                    .color(ACCENT_AMBER_TEXT),
                );
            });
        });
    } else if let HelperStatus::Failed(err) = helper_status {
        ui.add_space(14.0);
        flat_box(ACCENT_RED_BG, ACCENT_RED).show(ui, |ui| {
            ui.label(
                RichText::new(format!("Otorisasi gagal: {err}"))
                    .size(12.5)
                    .strong()
                    .color(ACCENT_RED),
            );
        });
    }
}

fn draw_active(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    original_mem_kb: u64,
    pkg: RamPackage,
    helper_alive: bool,
    uptime_secs: u64,
    copied_feedback: &mut Option<(String, Instant)>,
) {
    // Clean flat status banner
    let (bg, border, title, fg) = if helper_alive {
        (
            ACCENT_GREEN_BG,
            ACCENT_GREEN,
            format!("AKTIF · RAM virtual terpasang ({uptime_secs}d) — /proc/meminfo & udevd tersinkronisasi"),
            ACCENT_GREEN_DARK,
        )
    } else {
        (
            ACCENT_RED_BG,
            ACCENT_RED,
            "TERHENTI · Helper root berhenti, konfigurasi RAM dikembalikan ke kondisi asli.".into(),
            ACCENT_RED,
        )
    };

    flat_box(bg, border).show(ui, |ui| {
        ui.label(RichText::new(title).size(13.0).strong().color(fg));
    });

    ui.add_space(16.0);

    let live_total_kb =
        read_mem_total_kb().unwrap_or(original_mem_kb + pkg.capacity.gb * 1024 * 1024);

    // 3-column live KPI metrics
    ui.columns(3, |cols| {
        flat_box(BG_WHITE, BORDER_SUBTLE).show(&mut cols[0], |ui| {
            section_label(ui, "RAM FISIK");
            ui.add_space(4.0);
            ui.label(
                RichText::new(format_kb_as_gib(original_mem_kb))
                    .size(20.0)
                    .strong()
                    .monospace()
                    .color(INK_PRIMARY),
            );
        });
        flat_box(BG_WHITE, BORDER_SUBTLE).show(&mut cols[1], |ui| {
            section_label(ui, "CLOUD DIMM");
            ui.add_space(4.0);
            ui.label(
                RichText::new(pkg.capacity.label)
                    .size(20.0)
                    .strong()
                    .monospace()
                    .color(INK_PRIMARY),
            );
        });
        flat_box(BG_SUBTLE, BORDER_STRONG).show(&mut cols[2], |ui| {
            section_label(ui, "TOTAL TERBACA OS");
            ui.add_space(4.0);
            ui.label(
                RichText::new(format_kb_as_gib(live_total_kb))
                    .size(20.0)
                    .strong()
                    .monospace()
                    .color(ACCENT_GREEN),
            );
        });
    });

    ui.add_space(16.0);

    // Spec row
    flat_box(BG_WHITE, BORDER_SUBTLE).show(ui, |ui| {
        kv_row(
            ui,
            "Merk & Part Number",
            &format!("{} ({})", pkg.brand.series_name(), pkg.part_number()),
        );
        ui.separator();
        kv_row(
            ui,
            "Generasi & Kecepatan",
            &format!("{} @ {}", pkg.ddr, pkg.speed.label),
        );
        ui.separator();
        kv_row(ui, "Profil Timing", pkg.ddr.timing_profile());
    });

    ui.add_space(16.0);

    // Verification commands
    section_label(ui, "VERIFIKASI DI TERMINAL / GUI");
    ui.add_space(8.0);

    flat_box(BG_SUBTLE, BORDER_SUBTLE).show(ui, |ui| {
        let commands = [
            ("Memory", "free -h"),
            (
                "DMI / DDR",
                "udevadm info -q property /sys/devices/virtual/dmi/id | grep MEMORY_DEVICE",
            ),
            ("Monitor", "htop  /  neofetch  /  gnome-system-monitor"),
        ];

        for (i, (label, cmd)) in commands.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.allocate_ui(Vec2::new(72.0, 20.0), |ui| {
                    ui.label(RichText::new(*label).size(12.0).color(INK_SECONDARY));
                });
                ui.label(
                    RichText::new(*cmd)
                        .monospace()
                        .size(11.5)
                        .color(INK_PRIMARY),
                );
                if i < 2 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let is_copied = copied_feedback.as_ref().is_some_and(|(k, t)| {
                            k == *label && t.elapsed() < Duration::from_secs(2)
                        });
                        let btn_text = if is_copied { "TERSALIN" } else { "SALIN" };
                        let btn = egui::Button::new(
                            RichText::new(btn_text)
                                .size(10.5)
                                .monospace()
                                .strong()
                                .color(if is_copied { ACCENT_GREEN } else { INK_PRIMARY }),
                        )
                        .fill(BG_WHITE)
                        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                        .corner_radius(CornerRadius::ZERO);

                        if ui.add(btn).clicked() {
                            ctx.copy_text((*cmd).to_string());
                            *copied_feedback = Some(((*label).to_string(), Instant::now()));
                        }
                    });
                }
            });
            if i < commands.len() - 1 {
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);
            }
        }
    });
}

fn configure_flat_light_visuals(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = BG_WHITE;
    visuals.window_fill = BG_WHITE;
    visuals.extreme_bg_color = BG_SUBTLE;
    visuals.faint_bg_color = BG_SUBTLE;
    visuals.window_corner_radius = CornerRadius::ZERO;
    visuals.menu_corner_radius = CornerRadius::ZERO;
    visuals.window_shadow = egui::Shadow::NONE;
    visuals.popup_shadow = egui::Shadow::NONE;
    visuals.widgets.noninteractive.corner_radius = CornerRadius::ZERO;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.corner_radius = CornerRadius::ZERO;
    visuals.widgets.hovered.corner_radius = CornerRadius::ZERO;
    visuals.widgets.hovered.weak_bg_fill = BG_SUBTLE;
    visuals.widgets.active.corner_radius = CornerRadius::ZERO;
    visuals.widgets.open.corner_radius = CornerRadius::ZERO;
    ctx.set_visuals(visuals);
}

pub fn run() -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("DOWNLOAD RAM — Linux Cloud Memory Store")
            .with_inner_size([800.0, 690.0])
            .with_min_inner_size([720.0, 640.0]),
        ..Default::default()
    };

    eframe::run_native(
        "DOWNLOAD RAM",
        options,
        Box::new(|cc| {
            configure_flat_light_visuals(&cc.egui_ctx);
            Ok(Box::new(DownloadRamApp::new()))
        }),
    )
    .map_err(|e| format!("Gagal membuka jendela GUI: {e}"))
}
