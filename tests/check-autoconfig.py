"""Read-only smoke test. No credentials, mail submission or local configuration needed."""
import argparse
import http.client
import imaplib
import smtplib
import ssl
import xml.etree.ElementTree as ET

parser = argparse.ArgumentParser()
parser.add_argument("hostname", help="Expected IMAP and SMTP server")
parser.add_argument("domains", nargs="+", help="Registered email domains")
args = parser.parse_args()
context = ssl.create_default_context()

for domain in args.domains:
    web = http.client.HTTPSConnection("autoconfig." + domain, timeout=10, context=context)
    web.request("GET", "/mail/config-v1.1.xml")
    res = web.getresponse()
    assert res.status == 200 and res.getheader("Content-Type").startswith("application/xml")
    provider = ET.fromstring(res.read(65536)).find("emailProvider")
    assert provider.findtext("domain") == domain
    for field, proto, port, security in (("incoming", "imap", "993", "SSL"),
                                          ("outgoing", "smtp", "587", "STARTTLS")):
        config = provider.find(field + "Server")
        assert config.get("type") == proto and config.findtext("hostname") == args.hostname
        assert config.findtext("port") == port and config.findtext("socketType") == security
        assert config.findtext("username") == "%EMAILADDRESS%"
        assert config.findtext("authentication") == "password-cleartext"
    web.request("GET", "/api/state")
    assert web.getresponse().status == 404
    web.close()
    print(domain, "HTTPS and configuration OK")

with imaplib.IMAP4_SSL(args.hostname, 993, ssl_context=context, timeout=10) as imap:
    assert "AUTH=PLAIN" in imap.capabilities
    print(args.hostname, "IMAP 993", imap.sock.version(), "OK")

with smtplib.SMTP(args.hostname, 587, timeout=10) as smtp:
    smtp.ehlo("check.invalid")
    assert smtp.has_extn("starttls") and not smtp.has_extn("auth")
    smtp.starttls(context=context)
    smtp.ehlo("check.invalid")
    assert "PLAIN" in smtp.esmtp_features["auth"].split()
    print(args.hostname, "SMTP 587 STARTTLS", smtp.sock.version(), "OK")
