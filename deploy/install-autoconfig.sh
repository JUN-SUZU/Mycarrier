#!/bin/bash
# Dedicated Ubuntu nginx host, after the mail certificate has been issued.
set -euo pipefail
cd "$(dirname "$0")"
addr=${1:?local IPv4 address}
[[ $EUID == 0 && -x /usr/sbin/nginx && -d /etc/mycarrier/acme/accounts/acme-v02.api.letsencrypt.org/directory ]]
ip -o -4 address show scope global | awk '{split($4,a,"/"); print a[1]}' | grep -Fx -- "$addr" >/dev/null
[[ ! -e /etc/nginx/sites-enabled/default ]] || { echo 'Disable the default nginx site first' >&2; exit 2; }
install -d -m755 /var/lib/mycarrier-web /etc/systemd/system/mycarrier.service.d
echo 'd /run/mycarrier-web 02750 mycarrier www-data -' > /etc/tmpfiles.d/mycarrier-web.conf
systemd-tmpfiles --create /etc/tmpfiles.d/mycarrier-web.conf
printf '%s\n' '[Service]' 'Environment=MC_AUTOCONFIG_SOCKET=/run/mycarrier-web/public.sock' \
    > /etc/systemd/system/mycarrier.service.d/autoconfig.conf
install -m755 mycarrier-acme mycarrier-autoconfig /usr/local/libexec/
install -m644 autoconfig.nginx /etc/nginx/snippets/mycarrier.conf
install -m644 mycarrier-autoconfig.{service,timer} /etc/systemd/system/
systemctl daemon-reload
systemctl restart mycarrier
for n in {1..50}; do
    [[ -S /run/mycarrier-web/public.sock ]] && break
    sleep .2
done
[[ -S /run/mycarrier-web/public.sock ]]
echo "$addr" > /etc/mycarrier/autoconfig-ip
if [[ ! -f /etc/nginx/sites-enabled/mycarrier ]]; then
    /usr/local/libexec/mycarrier-autoconfig bootstrap
fi
nginx -t
systemctl enable --now nginx
systemctl reload nginx
systemctl enable mycarrier-autoconfig.timer
systemctl start mycarrier-autoconfig.timer mycarrier-autoconfig.service
