//! Power source detection (mains or battery), so heavy background work can
//! go easy on a laptop that is running on battery. Nothing here needs
//! elevated rights; where the platform offers no simple answer the result is
//! `Unknown` and callers behave as if on mains power.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Mains,
    Battery,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PowerState {
    pub source: Source,
    /// Battery charge, when known.
    pub percent: Option<u8>,
    /// The operating system's own low power / battery saver mode is on.
    pub low_power_mode: bool,
}

impl PowerState {
    pub const UNKNOWN: Self = Self { source: Source::Unknown, percent: None, low_power_mode: false };

    /// True when background work should be gentle.
    pub fn conserve(&self) -> bool {
        self.source == Source::Battery || self.low_power_mode
    }
}

/// Parse `pmset -g ps` output (macOS).
pub fn parse_pmset_ps(out: &str) -> PowerState {
    let source = if out.contains("'Battery Power'") {
        Source::Battery
    } else if out.contains("'AC Power'") || out.contains("'UPS Power'") {
        Source::Mains
    } else {
        Source::Unknown
    };
    let percent = out
        .split_whitespace()
        .find_map(|w| w.strip_suffix("%;").or_else(|| w.strip_suffix('%')).and_then(|n| n.parse::<u8>().ok()))
        .filter(|p| *p <= 100);
    PowerState { source, percent, low_power_mode: false }
}

/// Whether `pmset -g` reports low power mode on.
pub fn parse_pmset_lowpower(out: &str) -> bool {
    out.lines().any(|l| {
        let mut w = l.split_whitespace();
        w.next() == Some("lowpowermode") && w.next() == Some("1")
    })
}

/// Read Linux `/sys/class/power_supply` rooted at `root`.
pub fn read_sysfs(root: &Path) -> PowerState {
    let Ok(rd) = std::fs::read_dir(root) else { return PowerState::UNKNOWN };
    let (mut mains_online, mut mains_seen, mut battery) = (false, false, None::<(String, Option<u8>)>);
    for e in rd.flatten() {
        let p = e.path();
        let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default();
        match kind.trim() {
            "Mains" | "USB" => {
                mains_seen = true;
                mains_online |= std::fs::read_to_string(p.join("online")).is_ok_and(|s| s.trim() == "1");
            }
            "Battery" => {
                let status = std::fs::read_to_string(p.join("status")).unwrap_or_default().trim().to_string();
                let cap = std::fs::read_to_string(p.join("capacity")).ok().and_then(|s| s.trim().parse::<u8>().ok());
                battery = Some((status, cap));
            }
            _ => {}
        }
    }
    let Some((status, percent)) = battery else {
        // No battery: a desktop machine.
        return PowerState { source: if mains_seen { Source::Mains } else { Source::Unknown }, percent: None, low_power_mode: false };
    };
    let source = match status.as_str() {
        "Discharging" => Source::Battery,
        "Charging" | "Full" => Source::Mains,
        _ if mains_seen => if mains_online { Source::Mains } else { Source::Battery },
        _ => Source::Unknown,
    };
    PowerState { source, percent, low_power_mode: false }
}

/// The current power state of this machine.
pub fn detect_power() -> PowerState {
    #[cfg(target_os = "macos")]
    {
        let run = |args: &[&str]| {
            std::process::Command::new("/usr/bin/pmset")
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        };
        let mut p = run(&["-g", "ps"]).map_or(PowerState::UNKNOWN, |o| parse_pmset_ps(&o));
        p.low_power_mode = run(&["-g"]).is_some_and(|o| parse_pmset_lowpower(&o));
        p
    }
    #[cfg(target_os = "linux")]
    {
        read_sysfs(Path::new("/sys/class/power_supply"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        PowerState::UNKNOWN
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pmset_battery_and_mains() {
        let b = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=22347875)\t88%; discharging; 8:37 remaining present: true\n";
        let s = parse_pmset_ps(b);
        assert_eq!((s.source, s.percent), (Source::Battery, Some(88)));
        assert!(s.conserve());
        let a = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t100%; charged; 0:00 remaining present: true\n";
        let s = parse_pmset_ps(a);
        assert_eq!((s.source, s.percent), (Source::Mains, Some(100)));
        assert!(!s.conserve());
        assert_eq!(parse_pmset_ps("garbage").source, Source::Unknown);
        assert!(!PowerState::UNKNOWN.conserve());
    }

    #[test]
    fn low_power_mode_counts_even_on_mains() {
        assert!(parse_pmset_lowpower("System-wide power settings:\n lowpowermode         1\n sleep 1\n"));
        assert!(!parse_pmset_lowpower(" lowpowermode         0\n"));
        let mut s = parse_pmset_ps("Now drawing from 'AC Power'\n");
        s.low_power_mode = true;
        assert!(s.conserve());
    }

    #[test]
    fn linux_sysfs_layouts() {
        let d = tempfile::tempdir().unwrap();
        let w = |dir: &str, f: &str, v: &str| {
            std::fs::create_dir_all(d.path().join(dir)).unwrap();
            std::fs::write(d.path().join(dir).join(f), v).unwrap();
        };
        w("BAT0", "type", "Battery\n");
        w("BAT0", "status", "Discharging\n");
        w("BAT0", "capacity", "42\n");
        w("AC", "type", "Mains\n");
        w("AC", "online", "0\n");
        assert_eq!((read_sysfs(d.path()).source, read_sysfs(d.path()).percent), (Source::Battery, Some(42)));
        w("BAT0", "status", "Charging\n");
        assert_eq!(read_sysfs(d.path()).source, Source::Mains);
        assert_eq!(read_sysfs(Path::new("/nonexistent/nowhere")).source, Source::Unknown);
    }

    #[test]
    fn detect_never_panics() {
        let _ = detect_power();
    }
}
