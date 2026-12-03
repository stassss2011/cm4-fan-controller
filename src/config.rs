use serde::Deserialize;
use std::{fs, io, path::Path};

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub bus: u32,
    pub address: u16,
    pub poll_ms: u64,
    pub nvme: Option<Nvme>,
    pub cooling: Cooling,
    pub hardware_watchdog: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bus: 10,
            address: 0x2f,
            poll_ms: 5000,
            nvme: None,
            cooling: Cooling::default(),
            hardware_watchdog: false,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Nvme {
    pub controller: Option<String>,
    pub offset_c: f64,
    pub required: bool,
}

impl Default for Nvme {
    fn default() -> Self {
        Self {
            controller: None,
            offset_c: 5.0,
            required: true,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cooling {
    pub off_c: f64,
    pub on_c: f64,
    pub full_c: f64,
    pub min_pwm: u8,
    pub cooldown_s: u64,
}

impl Default for Cooling {
    fn default() -> Self {
        Self {
            off_c: 45.0,
            on_c: 55.0,
            full_c: 75.0,
            min_pwm: 100,
            cooldown_s: 30,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> io::Result<Self> {
        let contents = fs::read_to_string(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let config: Self = toml::from_str(&contents).map_err(io::Error::other)?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> io::Result<()> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidInput, message);
        if !(0x08..=0x77).contains(&self.address) {
            return Err(invalid("address must be an unreserved 7-bit I2C address"));
        }
        if !(250..=10_000).contains(&self.poll_ms) {
            return Err(invalid("poll_ms must be between 250 and 10000"));
        }
        if self.hardware_watchdog && self.poll_ms > 1000 {
            return Err(invalid(
                "hardware_watchdog requires poll_ms of at most 1000",
            ));
        }
        let c = &self.cooling;
        if !(0.0..c.on_c).contains(&c.off_c)
            || !(c.off_c..c.full_c).contains(&c.on_c)
            || c.full_c > 85.0
            || c.min_pwm == 0
            || c.cooldown_s > 3600
        {
            return Err(invalid(
                "cooling requires 0 <= off_c < on_c < full_c <= 85, positive min_pwm, and cooldown_s <= 3600",
            ));
        }
        if let Some(nvme) = &self.nvme {
            if !(-30.0..=30.0).contains(&nvme.offset_c) {
                return Err(invalid("nvme.offset_c must be between -30 and 30"));
            }
            if let Some(controller) = &nvme.controller
                && !controller.strip_prefix("nvme").is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
                })
            {
                return Err(invalid("nvme.controller must be a name such as nvme0"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_package_example_is_valid() {
        let config: Config = toml::from_str(include_str!("../packaging/config.toml")).unwrap();
        config.validate().unwrap();
    }

    #[test]
    fn watchdog_requires_a_short_poll_interval() {
        let mut config = Config {
            hardware_watchdog: true,
            ..Config::default()
        };
        assert!(config.validate().is_err());
        config.poll_ms = 1000;
        config.validate().unwrap();
    }

    #[test]
    fn rejects_identical_thresholds() {
        let mut config = Config::default();
        config.cooling.on_c = config.cooling.off_c;
        assert!(config.validate().is_err());
    }
}
