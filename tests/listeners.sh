#!/bin/bash
# Run on a dedicated Mycarrier host. Real mail daemons with isolated queues,
# network and PID namespace. No host service calls or database access.
set -euo pipefail
if [[ ${1:-} != --inside ]]; then
    exec unshare --mount --net --pid --fork --mount-proc "$0" --inside
fi
[[ $$ == 1 && $EUID == 0 ]]
cd "$(dirname "$0")/../deploy"
mount --make-rprivate /
ip link set lo up
primary=192.0.2.10
secondary=198.51.100.10
for addr in "$primary" "$secondary"; do ip address add "$addr/32" dev lo; done
for dir in /run /var/spool/postfix /var/lib/postfix /var/lib/dovecot /etc/mycarrier /etc/dovecot /tmp; do
    mount -t tmpfs tmpfs "$dir"
done
chmod 755 /var/spool/postfix /var/lib/postfix /etc/mycarrier /etc/dovecot /run
mkdir /tmp/postfix /tmp/bin
# Keep only the package file manifest. Never copy the live mail configuration.
cp /etc/postfix/postfix-files /tmp/postfix/
mkdir /tmp/postfix/postfix-files.d
mount --bind /tmp/postfix /etc/postfix
mount -t tmpfs tmpfs /usr/local/libexec
install -m755 repair-config /usr/local/libexec/mycarrier-repair
mkdir /var/spool/postfix/{pid,private,public,active,bounce,corrupt,defer,deferred,flush,hold,incoming,maildrop,saved,trace}
chown postfix /var/lib/postfix /var/spool/postfix/{private,public,active,bounce,corrupt,defer,deferred,flush,hold,incoming,maildrop,saved,trace}
chgrp postdrop /var/spool/postfix/{public,maildrop}
echo MC_ROOT=/tmp > /etc/mycarrier/service.env
export SSL_CERT_FILE=/tmp/cert.pem
openssl req -x509 -newkey rsa:2048 -nodes -subj /CN=mail.example.org -days 1 \
    -keyout /tmp/key.pem -out "$SSL_CERT_FILE" 2>/dev/null
printf '#!/bin/bash\necho mail.example.org\n' > /tmp/bin/runuser
cat > /tmp/bin/systemctl <<'SCRIPT'
#!/bin/bash
set -eu
case "$1" in
    start) [[ $2 == mycarrier-repair ]] ;;
    is-active) kill -0 "$MASTER" "$IMAP" ;;
    reload) kill -HUP "$MASTER" "$IMAP" ;;
    *) exit 1 ;;
esac
SCRIPT
chmod +x /tmp/bin/*
export PATH="/tmp/bin:$PATH"
render(){
    sed -e 's|@HOST@|mail.example.org|g;s|@ROOT@|/tmp|g;s|@CERT@|/tmp/cert.pem|g;s|@KEY@|/tmp/key.pem|g' \
        -e "s|@LISTEN@|$2|g" "$1"
}
render main.cf.in "127.0.0.1, [::1], $primary" > /etc/postfix/main.cf
render dovecot.conf.in "127.0.0.1, $primary" > /etc/dovecot/dovecot.conf
cat > /etc/postfix/master.cf <<'MASTERCF'
smtp inet n - n - - smtpd
submission inet n - n - - smtpd
MASTERCF
sha256sum /etc/postfix/{main,master}.cf /etc/dovecot/dovecot.conf > /etc/mycarrier/config.sha256
/usr/lib/postfix/sbin/master -d &
export MASTER=$!
dovecot -F -o log_path=/tmp/dovecot.log &
export IMAP=$!
trap 'tail /tmp/dovecot.log || :; ss -ltn' ERR
for i in {1..60}; do
    ss -H -ltn 'sport = :25' | grep -F "$primary:25" >/dev/null && break
    sleep .1
done
for invalid in "$primary" 203.0.113.10; do
    if ./configure.sh standard "$primary" "$invalid"; then exit 1; fi
done
sha256sum -c /etc/mycarrier/config.sha256
./configure.sh standard "$primary" "$secondary"
[[ $(ss -H -ltn 'sport = :143' | awk '{print $4}') == 127.0.0.1:143 ]]
[[ $(postconf -h inet_interfaces) == "127.0.0.1, [::1], $primary" ]]
postconf -M "$secondary:submission/inet" | grep -F smtpd_tls_security_level=encrypt
for port in 587 993; do
    ss -H -ltn "sport = :$port" | awk '{print $4}' | grep -Fx "$secondary:$port"
done
./configure.sh standard "$primary"
if ss -H -ltn | awk '{print $4}' | grep -F "$secondary:"; then exit 1; fi
sha256sum -c /etc/mycarrier/config.sha256
echo 'Client listener addition and removal passed'
