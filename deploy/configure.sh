#!/bin/bash
# Run as root on a dedicated host. Configure the static adapters.
set -euo pipefail
cd "$(dirname "$0")"
. /etc/mycarrier/service.env
host=$(runuser -u mycarrier -- psql -XAt -d mycarrier -c 'SELECT hostname FROM server')
[[ $host =~ ^[a-z0-9.-]+$ ]]
exec 9>/run/mycarrier-control.lock
flock -w 60 9
/usr/local/libexec/mycarrier-repair
units=(dovecot postfix)
if [[ $1 == smtp-only || $1 == standard ]]; then
    sha256sum --check --status /etc/mycarrier/config.sha256
    addr=${2:?local IPv4 address or loopback-only}
    pf=loopback-only
    if [[ $addr != loopback-only ]]; then
        [[ $addr =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]] || { echo 'Expected one IPv4 address' >&2; exit 2; }
        ip -o -4 address show scope global | awk '{split($4,a,"/"); print a[1]}' |
            grep -Fx -- "$addr" >/dev/null || { echo "IPv4 address not assigned" >&2; exit 2; }
        pf="127.0.0.1, [::1], $addr"
    fi
    if [[ $1 == smtp-only ]]; then
        units=(postfix)
    else
        dc=127.0.0.1
        cert=$(postconf -h smtpd_tls_cert_file)
        key=$(postconf -h smtpd_tls_key_file)
        [[ $cert == "$(doveconf -h ssl_server_cert_file)" && $key == "$(doveconf -h ssl_server_key_file)" ]]
        if [[ $addr != loopback-only ]]; then
            openssl verify -purpose sslserver -verify_hostname "$host" -untrusted "$cert" "$cert"
            dc="127.0.0.1, $addr"
        fi
    fi
else
    cert=${2:?certificate path}
    key=${3:?private key path}
    case "$1" in
        local) pf=loopback-only; dc=127.0.0.1 ;;
        public)
            openssl x509 -in "$cert" -noout -checkhost "$host" | grep -F 'does match'
            openssl x509 -in "$cert" -noout -checkend 0
            pf=all; dc='*, ::' ;;
        *) echo 'choose local, public, standard or smtp-only' >&2; exit 2 ;;
    esac
fi
if [[ $1 != smtp-only ]]; then
    for p in "$cert" "$key" "$MC_ROOT"; do
        [[ $p =~ ^/[a-zA-Z0-9_./-]+$ && -e $p ]]
    done
    cmp <(openssl x509 -in "$cert" -noout -pubkey) <(openssl pkey -in "$key" -pubout)
fi
files=(/etc/postfix/main.cf /etc/postfix/master.cf /etc/dovecot/dovecot.conf)
backup=$(mktemp -d /etc/mycarrier/backup.XXXXXX)
cp -a "${files[@]}" "$backup/"
echo "backup $backup"
if [[ -f /etc/mycarrier/config.sha256 ]]; then
    cp -a /etc/mycarrier/config.sha256 "$backup/"
fi
rollback(){
    trap - EXIT
    systemctl stop "${units[@]}" || :
    /usr/local/libexec/mycarrier-repair
    if [[ -e /etc/mycarrier/config.sha256 ]]; then
        systemctl start "${units[@]}"
    fi
    exit 1
}
render(){
    sed -e "s|@HOST@|$host|g" -e "s|@CERT@|$cert|g" -e "s|@KEY@|$key|g" \
        -e "s|@ROOT@|$MC_ROOT|g" -e "s|@LISTEN@|$2|g" "$1" > "$3"
}
if [[ $1 != smtp-only ]]; then
    render main.cf.in "$pf" "$backup/main.new"
    render dovecot.conf.in "$dc" "$backup/dovecot.new"
    doveconf -c "$backup/dovecot.new" -n >/dev/null
fi
systemctl start mycarrier-repair
printf '%s\n' "$backup" > /etc/mycarrier/pending.new
mv /etc/mycarrier/pending.new /etc/mycarrier/pending
sync -f /etc
trap rollback EXIT
systemctl stop "${units[@]}"
submission='inet n - n - - smtpd -o smtpd_tls_security_level=encrypt -o smtpd_sasl_auth_enable=yes -o smtpd_relay_restrictions=permit_sasl_authenticated,reject'
postconf -M -X '127.0.0.1:submission/inet' '[::1]:submission/inet'
if [[ $1 == smtp-only ]]; then
    # A bare submission service would inherit the public SMTP address.
    postconf -M -X submission/inet
    for bind in 127.0.0.1 '[::1]'; do
        postconf -M "$bind:submission/inet=$bind:submission $submission"
    done
    postconf -e "inet_interfaces = $pf"
else
    install -m644 "$backup/main.new" /etc/postfix/main.cf
    install -m644 "$backup/dovecot.new" /etc/dovecot/dovecot.conf
    postconf -M "submission/inet=submission $submission"
fi
postfix check
sha256sum "${files[@]}" > /etc/mycarrier/config.sha256
sync -f /etc
systemctl start "${units[@]}"
for unit in "${units[@]}"; do systemctl is-active --quiet "$unit"; done
if [[ ( $1 == smtp-only || $1 == standard ) && $pf != loopback-only ]]; then
    ports=(25)
    if [[ $1 == standard ]]; then ports+=(587 993); fi
    for port in "${ports[@]}"; do
        ss -H -ltn "sport = :$port" | awk '{print $4}' | grep -Fx "$addr:$port" >/dev/null
    done
fi
rm /etc/mycarrier/pending
trap - EXIT
sync -f /etc
