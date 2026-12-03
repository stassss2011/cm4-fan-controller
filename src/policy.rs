use crate::config::Cooling;
use std::time::{Duration, Instant};

pub struct Policy<'a> {
    cooling: &'a Cooling,
    running: bool,
    cool_since: Option<Instant>,
}

impl<'a> Policy<'a> {
    pub fn new(cooling: &'a Cooling) -> Self {
        Self {
            cooling,
            running: false,
            cool_since: None,
        }
    }

    pub fn duty(&mut self, temperature: Option<f64>, now: Instant) -> u8 {
        let Some(temperature) = temperature else {
            self.cool_since = None;
            self.running = true;
            return u8::MAX;
        };
        let c = self.cooling;
        if temperature < c.off_c {
            let since = self.cool_since.get_or_insert(now);
            if now.duration_since(*since) >= Duration::from_secs(c.cooldown_s) {
                self.running = false;
            }
        } else {
            self.cool_since = None;
        }
        if temperature >= c.on_c {
            self.running = true;
        }
        if !self.running {
            return 0;
        }
        let fraction = ((temperature - c.on_c) / (c.full_c - c.on_c)).clamp(0.0, 1.0);
        let duty = f64::from(c.min_pwm) + fraction.powf(1.5) * f64::from(u8::MAX - c.min_pwm);
        duty.round() as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hot_or_missing_temperature_immediately_requests_full_speed() {
        let config = Cooling::default();
        let mut policy = Policy::new(&config);
        let now = Instant::now();
        assert_eq!(policy.duty(Some(76.0), now), 255);
        assert_eq!(policy.duty(Some(50.0), now), 100);
        assert_eq!(policy.duty(None, now), 255);
    }

    #[test]
    fn a_warm_sample_resets_cooldown() {
        let config = Cooling::default();
        let mut policy = Policy::new(&config);
        let start = Instant::now();
        let elapsed = |s| start + Duration::from_secs(s);
        assert_eq!(policy.duty(Some(55.0), elapsed(0)), 100);
        assert_eq!(policy.duty(Some(44.0), elapsed(1)), 100);
        assert_eq!(policy.duty(Some(45.0), elapsed(25)), 100);
        assert_eq!(policy.duty(Some(44.0), elapsed(31)), 100);
        assert_eq!(policy.duty(Some(44.0), elapsed(61)), 0);
        assert_eq!(policy.duty(Some(50.0), elapsed(65)), 0);
        assert_eq!(policy.duty(Some(55.0), elapsed(70)), 100);
    }

    #[test]
    fn preserves_curve_and_off_state() {
        let config = Cooling::default();
        let mut policy = Policy::new(&config);
        let now = Instant::now();
        assert_eq!(policy.duty(Some(50.0), now), 0);
        assert_eq!(policy.duty(Some(55.0), now), 100);
        assert_eq!(policy.duty(Some(65.0), now), 155);
        assert_eq!(policy.duty(Some(75.0), now), 255);
    }
}
