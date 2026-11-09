pub mod activity;
pub mod config;

use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use clap::{Parser, Subcommand, ValueEnum};
use log::{debug, info, warn, LevelFilter};
use regex::Regex;
use wayland_idle_listener::start_idle_listener;
use yoga_book_modes::PostureTracker;
use yoga_book_modes::conf;
use yoga_book_modes::dock::DockSensor;
use yoga_book_modes::monitors::{self, MonitorSet};
use activity::{Activity, ActivityConfig};
use config::Config;

// Configurable thresholds (in meters)
const WAKE_THRESHOLD: f64 = 0.50;
const AWAY_THRESHOLD: f64 = 1.75;
/// The compositor reports idleness after this; `idle_delay` counts on from there, so it can
/// change without re-registering.
const IDLE_NOTIFY: u32 = 1;
const MONITOR_POLL: Duration = Duration::from_secs(2);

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
    #[command(subcommand)]
    pub command: Option<Cmd>,

    #[arg(long, default_value = "INFO")]
    pub log_level: String,

    /// Postures to run in, until the config file sets `allowed_modes`.
    #[arg(long)]
    pub allowed_modes: Option<String>,

    /// Postures never to run in, until the config file sets `blocked_modes`.
    #[arg(long)]
    pub blacklist_modes: Option<String>,

    /// Config file; by default ~/.config/yoga-prox.conf.
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,

    /// State file for status displays; by default $XDG_RUNTIME_DIR/yoga-prox/state.
    #[arg(long, global = true)]
    pub state: Option<PathBuf>,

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

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Print the daemon's state.
    Status,
    /// Change a setting; the daemon picks it up right away.
    Set { key: String, value: String },
}

impl Args {
    pub fn config_path(&self) -> PathBuf {
        self.config.clone().unwrap_or_else(|| conf::config_path("yoga-prox.conf"))
    }

    pub fn state_path(&self) -> PathBuf {
        self.state.clone().unwrap_or_else(|| conf::state_path("yoga-prox"))
    }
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

#[derive(Debug, Clone, Copy)]
pub struct Support {
    pub dim: bool,
    pub screen_off: bool,
    pub lock: bool,
}

impl Support {
    pub fn detect(backend: Backend) -> Support {
        let backlight = Command::new("brightnessctl")
            .args(["--list", "-m"])
            .output()
            .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).lines().any(|l| l.split(',').nth(1) == Some("backlight")));
        let (screen_off, lock) = match backend {
            Backend::Kde => ("kscreen-doctor", "busctl"),
            _ => ("niri", "qs"),
        };
        Support { dim: backlight, screen_off: on_path(screen_off), lock: on_path(lock) }
    }
}

