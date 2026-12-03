use crate::{
    config::Config,
    fan::{Fan, Tach},
    policy::Policy,
    sensors,
};
use i2cdev::linux::LinuxI2CDevice;
use signal_hook::{
    consts::signal::{SIGINT, SIGTERM},
    flag,
};
use std::{
    env,
    fs::{File, OpenOptions},
    io,
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixDatagram},
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const LOCK_PATH: &str = "/run/cm4-fan-controller/device.lock";
const CONFIG_PATH: &str = "/etc/cm4-fan-controller/config.toml";
const USAGE: &str =
    "cm4-fan-controller [--config FILE] run|check-config|check-device|probe|test-pwm DUTY SECONDS";
type Hardware = Fan<LinuxI2CDevice>;

pub fn main() -> io::Result<()> {
    let mut args = env::args().skip(1).peekable();
    if matches!(args.peek().map(String::as_str), Some("--help" | "-h")) {
        println!("{USAGE}");
        return Ok(());
    }
    if args.peek().is_some_and(|arg| arg == "--version") {
        println!("cm4-fan-controller {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let path = if args.peek().is_some_and(|arg| arg == "--config") {
        args.next();
        args.next().ok_or_else(usage_error)?.into()
    } else {
        PathBuf::from(CONFIG_PATH)
    };
    let command = args.next().ok_or_else(usage_error)?;
    let config = Config::load(&path)?;
    match (command.as_str(), args.collect::<Vec<_>>().as_slice()) {
        ("check-config", []) => println!("valid configuration: {}", path.display()),
        ("check-device", []) => {
            let _lock = claim_device(Path::new(LOCK_PATH))?;
            open_fan(&config)?;
        }
        ("probe", []) => {
            let _lock = claim_device(Path::new(LOCK_PATH))?;
            let mut fan = open_fan(&config)?;
            println!(
                "EMC2301 on /dev/i2c-{} at {:#04x}: PWM {}, tach {:?}",
                config.bus,
                config.address,
                fan.duty()?,
                fan.tach()?
            );
            let t = sensors::read(config.nvme.as_ref())?;
            println!(
                "CPU {:.1} °C, NVMe {:?}, effective {:.1} °C",
                t.cpu, t.nvme, t.effective
            );
        }
        ("run", []) => control(&config, None)?,
        ("test-pwm", [duty, seconds]) => {
            let duty = duty.parse::<u8>().map_err(|_| usage_error())?;
            let seconds = seconds.parse::<u64>().map_err(|_| usage_error())?;
            if !(1..=15).contains(&seconds) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "test duration must be 1–15 seconds",
                ));
            }
            control(&config, Some((duty, Duration::from_secs(seconds))))?;
        }
        _ => return Err(usage_error()),
    }
    Ok(())
}

fn usage_error() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, USAGE)
}

fn claim_device(path: &Path) -> io::Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    lock.try_lock().map_err(|error| {
        let error = io::Error::from(error);
        io::Error::new(
            error.kind(),
            format!("cannot acquire {}: {error}", path.display()),
        )
    })?;
    Ok(lock)
}

fn open_fan(config: &Config) -> io::Result<Hardware> {
    let device = format!("/dev/i2c-{}", config.bus);
    let bus = LinuxI2CDevice::new(&device, config.address).map_err(|error| {
        io::Error::other(format!("{device} at {:#04x}: {error}", config.address))
    })?;
    Fan::identify(bus)
}

fn control(config: &Config, manual: Option<(u8, Duration)>) -> io::Result<()> {
    let _lock = claim_device(Path::new(LOCK_PATH))?;
    let stop = Arc::new(AtomicBool::new(false));
    flag::register(SIGINT, Arc::clone(&stop))?;
    flag::register(SIGTERM, Arc::clone(&stop))?;
    let mut fan = open_fan(config)?;
    retry("initialize fan at full duty", || {
        fan.prepare(config.hardware_watchdog)
    })?;
    println!(
        "EMC2301 ready on /dev/i2c-{} at {:#04x}, startup PWM 255",
        config.bus, config.address
    );
    let result = if let Some((duty, duration)) = manual {
        test_pwm(config, &mut fan, &stop, duty, duration)
    } else {
        run(config, &mut fan, &stop)
    };
    let cleanup = retry("leave fan at full duty", || fan.leave_at_full_speed());
    if let Err(error) = &cleanup {
        eprintln!("cannot confirm full duty on exit: {error}");
    }
    result.and(cleanup)
}

