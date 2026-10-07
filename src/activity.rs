//! Yoga hardware changes that count as user activity, the way input does for the compositor's
//! idle timer: moving the hinge, moving the keyboard on or off the dock, or changing posture.

use yoga_book_modes::dock::DockPosition;

/// Which changes count, and how far the hinge has to move.
#[derive(Debug, Clone, Copy)]
pub struct ActivityConfig {
    /// Degrees the hinge has to move from where it last registered activity; `None` ignores it.
    pub hinge_threshold: Option<f64>,
    pub dock: bool,
    pub mode: bool,
}

/// Compares each reading with the previous ones. The first reading of each only sets the
/// baseline, so starting up isn't activity.
pub struct Activity {
    config: ActivityConfig,
    /// Hinge angle when the hinge last registered activity, so slow movements add up.
    hinge: Option<f64>,
    dock: Option<DockPosition>,
    mode: Option<String>,
}

impl Activity {
    pub fn new(config: ActivityConfig) -> Self {
        Self {
            config,
            hinge: None,
            dock: None,
            mode: None,
        }
    }

    /// Takes the latest readings (`None` where unavailable) and describes what changed, if
    /// anything that counts as activity did.
    pub fn check(&mut self, hinge: Option<f64>, dock: Option<DockPosition>, mode: Option<&str>) -> Option<String> {
        let mut changes = Vec::new();

        if let Some(angle) = hinge {
            match self.hinge {
                None => self.hinge = Some(angle),
                Some(prev) => {
                    if let Some(threshold) = self.config.hinge_threshold
                        && (angle - prev).abs() >= threshold
                    {
                        changes.push(format!("hinge {prev:.0}° -> {angle:.0}°"));
                        self.hinge = Some(angle);
                    }
                }
            }
        }

        if let Some(position) = dock {
            if self.dock.is_some_and(|prev| prev != position) && self.config.dock {
                changes.push(format!("keyboard {}", position.as_str()));
            }
            self.dock = Some(position);
        }

        if let Some(mode) = mode {
            if self.mode.as_deref().is_some_and(|prev| prev != mode) && self.config.mode {
                changes.push(format!("mode {mode}"));
            }
            self.mode = Some(mode.to_string());
        }

        (!changes.is_empty()).then(|| changes.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: ActivityConfig = ActivityConfig {
        hinge_threshold: Some(10.0),
        dock: true,
        mode: true,
    };

    #[test]
    fn first_readings_are_not_activity() {
        let mut activity = Activity::new(ALL);
        assert_eq!(activity.check(Some(120.0), Some(DockPosition::Top), Some("Laptop")), None);
        assert_eq!(activity.check(Some(120.0), Some(DockPosition::Top), Some("Laptop")), None);
    }

    #[test]
    fn hinge_movement_adds_up() {
        let mut activity = Activity::new(ALL);
        activity.check(Some(120.0), None, None);
        assert_eq!(activity.check(Some(126.0), None, None), None);
        assert!(activity.check(Some(131.0), None, None).is_some());
        // The baseline moved with it.
        assert_eq!(activity.check(Some(135.0), None, None), None);
    }

    #[test]
    fn dock_and_mode_changes() {
        let mut activity = Activity::new(ALL);
        activity.check(None, Some(DockPosition::Top), Some("Laptop"));
        assert_eq!(activity.check(None, Some(DockPosition::Detached), None).as_deref(), Some("keyboard detached"));
        assert_eq!(activity.check(None, None, Some("Tent")).as_deref(), Some("mode Tent"));
        // A missing reading isn't a change.
        assert_eq!(activity.check(None, None, None), None);
        assert_eq!(activity.check(None, Some(DockPosition::Detached), Some("Tent")), None);
    }

    #[test]
    fn disabled_sources_are_ignored() {
        let mut activity = Activity::new(ActivityConfig {
            hinge_threshold: None,
            dock: false,
            mode: false,
        });
        activity.check(Some(120.0), Some(DockPosition::Top), Some("Laptop"));
        assert_eq!(activity.check(Some(10.0), Some(DockPosition::Bottom), Some("Tent")), None);
    }
}
