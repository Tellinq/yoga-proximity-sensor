pub mod activity;

use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use clap::{Parser, ValueEnum};
use log::{debug, info, LevelFilter};
use regex::Regex;
use tempfile::NamedTempFile;
use std::sync::atomic::{AtomicI32, Ordering};
use wayland_idle_listener::start_idle_listener;
use yoga_book_modes::PostureTracker;
use yoga_book_modes::dock::DockSensor;
use activity::{Activity, ActivityConfig};

// Configurable thresholds (in meters)
const WAKE_THRESHOLD: f64 = 0.50;
const AWAY_THRESHOLD: f64 = 1.75;
const DIM_WAIT: u64 = 5;
const SCREEN_OFF_WAIT: u64 = 10;
/// Seconds without input before the compositor reports idle. Hardware activity counts for as
/// long, so both kinds of activity behave alike.
const IDLE_TIMEOUT: u32 = 5;

#[derive(Debug, Clone)]
pub struct ProxSensor {
    pub path: PathBuf,
}

impl ProxSensor {
    /// Detect proximity sensor with in_attention_input.
    pub fn detect() -> Option<ProxSensor> {
        if let Ok(entries) = fs::read_dir("/sys/bus/iio/devices/") {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() && fs::read_to_string(path.join("name")).map_or(false, |n| n.trim() == "prox") {
                    if path.join("in_attention_input").exists() {
                        return Some(ProxSensor { path });
                    }
                }
            }
        }
        None
    }

    /// Read proximity values: (prox0, prox1, scale1, attention).
    pub fn read(&self) -> Result<(i32, f64, f64, i32), io::Error> {
        let prox0: i32 = fs::read_to_string(self.path.join("in_proximity0_raw"))?.trim().parse().unwrap_or(0);
        let prox1: f64 = fs::read_to_string(self.path.join("in_proximity1_raw"))?.trim().parse().unwrap_or(0.0);
        let scale1: f64 = fs::read_to_string(self.path.join("in_proximity1_scale"))?.trim().parse().unwrap_or(1.0);
        let attention: i32 = fs::read_to_string(self.path.join("in_attention_input"))?.trim().parse().unwrap_or(0);
        Ok((prox0, prox1, scale1, attention))
    }

    /// Compute distance = prox1 * scale1.
    pub fn compute_distance(prox1: f64, scale1: f64) -> f64 {
        prox1 * scale1
    }
}

/// CLI args (ports script options).
#[derive(Parser, Debug)]
#[command(name = "prox", about = "Proximity detection script ported to Rust")]
pub struct Args {
    #[arg(long, default_value = "INFO")]
    pub log_level: String,

    #[arg(long)]
    pub allowed_modes: Option<String>,

    #[arg(long)]
    pub blacklist_modes: Option<String>,

    #[arg(long, action)]
    pub test: bool,

    /// Degrees the hinge has to move to count as activity.
    #[arg(long, default_value_t = 10.0)]
    pub hinge_threshold: f64,

    /// Don't count moving the hinge as activity.
    #[arg(long)]
    pub no_hinge_activity: bool,

    /// Don't count docking, moving or detaching the keyboard as activity.
    #[arg(long)]
    pub no_dock_activity: bool,

    /// Don't count posture changes (e.g. Laptop to Tent) as activity.
    #[arg(long)]
    pub no_mode_activity: bool,

