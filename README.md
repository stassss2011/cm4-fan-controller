# CM4 fan controller

A Linux service for carrier boards with a Microchip EMC2301. It controls PWM
using CPU temperature and, when configured, the NVMe composite temperature.
The default hardware profile is for Waveshare CM4 carrier boards with the
controller at `0x2f` on `/dev/i2c-10`. The tachometer assumes the documented
two-pole fan configuration.

## Install on Raspberry Pi OS

Download the ARM64 Debian package from [Releases](https://github.com/stassss2011/cm4-fan-controller/releases)
and verify it against the release's `SHA256SUMS`. Enable `dtparam=i2c_vc=on`
under the applicable section of `/boot/firmware/config.txt` and reboot when
changing that setting. The device node must be accessible to group `i2c`.
Give the chip one controller. The `i2c-fan` overlay and any existing Python
fan service need to be disabled for the new service to own it.

```sh
sudo apt install ./cm4-fan-controller_0.1.0-1_arm64.deb
sudo install -d /etc/cm4-fan-controller
sudo install -m 0644 /usr/share/doc/cm4-fan-controller/examples/config.toml /etc/cm4-fan-controller/config.toml
sudo cm4-fan-controller check-config
sudo cm4-fan-controller probe
sudo systemctl enable --now cm4-fan-controller.service
journalctl -u cm4-fan-controller.service -n 25
```

The package installs the service and its dedicated account. The enable step
is explicit so the board can be configured first. Keep the configured file
in `/etc/cm4-fan-controller/` for upgrades. See the [Ansible role](https://github.com/stassss2011/homelab/tree/main/1_rpi_setup/ansible)
for a version-pinned install and handover from the old service.

## Cooling behavior

The provided profile requires a CPU sensor and an NVMe composite sensor. The
warmer of the CPU and the NVMe plus 5 °C controls the fan. Remove the `[nvme]`
section for a CPU-only board. Specify `controller = "nvme0"` when several
NVMe controllers are present.

The controller starts at full duty until the first sample. A required sensor
failure or a sample at or above 75 °C requests full duty. The fan starts at
55 °C and ramps from `100/255` to full duty. It turns off after 30 uninterrupted
seconds below 45 °C. These values are configurable. Verify the minimum running
duty with your fan.

`probe` prints the chip's PWM and tachometer while the daemon is stopped.
`test-pwm DUTY SECONDS` is a bounded test for a cool board with the daemon
stopped. The test and daemon leave the fan at full duty when stopped cleanly.
An independent hardware watchdog is opt-in. It requires polling at least
once per second and forces full duty after four seconds without access.
Validate the timeout and recovery on your board before using it unattended.

Development checks are `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
and `cargo test --locked` on Linux. Tests cover simulated I²C without requiring
fan hardware.

Hardware references [SMSC EMC2301](https://www.mouser.com/datasheet/2/268/2301-1519081.pdf)
and [Waveshare CM4 RTC/FAN](https://www.waveshare.com/wiki/CM4_RTC_FAN).