fn on_path(program: &str) -> bool {
    env::var_os("PATH").is_some_and(|path| env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Away {
    dimmed: bool,
    screen_off: bool,
    locked: bool,
}

impl Away {
    fn any(self) -> bool {
        self.dimmed || self.screen_off || self.locked
    }

    fn wake(&mut self, backend: Backend) {
        if self.dimmed {
            restore_backlights().ok();
        }
        if self.screen_off {
            debug!("Turning screen back on");
            turn_on_screen(backend);
        }
        *self = Away::default();
    }

    fn advance(&mut self, away_for: u64, config: &Config, support: Support, backend: Backend) {
        if config.dim && support.dim && away_for >= config.dim_after && !self.dimmed {
            debug!("Dimming backlights after {}s away", away_for);
            dim_backlights().ok();
            self.dimmed = true;
        }
        if config.screen_off && support.screen_off && away_for >= config.screen_off_after && !self.screen_off {
            debug!("Turning off screen (away {}s)", away_for);
            turn_off_screen(backend);
            self.screen_off = true;
        }
        if config.lock && support.lock && away_for >= config.lock_after && !self.locked {
            debug!("Locking screen (away {}s)", away_for);
            lock_screen(backend);
            self.locked = true;
        }
    }
}

fn split_modes(modes: &str) -> Vec<String> {
    modes.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

/// Main polling loop (ports main_loop).
pub fn run_loop(args: Args) {
    env_logger::builder().filter_level(match args.log_level.as_str() {
        "DEBUG" => LevelFilter::Debug,
        "INFO" => LevelFilter::Info,
        _ => LevelFilter::Off,
    }).init();

    let config_path = args.config_path();
    let state_path = args.state_path();
    let mut defaults = Config::default();
    if let Some(modes) = &args.allowed_modes {
        defaults.allowed_modes = split_modes(modes);
    }
    if let Some(modes) = &args.blacklist_modes {
        defaults.blocked_modes = split_modes(modes);
    }
    let load = || {
        let (config, warnings) = defaults.clone().apply(&fs::read_to_string(&config_path).unwrap_or_default());
        for warning in warnings {
            warn!("{}: {}", config_path.display(), warning);
        }
        config
    };
    let mut config = load();
    let mut config_mtime = conf::mtime(&config_path);

    let sensor = ProxSensor::detect().expect("No proximity sensor found");
    let backend = if args.backend == Backend::Auto { Backend::detect() } else { args.backend };
    let support = Support::detect(backend);
    info!("Backend: {:?}, {:?}", backend, support);

    let idle_since: Arc<Mutex<Option<Instant>>> = Arc::default();
    let idle_since_listener = idle_since.clone();
    start_idle_listener(IDLE_NOTIFY, move |is_idled| {
        *idle_since_listener.lock().unwrap() = is_idled.then(Instant::now);
    });

    let mut last_near_time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();
    let mut away = Away::default();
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
    let mut last_state = String::new();
    let mut connected = MonitorSet::default();
    let mut monitors_checked: Option<Instant> = None;

    loop {
        if conf::mtime(&config_path) != config_mtime {
            config_mtime = conf::mtime(&config_path);
            config = load();
            info!("Reloaded {}", config_path.display());
        }

        let hinge = posture.hinge_angle();
        let mode = hinge.and_then(|angle| posture.update_with_hinge(angle)).map(str::to_string);
        // Checked in every mode, so returning to an allowed one counts too.
        if let Some(change) = activity.check(hinge, dock.read(), mode.as_deref()) {
            info!("Activity: {}", change);
            last_activity = Some(Instant::now());
        }
        if monitors_checked.is_none_or(|at| at.elapsed() >= MONITOR_POLL) {
            monitors_checked = Some(Instant::now());
            connected = monitors::connected_external();
        }
        let (monitors_allowed, monitors_why) = config.monitors.check(&connected);
        let mode = mode.unwrap_or_else(|| "Unknown".to_string());
        let mode_allowed = is_mode_allowed(&mode, &config.allowed_modes, &config.blocked_modes);
        let idle_delay = Duration::from_secs(config.idle_delay);
        let inactive = idle_since.lock().unwrap().map(|since| since.elapsed() + Duration::from_secs(IDLE_NOTIFY.into()));
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();

        let mut distance = None;
        let mut paused_by = "";
        let status = if !config.enabled {
            away.wake(backend);
            "disabled"
        } else if !monitors_allowed {
            // Plugging in a monitor means someone's there.
            away.wake(backend);
            paused_by = monitors_why;
            "paused"
        } else if !mode_allowed {
            paused_by = "posture";
            // Not woken here: returning to an allowed posture counts as activity and wakes them.
            debug!("Mode '{}' not allowed; skipping", mode);
            "paused"
        } else {
            let (prox0, prox1, scale1, _attention) = sensor.read().unwrap_or((0, 0.0, 1.0, 0));
            let meters = ProxSensor::compute_distance(prox1, scale1);
            distance = Some(meters);

            let near = if away.any() {
                meters <= WAKE_THRESHOLD
            } else if prox0 == 1 {
                true
            } else {
                !(prox0 == 0 && meters >= AWAY_THRESHOLD)
            };
            let active = last_activity.is_some_and(|at| at.elapsed() < idle_delay);
            let idle = inactive.is_some_and(|inactive| inactive >= idle_delay);

            if near || !idle || active {
                last_near_time = now;
                away.wake(backend);
                "watching"
            } else {
                let away_for = now - last_near_time;
                info!("Away for {}s", away_for);
                away.advance(away_for, &config, support, backend);
                "away"
            }
        };

        let state = format!(
            "pid={}\nstatus={}\npaused_by={}\nmode={}\nmode_allowed={}\nmonitors={}\nmonitors_allowed={}\ndistance={}\ninactive={}\naway_for={}\ndimmed_now={}\nscreen_off_now={}\nlocked_now={}\nbackend={:?}\ndim_supported={}\nscreen_off_supported={}\nlock_supported={}\n{}",
            std::process::id(),
            status,
            paused_by,
            mode,
            mode_allowed as u8,
            connected,
            monitors_allowed as u8,
            distance.map_or("unknown".to_string(), |m| format!("{m:.1}")),
            inactive.map_or(0, |d| d.as_secs()),
            if status == "away" { now - last_near_time } else { 0 },
            away.dimmed as u8,
            away.screen_off as u8,
            away.locked as u8,
            backend,
            support.dim as u8,
            support.screen_off as u8,
            support.lock as u8,
            config.describe(),
        );
        if state != last_state {
            if let Err(err) = conf::write_atomic(&state_path, &state) {
                warn!("{}: {}", state_path.display(), err);
            }
            last_state = state;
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