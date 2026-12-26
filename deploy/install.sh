#!/bin/bash
# Bootstrap a new dedicated Ubuntu 26.04 host once. Never reinitialize a store.
set -euo pipefail
cd "$(dirname "$0")"
[[ $EUID == 0 && $# -ge 2 && ! -e /etc/mycarrier ]]
root=${MC_ROOT:-/var/lib/mycarrier}
port=${MC_PORT:-8787}
[[ $root =~ ^/[a-zA-Z0-9_/-]+$ && ! -e $root && $port =~ ^[0-9]{1,5}$ && $port -gt 1023 && $port -lt 65536 ]]
parent=$(dirname "$root")
while true; do
    [[ ! -L $parent && $(stat -c %u "$parent") == 0 ]]
    (( (8#$(stat -c %a "$parent") & 022) == 0 ))
    [[ $parent != / ]] || break
    parent=$(dirname "$parent")
done
[[ ! -L $root ]]
visudo -cf sudoers
[[ -x /usr/bin/certbot ]] || { echo "Install certbot first" >&2; exit 1; }
postconf -m | grep -qx socketmap
doveadm pw -l | grep -qw ARGON2ID
[[ $(dovecot --version) == 2.4.* ]]

[[ -x ../target/release/mycarrier ]]
systemctl stop postfix dovecot
groupadd --system mc-admin
useradd --system --user-group --home-dir /nonexistent --shell /usr/sbin/nologin mycarrier
useradd --system --user-group --home-dir /nonexistent --shell /usr/sbin/nologin mc-vmail
usermod -aG mc-vmail mycarrier
install -d -m755 "$root"
install -d -o mycarrier -g mc-vmail -m2710 "$root/live"
install -d -o mycarrier -g mycarrier -m700 "$root/trash"
install -d -g mycarrier -m750 /etc/mycarrier
echo "MC_ROOT=$root" > /etc/mycarrier/service.env
echo "MC_PORT=$port" >> /etc/mycarrier/service.env
install -g mycarrier -m640 /dev/null /etc/mycarrier/token
openssl rand -hex 32 > /etc/mycarrier/token
install -Dm755 ../target/release/mycarrier /usr/local/bin/mycarrier
install -Dm755 mycarrier-control /usr/local/libexec/mycarrier-control
./install-acme.sh
install -m644 tmpfiles.conf /etc/tmpfiles.d/mycarrier.conf
systemd-tmpfiles --create /etc/tmpfiles.d/mycarrier.conf
install -Dm755 repair-config /usr/local/libexec/mycarrier-repair
install -m644 mycarrier.service mycarrier-repair.service /etc/systemd/system/
for unit in postfix dovecot; do
    install -Dm644 check.conf "/etc/systemd/system/$unit.service.d/mycarrier.conf"
done
systemctl daemon-reload
runuser -u postgres -- createuser mycarrier
runuser -u postgres -- createuser dovecot
runuser -u postgres -- createdb --owner mycarrier mycarrier
runuser -u mycarrier -- /usr/local/bin/mycarrier init "$@"
runuser -u mycarrier -- psql -X -v ON_ERROR_STOP=1 -d mycarrier -c 'GRANT SELECT ON mail_users TO dovecot'
systemctl enable --now mycarrier-repair mycarrier
./configure.sh local /etc/dovecot/private/dovecot.pem /etc/dovecot/private/dovecot.key
systemctl enable postfix dovecot
