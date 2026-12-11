use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::meminfo::spoof_meminfo;
use crate::models::RamBrand;

const RUNTIME_DIR: &str = "/run/download-ram";
const FAKE_MEMINFO_PATH: &str = "/run/download-ram/meminfo";
const PROC_MEMINFO_PATH: &str = "/proc/meminfo";
const UDEV_RULES_DIR: &str = "/run/udev/rules.d";
const UDEV_RULE_PATH: &str = "/run/udev/rules.d/99-download-ram.rules";
const DMI_SYS_PATH: &str = "/sys/devices/virtual/dmi/id";

struct CleanupGuard {
    meminfo_mounted: bool,
    udev_installed: bool,
}

impl CleanupGuard {
    fn new() -> Self {
        Self {
            meminfo_mounted: false,
            udev_installed: false,
        }
    }

    fn cleanup(&mut self) {
        if self.meminfo_mounted {
            if let Ok(target) = CString::new(PROC_MEMINFO_PATH) {
                // Try normal unmount first; fall back to lazy unmount (MNT_DETACH) if busy.
                let rc = unsafe { libc::umount2(target.as_ptr(), 0) };
                if rc != 0 {
                    unsafe {
                        libc::umount2(target.as_ptr(), libc::MNT_DETACH);
                    }
                }
            }
            self.meminfo_mounted = false;
        }

        let _ = fs::remove_file(FAKE_MEMINFO_PATH);
        let _ = fs::remove_dir(RUNTIME_DIR);

        if self.udev_installed {
            let _ = fs::remove_file(UDEV_RULE_PATH);
            reload_and_trigger_udev();
            self.udev_installed = false;
        }
    }
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

pub fn run(ui_pid: u32, add_gb: u64, ddr: &str, speed: u32, brand_str: &str) -> Result<(), String> {
    // 1. Validate privileges & arguments
    if unsafe { libc::geteuid() } != 0 {
        return Err("Mode --helper harus dijalankan sebagai root (via pkexec).".into());
    }
    if !matches!(ddr, "DDR3" | "DDR4" | "DDR5") {
        return Err(format!("Generasi DDR tidak valid: {ddr}"));
    }
    if add_gb == 0 || add_gb > 1024 {
        return Err(format!("Kapasitas tambahan tidak valid: {add_gb} GB"));
    }
    if speed < 100 || speed > 20_000 {
        return Err(format!("Kecepatan MT/s tidak valid: {speed}"));
    }
    let brand = RamBrand::from_cli_str(brand_str)
        .ok_or_else(|| format!("Merk RAM tidak valid: {brand_str}"))?;

    // 2. Register signal handlers for graceful cleanup
    let term_flag = Arc::new(AtomicBool::new(false));
    for sig in [
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGHUP,
    ] {
        signal_hook::flag::register(sig, Arc::clone(&term_flag))
            .map_err(|e| format!("Gagal mendaftarkan signal handler: {e}"))?;
    }

    let mut guard = CleanupGuard::new();

    // 3. Open the REAL /proc/meminfo BEFORE bind-mounting over it.
    //    Holding this file descriptor lets us keep reading real-time kernel stats
    //    even while /proc/meminfo is masked by our bind mount.
    let mut real_meminfo = File::open(PROC_MEMINFO_PATH)
        .map_err(|e| format!("Gagal membuka /proc/meminfo asli: {e}"))?;

    // 4. Prepare /run/download-ram/meminfo (world-readable so non-root tools can read it)
    fs::create_dir_all(RUNTIME_DIR)
        .map_err(|e| format!("Gagal membuat {RUNTIME_DIR}: {e}"))?;
    let _ = fs::set_permissions(RUNTIME_DIR, fs::Permissions::from_mode(0o755));

    let mut fake_meminfo = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(FAKE_MEMINFO_PATH)
        .map_err(|e| format!("Gagal membuat {FAKE_MEMINFO_PATH}: {e}"))?;
    let _ = fs::set_permissions(FAKE_MEMINFO_PATH, fs::Permissions::from_mode(0o644));

    // Write initial spoofed /proc/meminfo content
    sync_meminfo(&mut real_meminfo, &mut fake_meminfo, add_gb)
        .map_err(|e| format!("Gagal menulis meminfo awal: {e}"))?;

    // 5. Bind-mount /run/download-ram/meminfo over /proc/meminfo
    bind_mount(FAKE_MEMINFO_PATH, PROC_MEMINFO_PATH)?;
    guard.meminfo_mounted = true;

    // 6. Install temporary udev rule in /run/udev/rules.d/ for udevadm DMI memory info
    if install_udev_rule(brand, add_gb, ddr, speed).is_ok() {
        guard.udev_installed = true;
    }

    // 7. Notify UI process that spoofing is active!
    println!("READY");
    let _ = io::stdout().flush();

    // 8. Monitor UI PID and live-update /proc/meminfo until UI exits (even via kill -9)
    //    or helper receives a termination signal.
    while !term_flag.load(Ordering::Relaxed) && is_process_alive(ui_pid) {
        let _ = sync_meminfo(&mut real_meminfo, &mut fake_meminfo, add_gb);
        thread::sleep(Duration::from_millis(250));
    }

    // CleanupGuard::drop automatically unmounts /proc/meminfo and removes udev rules.
    guard.cleanup();
    Ok(())
}

fn sync_meminfo(real_fd: &mut File, fake_fd: &mut File, add_gb: u64) -> io::Result<()> {
    real_fd.seek(SeekFrom::Start(0))?;
    let mut raw = String::with_capacity(2048);
    real_fd.read_to_string(&mut raw)?;

    let spoofed = spoof_meminfo(&raw, add_gb);
    let bytes = spoofed.as_bytes();

    // Overwrite in-place at offset 0 then shrink length so readers never see an empty file.
    fake_fd.seek(SeekFrom::Start(0))?;
    fake_fd.write_all(bytes)?;
    fake_fd.set_len(bytes.len() as u64)?;
    Ok(())
}

fn bind_mount(source: &str, target: &str) -> Result<(), String> {
    let src = CString::new(source).map_err(|e| e.to_string())?;
    let dst = CString::new(target).map_err(|e| e.to_string())?;

    let rc = unsafe {
        libc::mount(
            src.as_ptr(),
            dst.as_ptr(),
            std::ptr::null(),
            libc::MS_BIND,
            std::ptr::null(),
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        return Err(format!("mount --bind {source} {target} gagal: {err}"));
    }
    Ok(())
}

fn is_process_alive(pid: u32) -> bool {
    let status_path = format!("/proc/{pid}/status");
    let Ok(content) = fs::read_to_string(&status_path) else {
        return false;
    };

    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("State:") {
            let state = rest.trim();
            // 'Z' = zombie, 'X' = dead
            if state.starts_with('Z') || state.starts_with('X') {
                return false;
            }
            return true;
        }
    }
    true
}

fn detect_existing_dimm_count() -> usize {
    let output = Command::new("udevadm")
        .args(["info", "-q", "property", DMI_SYS_PATH])
        .output();

    if let Ok(out) = output {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if let Some(val) = line.strip_prefix("MEMORY_ARRAY_NUM_DEVICES=")
                && let Ok(n) = val.trim().parse::<usize>()
            {
                return n;
            }
        }
    }
    2
}

