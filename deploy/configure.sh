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
extra_clients=()
check_address(){
    [[ $1 =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]] || { echo 'Expected a local IPv4 address' >&2; exit 2; }
    ip -o -4 address show scope global | awk '{split($4,a,"/"); print a[1]}' |
        grep -Fx -- "$1" >/dev/null || { echo "IPv4 address not assigned: $1" >&2; exit 2; }
}
if [[ $1 == smtp-only || $1 == standard ]]; then
    sha256sum --check --status /etc/mycarrier/config.sha256
    addr=${2:?local IPv4 address or loopback-only}
    pf=loopback-only
    if [[ $addr != loopback-only ]]; then
        check_address "$addr"
        pf="127.0.0.1, [::1], $addr"
    fi
    if (( $# > 2 )); then
        [[ $1 == standard && $addr != loopback-only ]] || { echo 'Extra addresses require standard IPv4 mode' >&2; exit 2; }
        for bind in "${@:3}"; do
            check_address "$bind"
            [[ " $addr ${extra_clients[*]} " != *" $bind "* ]] || { echo 'Duplicate IPv4 address' >&2; exit 2; }
            extra_clients+=("$bind")
        done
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
            for bind in "${extra_clients[@]}"; do dc+=", $bind"; done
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
reload=false
if [[ $1 == standard && $(postconf -h inet_interfaces) == "$pf" ]] &&
    systemctl is-active --quiet postfix && systemctl is-active --quiet dovecot; then
    reload=true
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
if ! $reload; then systemctl stop "${units[@]}"; fi
submission='inet n - n - - smtpd -o smtpd_tls_security_level=encrypt -o smtpd_sasl_auth_enable=yes -o smtpd_relay_restrictions=permit_sasl_authenticated,reject'
# Rebuild the address-specific submission entries even when an IP was removed.
bindings=('[::1]:submission/inet')
services=$(postconf -M)
while read -r name type _; do
    if [[ $type == inet && $name =~ ^[0-9.]+:submission$ ]]; then bindings+=("$name/inet"); fi
done <<< "$services"
postconf -M -X "${bindings[@]}"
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
    # Keep inet_interfaces limited to the primary address for inbound SMTP.
    for bind in "${extra_clients[@]}"; do
        postconf -M "$bind:submission/inet=$bind:submission $submission"
    done
fi
postfix check
sha256sum "${files[@]}" > /etc/mycarrier/config.sha256
sync -f /etc
if $reload; then systemctl reload "${units[@]}"; else systemctl start "${units[@]}"; fi
for unit in "${units[@]}"; do systemctl is-active --quiet "$unit"; done
if [[ ( $1 == smtp-only || $1 == standard ) && $pf != loopback-only ]]; then
    check_listeners(){
        local actual port expected
        for port in 25 587 993; do
            if [[ $1 == smtp-only && $port != 25 ]]; then continue; fi
            expected=("$addr")
            if [[ $port != 25 ]]; then expected+=("${extra_clients[@]}"); fi
            actual=$(ss -H -ltn "sport = :$port" | awk '{print $4}' | sed -E 's/:[0-9]+$//' |
                awk '$0 != "127.0.0.1" && $0 != "[::1]"' | sort -u)
            [[ $actual == "$(printf '%s\n' "${expected[@]}" | sort -u)" ]] || return 1
        done
    }
    for attempt in {1..50}; do
        if check_listeners "$1"; then break; fi
        sleep .1
    done
    check_listeners "$1"
fi
rm /etc/mycarrier/pending
trap - EXIT
sync -f /etc
