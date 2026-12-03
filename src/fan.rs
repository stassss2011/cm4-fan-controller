use std::io;

const CHIP_CONFIG: u8 = 0x20;
const FAN_STATUS: u8 = 0x24;
const FAN_SETTING: u8 = 0x30;
const FAN_CONFIG_1: u8 = 0x32;
const FAN_CONFIG_2: u8 = 0x33;
const TACH_HIGH: u8 = 0x3e;
const TACH_LOW: u8 = 0x3f;
const PRODUCT_ID: u8 = 0xfd;
const MANUFACTURER_ID: u8 = 0xfe;
const WATCHDOG_ENABLE: u8 = 0x20;
const WATCHDOG_EXPIRED: u8 = 0x80;
const FAN_STALL: u8 = 0x01;

pub trait RegisterIo {
    fn read(&mut self, register: u8) -> io::Result<u8>;
    fn write(&mut self, register: u8, value: u8) -> io::Result<()>;
}

#[cfg(target_os = "linux")]
impl RegisterIo for i2cdev::linux::LinuxI2CDevice {
    fn read(&mut self, register: u8) -> io::Result<u8> {
        use i2cdev::core::I2CDevice;
        self.smbus_read_byte_data(register).map_err(io::Error::from)
    }

    fn write(&mut self, register: u8, value: u8) -> io::Result<()> {
        use i2cdev::core::I2CDevice;
        self.smbus_write_byte_data(register, value)
            .map_err(io::Error::from)
    }
}

pub struct Fan<T> {
    bus: T,
    last_duty: Option<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Tach {
    Rpm(u32),
    Missing,
    Invalid,
}

impl<T: RegisterIo> Fan<T> {
    pub fn identify(mut bus: T) -> io::Result<Self> {
        let product = bus.read(PRODUCT_ID)?;
        let manufacturer = bus.read(MANUFACTURER_ID)?;
        if (product, manufacturer) != (0x37, 0x5d) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "expected EMC2301, read product {product:#04x} and manufacturer {manufacturer:#04x}"
                ),
            ));
        }
        Ok(Self {
            bus,
            last_duty: None,
        })
    }

    pub fn prepare(&mut self, watchdog: bool) -> io::Result<()> {
        self.update_register(CHIP_CONFIG, WATCHDOG_ENABLE, 0)?;
        self.update_register(FAN_CONFIG_2, 0x40, 0)?; // Disable hardware ramp delays in direct mode.
        // Direct setting, range multiplier 1, five edges for the CM4's two-pole fan.
        self.update_register(FAN_CONFIG_1, 0xf8, 0x08)?;
        self.last_duty = None;
        self.set_duty(u8::MAX)?;
        if watchdog {
            self.update_register(CHIP_CONFIG, WATCHDOG_ENABLE, WATCHDOG_ENABLE)?;
        }
        Ok(())
    }

    pub fn set_duty(&mut self, duty: u8) -> io::Result<bool> {
        if self.last_duty == Some(duty) {
            return Ok(false);
        }
        self.last_duty = None;
        self.bus.write(FAN_SETTING, duty)?;
        self.last_duty = Some(duty);
        Ok(true)
    }

    pub fn duty(&mut self) -> io::Result<u8> {
        self.bus.read(FAN_SETTING)
    }

    pub fn tach(&mut self) -> io::Result<Tach> {
        let config = self.bus.read(FAN_CONFIG_1)?;
        let high = self.bus.read(TACH_HIGH)?;
        let low = self.bus.read(TACH_LOW)?;
        let count = u32::from(u16::from_be_bytes([high, low]) >> 3);
        Ok(match count {
            0 => Tach::Invalid,
            0x1fff => Tach::Missing,
            count => {
                let edges_minus_one = 2 + 2 * u32::from((config >> 3) & 3);
                let multiplier = 1 << ((config >> 5) & 3);
                Tach::Rpm(32_768 * 60 * edges_minus_one * multiplier / (2 * count))
            }
        })
    }

    pub fn status(&mut self) -> io::Result<(bool, bool)> {
        let status = self.bus.read(FAN_STATUS)?;
        Ok((status & WATCHDOG_EXPIRED != 0, status & FAN_STALL != 0))
    }

    pub fn leave_at_full_speed(&mut self) -> io::Result<()> {
        self.last_duty = None;
        self.set_duty(u8::MAX)?;
        self.update_register(CHIP_CONFIG, WATCHDOG_ENABLE, 0)
    }

    fn update_register(&mut self, register: u8, mask: u8, value: u8) -> io::Result<()> {
        let current = self.bus.read(register)?;
        let updated = (current & !mask) | value;
        if current != updated {
            self.bus.write(register, updated)?;
            if self.bus.read(register)? != updated {
                return Err(io::Error::other(format!(
                    "register {register:#04x} did not retain the requested value"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        registers: [u8; 256],
        writes: Vec<(u8, u8)>,
        fail_next: bool,
    }

    impl Fake {
        fn new() -> Self {
            let mut registers = [0; 256];
            registers[PRODUCT_ID as usize] = 0x37;
            registers[MANUFACTURER_ID as usize] = 0x5d;
            Self {
                registers,
                writes: vec![],
                fail_next: false,
            }
        }
    }

    impl RegisterIo for Fake {
        fn read(&mut self, register: u8) -> io::Result<u8> {
            Ok(self.registers[register as usize])
        }
        fn write(&mut self, register: u8, value: u8) -> io::Result<()> {
            if std::mem::take(&mut self.fail_next) {
                return Err(io::Error::other("simulated write failure"));
            }
            self.registers[register as usize] = value;
            self.writes.push((register, value));
            Ok(())
        }
    }

    #[test]
    fn wrong_chip_is_rejected() {
        let mut bus = Fake::new();
        bus.registers[PRODUCT_ID as usize] = 0x36;
        assert!(Fan::identify(bus).is_err());
    }

    #[test]
    fn failed_write_is_retried_and_successful_duty_is_deduplicated() {
        let mut fan = Fan::identify(Fake::new()).unwrap();
        fan.bus.fail_next = true;
        assert!(fan.set_duty(123).is_err());
        assert!(fan.set_duty(123).unwrap());
        assert!(!fan.set_duty(123).unwrap());
        assert_eq!(fan.bus.writes, [(FAN_SETTING, 123)]);
    }

    #[test]
    fn zero_saturated_and_valid_tach_values() {
        let mut fan = Fan::identify(Fake::new()).unwrap();
        assert_eq!(fan.tach().unwrap(), Tach::Invalid);
        fan.bus.registers[TACH_HIGH as usize] = 0xff;
        fan.bus.registers[TACH_LOW as usize] = 0xf8;
        assert_eq!(fan.tach().unwrap(), Tach::Missing);
        fan.bus.registers[TACH_HIGH as usize] = 0x16;
        fan.bus.registers[TACH_LOW as usize] = 0xa0;
        assert_eq!(fan.tach().unwrap(), Tach::Rpm(2715));
        fan.prepare(true).unwrap();
        assert_eq!(fan.tach().unwrap(), Tach::Rpm(5431));
        assert_eq!(fan.duty().unwrap(), 255);
        assert_ne!(fan.bus.registers[CHIP_CONFIG as usize] & WATCHDOG_ENABLE, 0);
        fan.leave_at_full_speed().unwrap();
        assert_eq!(fan.bus.registers[CHIP_CONFIG as usize] & WATCHDOG_ENABLE, 0);
    }
}