    /// Compositor whose screens to turn off; auto detects it from the session.
    #[arg(long, value_enum, default_value_t = Backend::Auto)]
    pub backend: Backend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Backend {
    Auto,
    /// niri, with the ii Quickshell lock screen
    Niri,
    /// KDE Plasma (KWin)
    Kde,
}

impl Backend {
    pub fn detect() -> Backend {
        // XDG_CURRENT_DESKTOP first: the systemd user environment can keep a stale NIRI_SOCKET
        // from an earlier niri session.
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
        if desktop.split(':').any(|d| d == "kde") {
            Backend::Kde
        } else if desktop.split(':').any(|d| d == "niri") || std::env::var_os("NIRI_SOCKET").is_some() {
            Backend::Niri
        } else if std::env::var_os("KDE_FULL_SESSION").is_some() {
            Backend::Kde
        } else {
            Backend::Niri
        }
    }
}

/// Check if mode matches any pattern in list (supports '*' as wildcard).
fn mode_matches(mode: &str, patterns: &[String]) -> bool {
    for pat in patterns {
        let re_str = pat.replace("*", ".*");
        if let Ok(re) = Regex::new(&format!("^{}$", re_str)) {
            if re.is_match(mode) {
                return true;
            }
        }
    }
    false
}

/// Check if mode is allowed (not blacklisted, matches allowed if specified).
pub fn is_mode_allowed(mode: &str, allowed: &[String], blacklisted: &[String]) -> bool {
    if mode.is_empty() || mode.to_lowercase().starts_with("unknown") {
        return false;
    }
    if mode_matches(mode, blacklisted) {
        return false;
    }
    if allowed.is_empty() {
        return true;
    }
    mode_matches(mode, allowed)
}

/// Dim backlights to 50% (ports dim_backlights using brightnessctl).
pub fn dim_backlights() -> Result<(), io::Error> {
    let output = Command::new("brightnessctl").arg("--list").arg("-m").output()?;
    let lines = String::from_utf8_lossy(&output.stdout);
    for line in lines.lines() {
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() >= 3 && parts[1] == "backlight" {
            let dev = parts[0];
            let current: i32 = parts[2].parse().unwrap_or(0);
            let half = (current + 1) / 2;
            Command::new("brightnessctl").arg("--save").arg("-d").arg(dev).output()?;
            Command::new("brightnessctl").arg("set").arg(half.to_string()).arg("-d").arg(dev).arg("-q").output()?;
        }
    }
    Ok(())
}

/// Restore backlights (ports restore_backlights).
pub fn restore_backlights() -> Result<(), io::Error> {
    let output = Command::new("brightnessctl").arg("--list").arg("-m").output()?;
    let lines = String::from_utf8_lossy(&output.stdout);
    for line in lines.lines() {
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() >= 3 && parts[1] == "backlight" {
            let dev = parts[0];
            Command::new("brightnessctl").arg("--restore").arg("-d").arg(dev).arg("-q").output()?;
        }
    }
    Ok(())
}

/// Turn off/on screens and lock (ports turn_off_screen, turn_on_screen, lock_screen).
pub fn turn_off_screen(backend: Backend) {
    match backend {
        Backend::Kde => Command::new("kscreen-doctor").arg("--dpms").arg("off").output().ok(),
        _ => Command::new("niri").arg("msg").arg("action").arg("power-off-monitors").output().ok(),
    };
}

pub fn turn_on_screen(backend: Backend) {
    match backend {
        Backend::Kde => Command::new("kscreen-doctor").arg("--dpms").arg("on").output().ok(),
        _ => Command::new("niri").arg("msg").arg("action").arg("power-on-monitors").output().ok(),
    };
}

pub fn lock_screen(backend: Backend) {
    match backend {
        // Through D-Bus rather than `loginctl lock-session`, which needs a session and a
        // systemd user service has none.
        Backend::Kde => Command::new("busctl")
            .args(["--user", "call", "org.freedesktop.ScreenSaver", "/ScreenSaver", "org.freedesktop.ScreenSaver", "Lock"])
            .output()
            .ok(),
        _ => Command::new("qs").arg("-c").arg("ii").arg("ipc").arg("call").arg("lock").arg("activate").output().ok(),
    };
}

/// Main polling loop (ports main_loop).
pub fn run_loop(args: Args) {
    env_logger::builder().filter_level(match args.log_level.as_str() {
        "DEBUG" => LevelFilter::Debug,
        "INFO" => LevelFilter::Info,
        _ => LevelFilter::Off,
    }).init();

    let allowed: Vec<String> = args.allowed_modes.map(|s| s.split(',').map(|p| p.trim().to_string()).collect()).unwrap_or_default();
    let blacklisted: Vec<String> = args.blacklist_modes.map(|s| s.split(',').map(|p| p.trim().to_string()).collect()).unwrap_or_default();

    let sensor = ProxSensor::detect().expect("No proximity sensor found");
    let backend = if args.backend == Backend::Auto { Backend::detect() } else { args.backend };
    info!("Backend: {:?}", backend);

    // Start idle monitor (spawn wayland-idle-listener)
    let idle_file = NamedTempFile::new().unwrap();
    let idle_path = idle_file.path().to_path_buf();
    let idle_state = Arc::new(AtomicI32::new(0));
    let idle_state_clone = idle_state.clone();
    start_idle_listener(IDLE_TIMEOUT, move |is_idled| {
        idle_state_clone.store(if is_idled { 1 } else { 0 }, Ordering::Relaxed);
    });

    let mut last_near_time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();
    let mut away_state = 0;
    // Unknown readings show up briefly while moving between postures; hold the last posture
    // through them, but not indefinitely, so a posture the sensors can't place doesn't stick.
    let mut posture = PostureTracker::new(0, 1).keep_unknown_for(Duration::from_secs(3));
    let mut dock = DockSensor::new(None);
    let mut activity = Activity::new(ActivityConfig {
        hinge_threshold: (!args.no_hinge_activity).then_some(args.hinge_threshold),
        dock: !args.no_dock_activity,
        mode: !args.no_mode_activity,
    });
    let mut last_activity: Option<Instant> = None;

    loop {
        let hinge = posture.hinge_angle();
        let mode = hinge.and_then(|angle| posture.update_with_hinge(angle)).map(str::to_string);
        // Checked in every mode, so returning to an allowed one counts too.
        if let Some(change) = activity.check(hinge, dock.read(), mode.as_deref()) {
            info!("Activity: {}", change);
            last_activity = Some(Instant::now());
        }
        let mode = mode.unwrap_or_else(|| "Unknown".to_string());

        if !is_mode_allowed(&mode, &allowed, &blacklisted) {
            debug!("Mode '{}' not allowed; skipping", mode);
            thread::sleep(Duration::from_millis(500));
            continue;
        }

        let mut idle_content = String::new();
        fs::File::open(&idle_path).unwrap().read_to_string(&mut idle_content).unwrap();
        // let idle_state: i32 = idle_content.trim().split('=').nth(1).unwrap_or("0").parse().unwrap_or(0);
        let idle_state = idle_state.load(Ordering::Relaxed);

        let (prox0, prox1, scale1, _attention) = sensor.read().unwrap_or((0, 0.0, 1.0, 0));
        let distance = ProxSensor::compute_distance(prox1, scale1);
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();

        let near = if away_state > 0 {
            distance <= WAKE_THRESHOLD
        } else if prox0 == 1 {
            true
        } else {
            !(prox0 == 0 && distance >= AWAY_THRESHOLD)
        };

        let active = last_activity.is_some_and(|at| at.elapsed() < Duration::from_secs(IDLE_TIMEOUT.into()));
        if near || idle_state == 0 || active {
            last_near_time = now;
            if away_state > 0 {
                restore_backlights().ok();
            }
            if away_state > 1 {
                debug!("Turning screen back on");
                turn_on_screen(backend);
            }
            away_state = 0;
        } else if idle_state == 1 {
            let away_for = now - last_near_time;
            info!("Away for {}s", away_for);

            if away_for >= DIM_WAIT && away_state == 0 {
                debug!("Dimming backlights after {}s away", away_for);
                dim_backlights().ok();
                away_state = 1;
            }
            if away_for >= SCREEN_OFF_WAIT && away_state == 1 {
                debug!("Turning off screen (away {}s)", away_for);
                turn_off_screen(backend);
                away_state = 2;
            }
            if away_for >= SCREEN_OFF_WAIT + 5 && away_state == 2 {
                debug!("Locking screen (away {}s)", away_for);
                lock_screen(backend);
                away_state = 3;
            }
        }

        thread::sleep(Duration::from_millis(500));
    }
}

/// Run self-tests (ports run_tests).
pub fn run_tests() {
    // Test mode allowed/blacklisted
    assert!(is_mode_allowed("Laptop:Propped", &[], &[]));
    assert!(!is_mode_allowed("Unknown", &[], &[]));
    // Add more assertions from script tests...
    println!("All tests pass");
}