# DOWNLOAD RAM™ (Linux Parody App)

A Linux-only parody **"Buy & Download RAM"** desktop GUI and terminal TUI application written in **Rust**.

Choose your preferred RAM brand, DDR generation, clock speed (MT/s), and additional capacity, complete a simulated payment using a **format-valid dynamic EMVCo QRIS code** (scannable by phone cameras / e-wallets), watch the parody download & kernel injection progress bar, and temporarily spoof your system's memory reporting at the OS level so tools like `free -h`, `htop`, `neofetch`, `udevadm`, and **GNOME System Monitor** display your newly "downloaded" RAM.

> **Disclaimer:** This is a parody/prank application. It does **not** add real physical memory and does **not** charge real money (the QRIS payload uses a fictional merchant ID). All OS-level modifications are **100% temporary** and automatically cleaned up when the app exits—including on `Ctrl+C`, window close, or `kill -9`.

## Demo

[![DOWNLOAD RAM Demo](assets/demo.webp)](assets/demo.mp4)

> Click the preview above or open [`assets/demo.mp4`](assets/demo.mp4) to watch the full-speed HD video.

## Features

- **Single-Binary Architecture (`clap`):**
  - **Desktop GUI (Default):** Clean, flat, pure-white light-mode interface built with `eframe`/`egui` (native Wayland & X11).
  - **Terminal TUI (`--tui`):** Interactive terminal interface built with `ratatui` & `crossterm`.
  - **Privileged Helper (`--helper`):** Automatically invoked via `pkexec` as `root` only when activating virtual RAM.
- **Realistic Package Configurator:**
  - **Brands:** V-GeN, Crucial, Kingston, Corsair, G.SKILL (with realistic part numbers & price tiers).
  - **Generations & Speeds:**
    - **DDR3:** `1333`, `1600`, `1866`, `2133 MT/s`
    - **DDR4:** `2400`, `2666`, `3200`, `3600 MT/s`
    - **DDR5:** `4800`, `5600`, `6400`, `8000 MT/s (OC)`
  - **Additional Capacity:** `+8 GB`, `+16 GB`, `+32 GB`, `+64 GB`, `+128 GB`.
  - **Market Pricing + 40% Discount:** Dynamic Rupiah pricing based on Indonesian market ranges with a `-40%` promo badge.
- **Format-Valid Dynamic QRIS (EMVCo MPM + CRC-16/CCITT-FALSE):**
  - Generates compliant EMVCo Merchant Presented Mode payloads (`000201010212...`) with dynamic Tag `54` amount and verified Tag `63` `CRC-16/CCITT-FALSE` checksum.
  - Rendered as a crisp pixel-perfect texture in GUI mode and `unicode::Dense1x2` with quiet zone in TUI mode.
- **Temporary OS-Level Memory Spoofing & Guaranteed Auto-Cleanup:**
  - Holds an open file descriptor to the real `/proc/meminfo`, bind-mounts `/run/download-ram/meminfo` over `/proc/meminfo`, and syncs live memory stats every 250 ms.
  - Writes a temporary udev rule in `/run/udev/rules.d/99-download-ram.rules` to inject a virtual Cloud DIMM (`MEMORY_DEVICE_*` with chosen brand, part number, DDR type, speed MT/s, and size) and reloads `udevadm`.
  - Continuously monitors the UI process PID (`/proc/<UI_PID>/status`) and POSIX signals (`SIGINT`, `SIGTERM`, `SIGHUP`). Closing the app—even via `kill -9`—immediately unmounts `/proc/meminfo`, removes temporary files/rules, and triggers `udevadm` to restore original hardware info.

## Requirements

- Linux (Wayland or X11 for GUI mode)
- Rust toolchain (`cargo`, `rustc`)
- `polkit` (`pkexec`) and `udevadm` (standard on most desktop Linux distributions)

## Build & Run

```bash
# Run unit tests
cargo test

# Build release binary
cargo build --release

# Launch Desktop GUI (default)
./target/release/download-ram

# Launch Terminal TUI mode
./target/release/download-ram --tui
```

## Verifying Active Virtual RAM

While the app is on the **Active** screen, open a new terminal or system monitor to inspect the spoofed RAM:

```bash
free -h
htop
neofetch
udevadm info -q property /sys/devices/virtual/dmi/id | grep MEMORY_DEVICE
```

Or open **GNOME System Monitor** (`gnome-system-monitor`). Closing `download-ram` immediately reverts everything back to normal.

## License

This project is licensed under the [MIT License](LICENSE).
