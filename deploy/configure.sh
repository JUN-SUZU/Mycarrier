#!/bin/bash
# Run as root on a dedicated host. Configure the static adapters.
set -euo pipefail
cd "$(dirname "$0")"
. /etc/mycarrier/service.env
host=$(runuser -u mycarrier -- psql -XAt -d mycarrier -c 'SELECT hostname FROM server')
[[ $host =~ ^[a-z0-9.-]+$ ]]
cert=${2:?certificate path}
key=${3:?private key path}
for p in "$cert" "$key" "$MC_ROOT"; do
    [[ $p =~ ^/[a-zA-Z0-9_./-]+$ && -e $p ]]
done
case "$1" in
    local) pf=loopback-only; dc=127.0.0.1 ;;
    public)
        openssl x509 -in "$cert" -noout -checkhost "$host" | grep -F 'does match'
        openssl x509 -in "$cert" -noout -checkend 0
        pf=all; dc='*, ::' ;;
    *) echo 'choose local or public' >&2; exit 2 ;;
esac
cmp <(openssl x509 -in "$cert" -noout -pubkey) <(openssl pkey -in "$key" -pubout)
exec 9>/run/mycarrier-control.lock
flock -w 60 9
/usr/local/libexec/mycarrier-repair
files=(/etc/postfix/main.cf /etc/postfix/master.cf /etc/dovecot/dovecot.conf)
backup=$(mktemp -d /etc/mycarrier/backup.XXXXXX)
cp -a "${files[@]}" "$backup/"
echo "backup $backup"
if [[ -f /etc/mycarrier/config.sha256 ]]; then
    cp -a /etc/mycarrier/config.sha256 "$backup/"
fi
rollback(){
    trap - EXIT
    systemctl stop dovecot postfix || :
    /usr/local/libexec/mycarrier-repair
    if [[ -e /etc/mycarrier/config.sha256 ]]; then
        systemctl start dovecot postfix
    fi
    exit 1
}
render(){
    sed -e "s|@HOST@|$host|g" -e "s|@CERT@|$cert|g" -e "s|@KEY@|$key|g" \
        -e "s|@ROOT@|$MC_ROOT|g" -e "s|@LISTEN@|$2|g" "$1" > "$3"
}
render main.cf.in "$pf" "$backup/main.new"
render dovecot.conf.in "$dc" "$backup/dovecot.new"
doveconf -c "$backup/dovecot.new" -n >/dev/null
systemctl start mycarrier-repair
printf '%s\n' "$backup" > /etc/mycarrier/pending.new
mv /etc/mycarrier/pending.new /etc/mycarrier/pending
sync -f /etc
trap rollback EXIT
systemctl stop dovecot postfix
install -m644 "$backup/main.new" /etc/postfix/main.cf
install -m644 "$backup/dovecot.new" /etc/dovecot/dovecot.conf
postconf -M 'submission/inet=submission inet n - n - - smtpd -o smtpd_tls_security_level=encrypt -o smtpd_sasl_auth_enable=yes -o smtpd_relay_restrictions=permit_sasl_authenticated,reject'
postfix check
sha256sum "${files[@]}" > /etc/mycarrier/config.sha256
sync -f /etc
systemctl start dovecot postfix
systemctl is-active --quiet dovecot
systemctl is-active --quiet postfix
rm /etc/mycarrier/pending
trap - EXIT
sync -f /etc
