//! Settings from `~/.config/yoga-prox.conf`. The away timer starts after `idle_delay` seconds
//! without input while nobody is near; the `*_after` delays count from there.

use yoga_book_modes::{conf, monitors::MonitorRule};

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub idle_delay: u64,
    pub dim: bool,
    pub dim_after: u64,
    pub screen_off: bool,
    pub screen_off_after: u64,
    pub lock: bool,
    pub lock_after: u64,
    pub allowed_modes: Vec<String>,
    pub blocked_modes: Vec<String>,
    pub monitors: MonitorRule,
}

impl Default for Config {
    fn default() -> Self {
        let list = |modes: &[&str]| modes.iter().map(|m| m.to_string()).collect();
        Self {
            enabled: true,
            idle_delay: 5,
            dim: true,
            dim_after: 5,
            screen_off: true,
            screen_off_after: 10,
            lock: true,
            lock_after: 15,
            allowed_modes: list(&["Laptop:Propped", "Laptop:Clamshell", "Stand", "Book:*", "Tablet:Canvas"]),
            blocked_modes: list(&["Laptop:Closed", "Tent", "Tablet:Flat:*"]),
            monitors: MonitorRule { allow_by_default: true, allowed: Vec::new(), blocked: Vec::new() },
        }
    }
}

impl Config {
    /// Unknown keys and unparsable values are skipped, and settings that conflict are adjusted;
    /// both are reported as warnings.
    pub fn apply(self, text: &str) -> (Self, Vec<String>) {
        let (mut config, mut warnings) = self.apply_unchecked(text);
        if let Err(problem) = config.check() {
            warnings.push(problem);
            config.idle_delay = config.idle_delay.max(1);
            if config.dim && config.screen_off {
                config.screen_off_after = config.screen_off_after.max(config.dim_after);
            }
        }
        (config, warnings)
    }

    fn apply_unchecked(mut self, text: &str) -> (Self, Vec<String>) {
        let (entries, mut warnings) = conf::entries(text);
        for entry in entries {
            let result = match entry.key {
                "enabled" => entry.flag().map(|on| self.enabled = on),
                "idle_delay" => entry.number().map(|secs| self.idle_delay = secs),
                "dim" => entry.flag().map(|on| self.dim = on),
                "dim_after" => entry.number().map(|secs| self.dim_after = secs),
                "screen_off" => entry.flag().map(|on| self.screen_off = on),
                "screen_off_after" => entry.number().map(|secs| self.screen_off_after = secs),
                "lock" => entry.flag().map(|on| self.lock = on),
                "lock_after" => entry.number().map(|secs| self.lock_after = secs),
                "allowed_modes" => {
                    self.allowed_modes = entry.list();
                    Ok(())
                }
                "blocked_modes" => {
                    self.blocked_modes = entry.list();
                    Ok(())
                }
                "run_with_external_monitor" => entry.flag().map(|on| self.monitors.allow_by_default = on),
                "allowed_monitor_sets" => {
                    self.monitors.allowed = MonitorRule::parse_sets(&entry.list());
                    Ok(())
                }
                "blocked_monitor_sets" => {
                    self.monitors.blocked = MonitorRule::parse_sets(&entry.list());
                    Ok(())
                }
                _ => Err(entry.unknown()),
            };
            warnings.extend(result.err());
        }
        (self, warnings)
    }

    pub fn check(&self) -> Result<(), String> {
        if self.idle_delay == 0 {
            return Err("idle_delay must be at least 1 second".into());
        }
        if self.dim && self.screen_off && self.screen_off_after < self.dim_after {
            return Err(format!(
                "the display can't turn off ({}s) before it dims ({}s)",
                self.screen_off_after, self.dim_after
            ));
        }
        Ok(())
    }

    pub fn set(text: &str, key: &str, value: &str) -> Result<String, String> {
        let setting = format!("{key} = {value}");
        if let Some(warning) = Self::default().apply_unchecked(&setting).1.into_iter().next() {
            return Err(warning.trim_start_matches("line 1: ").to_string());
        }
        let changed = conf::set(text, key, value);
        Self::default().apply_unchecked(&changed).0.check()?;
        Ok(changed)
    }

    pub fn describe(&self) -> String {
        format!(
            "enabled={}\nidle_delay={}\ndim={}\ndim_after={}\nscreen_off={}\nscreen_off_after={}\nlock={}\nlock_after={}\nallowed_modes={}\nblocked_modes={}\nrun_with_external_monitor={}\nallowed_monitor_sets={}\nblocked_monitor_sets={}\n",
            self.enabled as u8,
            self.idle_delay,
            self.dim as u8,
            self.dim_after,
            self.screen_off as u8,
            self.screen_off_after,
            self.lock as u8,
            self.lock_after,
            self.allowed_modes.join(","),
            self.blocked_modes.join(","),
            self.monitors.allow_by_default as u8,
            MonitorRule::join_sets(&self.monitors.allowed),
            MonitorRule::join_sets(&self.monitors.blocked),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_old_behavior() {
        let config = Config::default();
        assert_eq!((config.idle_delay, config.dim_after, config.screen_off_after, config.lock_after), (5, 5, 10, 15));
        assert_eq!(config.check(), Ok(()));
    }

    #[test]
    fn set_checks_values_and_order() {
        let text = "dim_after = 5\nscreen_off_after = 10\n";
        assert!(Config::set(text, "screen_off_after", "20").is_ok());
        assert!(Config::set(text, "screen_off_after", "3").unwrap_err().contains("before it dims"));
        assert!(Config::set(text, "dim_after", "soon").is_err());
        assert!(Config::set(text, "idle_delay", "0").is_err());
        assert!(Config::set(text, "bogus", "1").is_err());
        // With dimming off, the display may go off first.
        let undimmed = Config::set(text, "dim", "false").unwrap();
        assert!(Config::set(&undimmed, "screen_off_after", "3").is_ok());
        // But turning dimming back on is refused while that wouldn't fit.
        let early = Config::set(&undimmed, "screen_off_after", "3").unwrap();
        assert!(Config::set(&early, "dim", "true").is_err());
    }

    #[test]
    fn monitor_settings() {
        let (config, warnings) = Config::default()
            .apply("run_with_external_monitor = no\nallowed_monitor_sets = Desk + Side\n");
        assert!(warnings.is_empty());
        assert!(!config.monitors.allow_by_default);
        assert_eq!(config.monitors.allowed.len(), 1);
        assert!(Config::set("", "run_with_external_monitor", "sometimes").is_err());
    }

    #[test]
    fn a_hand_edited_file_is_adjusted() {
        let (config, warnings) = Config::default().apply("dim_after = 30\nscreen_off_after = 10\nfoo = 1\n");
        assert_eq!(warnings.len(), 2);
        assert_eq!(config.screen_off_after, 30);
    }

    #[test]
    fn modes_from_the_command_line_are_overridden_by_the_file() {
        let base = Config { allowed_modes: vec!["Tent".into()], ..Config::default() };
        assert_eq!(base.clone().apply("").0.allowed_modes, ["Tent"]);
        assert_eq!(base.apply("allowed_modes = Stand\n").0.allowed_modes, ["Stand"]);
    }
}