fn run(config: &Config, fan: &mut Hardware, stop: &AtomicBool) -> io::Result<()> {
    let mut policy = Policy::new(&config.cooling);
    let mut sensor_failure = false;
    let mut stalled = false;
    let mut ready = false;
    let period = Duration::from_millis(config.poll_ms);
    while !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        let (watchdog_expired, stall) = retry("read EMC2301 status", || fan.status())?;
        if watchdog_expired && config.hardware_watchdog {
            eprintln!("hardware watchdog expired, restoring full duty and rearming");
            retry("rearm watchdog", || fan.prepare(true))?;
        }
        let temperatures = match sensors::read(config.nvme.as_ref()) {
            Ok(value) => {
                if std::mem::take(&mut sensor_failure) {
                    println!("required temperature readings recovered");
                }
                Some(value)
            }
            Err(error) => {
                if !sensor_failure {
                    eprintln!("required sensor unavailable, requesting full duty: {error}");
                }
                sensor_failure = true;
                None
            }
        };
        let duty = policy.duty(temperatures.as_ref().map(|value| value.effective), start);
        if retry("write PWM", || fan.set_duty(duty))? {
            if let Some(t) = temperatures {
                println!(
                    "applied PWM {duty}/255, CPU {:.1} °C, NVMe {:?}, effective {:.1} °C",
                    t.cpu, t.nvme, t.effective
                );
            } else {
                println!("applied fallback PWM {duty}/255");
            }
        }
        // A stopped fan also sets the stall bit; only report it while cooling is requested.
        if duty != 0 && stall && matches!(fan.tach()?, Tach::Missing | Tach::Invalid) {
            if !stalled {
                eprintln!("fan tachometer reports no rotation while cooling is requested");
            }
            stalled = true;
        } else {
            stalled = false;
        }
        if !ready {
            notify_ready()?;
            ready = true;
        }
        wait_until(start + period, stop);
    }
    Ok(())
}

fn notify_ready() -> io::Result<()> {
    let Some(socket) = env::var_os("NOTIFY_SOCKET") else {
        return Ok(());
    };
    let address = match socket.as_encoded_bytes().strip_prefix(b"@") {
        Some(name) => SocketAddr::from_abstract_name(name)?,
        None => SocketAddr::from_pathname(socket)?,
    };
    UnixDatagram::unbound()?.send_to_addr(b"READY=1", &address)?;
    Ok(())
}

fn test_pwm(
    config: &Config,
    fan: &mut Hardware,
    stop: &AtomicBool,
    duty: u8,
    duration: Duration,
) -> io::Result<()> {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
        let reading = sensors::read(config.nvme.as_ref())?;
        if reading.effective >= config.cooling.on_c {
            return Err(io::Error::other(format!(
                "manual test requires effective temperature below {} °C",
                config.cooling.on_c
            )));
        }
        retry("apply manual PWM", || fan.set_duty(duty))?;
        let sample = retry("read manual tachometer", || fan.tach())?;
        println!(
            "PWM {duty}/255, effective {:.1} °C, tach {sample:?}",
            reading.effective
        );
        wait_until(deadline.min(Instant::now() + Duration::from_secs(1)), stop);
    }
    Ok(())
}

fn wait_until(deadline: Instant, stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(Duration::from_millis(100)));
    }
}

fn retry<T>(operation: &str, mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..2 {
        if let Ok(value) = attempt() {
            return Ok(value);
        }
        thread::sleep(Duration::from_millis(100));
    }
    attempt().map_err(|error| io::Error::new(error.kind(), format!("{operation}: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_writer_cannot_acquire_the_same_lock() {
        let path = env::temp_dir().join(format!("cm4-fan-lock-test-{}", std::process::id()));
        let first = claim_device(&path).unwrap();
        assert_eq!(
            claim_device(&path).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(first);
        let _next = claim_device(&path).unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
