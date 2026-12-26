#!/bin/bash
# Dedicated Ubuntu test host. Run as root with Certbot, Pebble and mail packages.
# No public CA calls. All data paths and networking are local to the namespaces.
set -euo pipefail
if [[ ${1:-} != --inside ]]; then
    exec unshare --mount --net --pid --fork --mount-proc "$0" --inside
fi
[[ $$ == 1 && $(id -u) == 0 ]]
cd "$(dirname "$0")/.."
repo=$PWD
ip link set lo up
mount --make-rprivate /
for d in /run /var/log /var/lib /usr/local/libexec /etc/postfix /etc/dovecot /tmp; do
    mount -t tmpfs tmpfs "$d"
done
mkdir -p /tmp/lab /tmp/bin /tmp/config
cd /tmp/lab
for file in mycarrier-activate mycarrier-acme repair-config; do
    sed -e 's|/etc/mycarrier|/tmp/config|g' -e 's|PATH=/usr/sbin|PATH=/tmp/bin:/usr/sbin|' \
        -e 's|https://acme-v02.api.letsencrypt.org/directory|https://localhost:14000/dir|' \
        -e 's/options=(renew /options=(renew --force-renewal --no-random-sleep-on-renew /' \
        -e 's|dig -r|dig @127.0.0.1 -p 8053 -r|' "$repo/deploy/$file" > "/usr/local/libexec/$file"
done
mv /usr/local/libexec/repair-config /usr/local/libexec/mycarrier-repair
chmod +x /usr/local/libexec/mycarrier-*
cat >/tmp/bin/systemctl <<'SH'
#!/bin/bash
case "$1" in
    show) if [[ -e /tmp/active ]]; then echo active; else echo inactive; fi ;;
    reload) [[ ! -f /tmp/fail-reload ]] ;;
esac
SH
printf '#!/bin/bash\n[[ $1 == check ]]\n' >/tmp/bin/postfix
chmod +x /tmp/bin/*
openssl req -x509 -newkey rsa:2048 -nodes -subj /CN=localhost -addext subjectAltName=DNS:localhost \
    -days 1 -keyout server.key -out server.pem 2>/dev/null
export REQUESTS_CA_BUNDLE=/tmp/lab/server.pem SSL_CERT_FILE=/tmp/lab/root.pem
cat >pebble.json <<'JSON'
{"pebble":{"listenAddress":"127.0.0.1:14000","managementListenAddress":"127.0.0.1:15000",
"certificate":"server.pem","privateKey":"server.key","httpPort":80,"tlsPort":443}}
JSON
pebble-challtestsrv -doh '' -http01 '' -https01 '' -tlsalpn01 '' >/tmp/dns.log 2>&1 &
PEBBLE_VA_NOSLEEP=1 PEBBLE_WFE_NONCEREJECT=0 pebble -config pebble.json -dnsserver 127.0.0.1:8053 > /tmp/pebble.log 2>&1 &
trap 'tail -20 /tmp/pebble.log; tail -10 /run/mycarrier-acme/certbot.log || :' ERR
curl --retry 6 --retry-connrefused --cacert server.pem -fsS https://localhost:15000/roots/0 > root.pem
acme=/usr/local/libexec/mycarrier-acme
job=/run/mycarrier-acme
setup(){
    host=$1
    sed "s|@HOST@|$host|g;s|@LISTEN@|loopback-only|;s|@CERT@|$PWD/server.pem|;s|@KEY@|$PWD/server.key|" \
        "$repo/deploy/main.cf.in" >/etc/postfix/main.cf
    touch /etc/postfix/master.cf
    sed "s|@HOST@|$host|g;s|@LISTEN@|127.0.0.1|;s|@ROOT@|/tmp|g;s|@CERT@|$PWD/server.pem|;s|@KEY@|$PWD/server.key|" \
        "$repo/deploy/dovecot.conf.in" >/etc/dovecot/dovecot.conf
    sha256sum /etc/postfix/{main,master}.cf /etc/dovecot/dovecot.conf >/tmp/config/config.sha256
}
setup test.example.org
"$acme" start <<<"$host test http ops@example.org"
"$acme" worker
[[ $(<"$job/phase") == tested && $(postconf -h smtpd_tls_cert_file) == "$PWD/server.pem" ]]
setup mx.example.org
"$acme" start <<<"$host issue http ops@example.org"
touch /tmp/fail-reload
if "$acme" worker; then exit 1; fi
[[ $(<"$job/phase") == deployment_failed ]]
sha256sum -c /tmp/config/config.sha256
[[ $(postconf -h smtpd_tls_cert_file) == "$PWD/server.pem" ]]
unlink /tmp/fail-reload
"$acme" start <<<"$host issue http ops@example.org"
"$acme" worker
"$acme" status
[[ $(<"$job/phase") == installed && $(postconf -h inet_interfaces) == loopback-only ]]
[[ $(postconf -h smtpd_tls_cert_file) == "$(doveconf -h ssl_server_cert_file)" ]]
# Switch from standalone to the shared webroot without releasing TCP 80.
mkdir -p /var/lib/mycarrier-web
echo 127.0.0.1 > /tmp/config/autoconfig-ip
python3 -m http.server 80 --bind :: --directory /var/lib/mycarrier-web >/tmp/web.log 2>&1 &
before=$(postconf -h smtpd_tls_cert_file)
"$acme" schedule
[[ $(head -n1 "$job/request") == renew ]]
"$acme" worker
[[ $(postconf -h smtpd_tls_cert_file) != "$before" ]]
"$acme" start <<<"$host test http ops@example.org"
"$acme" worker
[[ $(<"$job/phase") == tested ]]
setup web.example.org
"$acme" start <<<"$host issue http ops@example.org"
"$acme" worker
"$acme" status | grep -Fx method=http
grep -q '/.well-known/acme-challenge/' /tmp/web.log
setup other.example.org
"$acme" start <<<"$host issue dns ops@example.org"
"$acme" worker &
pid=$!
for i in {1..100}; do
    if [[ $(<"$job/phase") == dns_wait ]]; then break; fi
    sleep .2
done
[[ $(<"$job/phase") == dns_wait ]]
touch /tmp/active
id=$(sed -n 3p "$job/request")
"$acme" confirm <<<"$id" && exit 1 || [[ $? == 44 ]]
"$acme" cancel <<<"stale" && exit 1 || [[ $? == 40 ]]
curl -fsS -X POST 127.0.0.1:8055/set-txt -d "{\"host\":\"_acme-challenge.$host.\",\"value\":\"$(<"$job/txt")\"}"
"$acme" confirm <<<"$id"
wait "$pid"
[[ $(<"$job/phase") == installed ]]
"$acme" status
echo "ACME issuance, rollback, renewal and DNS-01 checks passed"
