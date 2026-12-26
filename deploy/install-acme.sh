#!/bin/bash
# Also usable when upgrading an installation with the original mail adapters.
set -euo pipefail
cd "$(dirname "$0")"
[[ $EUID == 0 && -x /usr/bin/certbot && -d /etc/mycarrier ]]
visudo -cf sudoers
install -Dm755 mycarrier-acme /usr/local/libexec/mycarrier-acme
install -Dm755 mycarrier-activate /usr/local/libexec/mycarrier-activate
install -m644 mycarrier-acme.service mycarrier-renew.{service,timer} /etc/systemd/system/
install -m440 sudoers /etc/sudoers.d/mycarrier
systemctl daemon-reload
systemctl enable --now mycarrier-renew.timer