fn install_udev_rule(brand: RamBrand, add_gb: u64, ddr: &str, speed: u32) -> io::Result<()> {
    if !Path::new(DMI_SYS_PATH).exists() {
        return Ok(());
    }

    fs::create_dir_all(UDEV_RULES_DIR)?;
    let existing = detect_existing_dimm_count();
    let new_idx = existing;
    let new_total = existing + 1;
    let size_bytes: u64 = add_gb.saturating_mul(1024 * 1024 * 1024);
    let manufacturer = brand.manufacturer();
    let part_number = brand.part_number(ddr, add_gb, speed);

    let rule = format!(
        "SUBSYSTEM==\"dmi\", KERNEL==\"id\", \
ENV{{MEMORY_ARRAY_NUM_DEVICES}}=\"{new_total}\", \
ENV{{MEMORY_DEVICE_{new_idx}_PRESENT}}=\"1\", \
ENV{{MEMORY_DEVICE_{new_idx}_SIZE}}=\"{size_bytes}\", \
ENV{{MEMORY_DEVICE_{new_idx}_VOLATILE_SIZE}}=\"{size_bytes}\", \
ENV{{MEMORY_DEVICE_{new_idx}_TYPE}}=\"{ddr}\", \
ENV{{MEMORY_DEVICE_{new_idx}_TYPE_DETAIL}}=\"Synchronous Unbuffered (Cloud Virtualized)\", \
ENV{{MEMORY_DEVICE_{new_idx}_SPEED_MTS}}=\"{speed}\", \
ENV{{MEMORY_DEVICE_{new_idx}_CONFIGURED_SPEED_MTS}}=\"{speed}\", \
ENV{{MEMORY_DEVICE_{new_idx}_FORM_FACTOR}}=\"DIMM\", \
ENV{{MEMORY_DEVICE_{new_idx}_LOCATOR}}=\"CLOUD_DIMM_0\", \
ENV{{MEMORY_DEVICE_{new_idx}_BANK_LOCATOR}}=\"VIRTUAL_CLOUD_BANK\", \
ENV{{MEMORY_DEVICE_{new_idx}_MANUFACTURER}}=\"{manufacturer}\", \
ENV{{MEMORY_DEVICE_{new_idx}_PART_NUMBER}}=\"{part_number}\", \
ENV{{MEMORY_DEVICE_{new_idx}_SERIAL_NUMBER}}=\"DR4M20260001\"\n"
    );

    fs::write(UDEV_RULE_PATH, rule)?;
    reload_and_trigger_udev();
    Ok(())
}

fn reload_and_trigger_udev() {
    let _ = Command::new("udevadm")
        .args(["control", "--reload-rules"])
        .output();
    let _ = Command::new("udevadm")
        .args(["trigger", "--action=change", DMI_SYS_PATH])
        .output();
    let _ = Command::new("udevadm")
        .args(["settle", "--timeout=3"])
        .output();
}
