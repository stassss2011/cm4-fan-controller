use crate::config::Nvme;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub struct Temperatures {
    pub cpu: f64,
    pub nvme: Option<f64>,
    pub effective: f64,
}

pub fn read(nvme: Option<&Nvme>) -> io::Result<Temperatures> {
    let cpu = read_cpu(Path::new("/sys/class/thermal"))
        .map_err(|error| io::Error::other(format!("CPU temperature: {error}")))?;
    let nvme = nvme
        .map(|config| {
            read_nvme(Path::new("/sys/class/nvme"), config)
                .map(|temperature| temperature.map(|value| (value, value + config.offset_c)))
                .map_err(|error| io::Error::other(format!("NVMe temperature: {error}")))
        })
        .transpose()?
        .flatten();
    Ok(Temperatures {
        cpu,
        nvme: nvme.map(|(actual, _)| actual),
        effective: nvme.map_or(cpu, |(_, adjusted)| cpu.max(adjusted)),
    })
}

fn read_cpu(root: &Path) -> io::Result<f64> {
    let zone = match_one(root, "CPU thermal zone", |path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("thermal_zone"))
            && fs::read_to_string(path.join("type"))
                .is_ok_and(|value| matches!(value.trim(), "cpu-thermal" | "cpu_thermal"))
    })?;
    read_millidegrees(&zone.join("temp"))
}

fn read_nvme(root: &Path, config: &Nvme) -> io::Result<Option<f64>> {
    let controller = match &config.controller {
        Some(name) => root.join(name),
        None => match match_one(root, "NVMe controller", |path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix("nvme"))
                .is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
                })
        }) {
            Ok(controller) => controller,
            Err(error) if !config.required && error.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        },
    };
    let sensor = match_one(&controller, "NVMe hwmon sensor", |path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("hwmon"))
            && fs::read_to_string(path.join("name")).is_ok_and(|name| name.trim() == "nvme")
    })?;
    read_millidegrees(&sensor.join("temp1_input")).map(Some)
}

fn match_one(
    directory: &Path,
    description: &str,
    matches: impl Fn(&Path) -> bool,
) -> io::Result<PathBuf> {
    let mut found = None;
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if matches(&path) && found.replace(path).is_some() {
            return Err(io::Error::other(format!(
                "multiple matches for {description} in {}",
                directory.display()
            )));
        }
    }
    found.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("no {description} in {}", directory.display()),
        )
    })
}

fn read_millidegrees(path: &Path) -> io::Result<f64> {
    let value = fs::read_to_string(path)?;
    let millidegrees = value
        .trim()
        .parse::<i32>()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if !(-40_000..=125_000).contains(&millidegrees) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("implausible value {millidegrees} in {}", path.display()),
        ));
    }
    Ok(f64::from(millidegrees) / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn nvme_controller_and_hwmon_numbers_are_discovered_again() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("cm4-fan-test-{unique}"));
        let sensor = root.join("nvme4/hwmon17");
        fs::create_dir_all(&sensor).unwrap();
        fs::write(sensor.join("name"), "nvme\n").unwrap();
        fs::write(sensor.join("temp1_input"), "42850\n").unwrap();
        let config = Nvme::default();
        assert_eq!(read_nvme(&root, &config).unwrap(), Some(42.85));
        fs::rename(&sensor, root.join("nvme4/hwmon18")).unwrap();
        assert_eq!(read_nvme(&root, &config).unwrap(), Some(42.85));
        fs::remove_dir_all(&root).unwrap();
        assert!(read_nvme(&root, &config).is_err());
        assert_eq!(
            read_nvme(
                &root,
                &Nvme {
                    required: false,
                    ..config
                }
            )
            .unwrap(),
            None
        );
    }
}
