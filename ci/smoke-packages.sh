#!/usr/bin/env bash
set -euo pipefail

for distribution in bookworm trixie; do
  docker run --rm -v "$PWD/dist:/dist:ro" "debian:$distribution" sh -euc '
    apt-get update -qq
    apt-get install -y --no-install-recommends systemd /dist/*.deb
    unit=/lib/systemd/system/cm4-fan-controller.service
    test -f "$unit"
    getent passwd cm4-fan-controller
    test -f /run/cm4-fan-controller/device.lock
    test -L /etc/systemd/system/multi-user.target.wants/cm4-fan-controller.service
    /dist/cm4-fan-controller-linux-arm64 --version
    cm4-fan-controller check-config
    dpkg-query -s cm4-fan-controller | grep -q /etc/cm4-fan-controller/config.toml
    printf "\n# preserved local edit\n" >> /etc/cm4-fan-controller/config.toml
    sha256sum /etc/cm4-fan-controller/config.toml > /tmp/cm4-config.sha256
    dpkg -i /dist/*.deb
    sha256sum -c /tmp/cm4-config.sha256
    dpkg -r cm4-fan-controller
    test ! -e /usr/bin/cm4-fan-controller
    sha256sum -c /tmp/cm4-config.sha256
    dpkg -P cm4-fan-controller
    test ! -e /etc/cm4-fan-controller/config.toml
  '
done
