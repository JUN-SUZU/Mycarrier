"""HTTP, PostgreSQL and socketmap checks in the temporary cluster from integration.sh."""
import base64
import concurrent.futures
import http.client
import json
import os
import socket
import subprocess
import time
import uuid
import xml.etree.ElementTree as ET
from pathlib import Path

root = Path(os.environ["MC_ROOT"])
binary = os.environ["MC_TEST_BINARY"]
server_hostname = os.environ["MC_TEST_HOST"]
with socket.socket() as unused:
    unused.bind(("127.0.0.1", 0))
    port = unused.getsockname()[1]
os.environ["MC_PORT"] = str(port)
os.environ["MC_AUTOCONFIG_SOCKET"] = str(root / "public")


def sql(query):
    return subprocess.check_output(["psql", os.environ["DATABASE_URL"], "-XAt", "-v",
                                    "ON_ERROR_STOP=1", "-c", query], text=True).strip()


def start():
    proc = subprocess.Popen([binary, "--standalone"])
    for _ in range(150):
        assert proc.poll() is None
        try:
            with socket.create_connection(("127.0.0.1", port)):
                return proc
        except ConnectionError:
            time.sleep(0.05)
    proc.kill()
    raise TimeoutError


def request(method="GET", path="state", data=None, code=200, version=None):
    client = http.client.HTTPConnection("localhost", timeout=10)
    client.sock = socket.socket(socket.AF_UNIX)
    client.sock.connect(str(root / "api"))
    headers = {}
    if method != "GET" and version is None:
        version = request()["version"]
    if version is not None:
        headers["If-Match"] = f'"{version}"'
    client.request(method, "/api/" + path, json.dumps(data), headers)
    res = client.getresponse()
    payload = json.load(res)
    client.close()
    if code:
        assert res.status == code, (path, res.status, payload)
        return payload
    return res.status


def lookup(query):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.connect(str(root / "maps"))
        sock.sendall(f"{len(query)}:{query},".encode())
        return sock.recv(4096).decode().split(":", 1)[1][:-1]


def discovery(host="autoconfig.example.org", path="/mail/config-v1.1.xml", status=200, method="GET"):
    client = http.client.HTTPConnection("localhost", timeout=5)
    client.sock = socket.socket(socket.AF_UNIX)
    client.sock.connect(str(root / "public"))
    client.request(method, path, headers={"Host": host})
    res = client.getresponse()
    body = res.read()
    client.close()
    assert res.status == status, (host, path, res.status)
    if status == 200:
        assert res.getheader("Content-Type").startswith("application/xml")
        assert res.getheader("Cache-Control") == "no-store"
        return body


def test_discovery():
    xml = discovery()
    assert xml == discovery("AUTOCONFIG.EXAMPLE.ORG:443", "/mail/config-v1.1.xml?emailaddress=some%40example.org")
    assert xml == discovery("example.org", "/.well-known/autoconfig/mail/config-v1.1.xml")
    config = ET.fromstring(xml)
    assert config.tag == "clientConfig" and config.get("version") == "1.1"
    provider = config.find("emailProvider")
    assert provider.get("id") == provider.findtext("domain") == "example.org"
    for kind, proto, number, security in (("incoming", "imap", "993", "SSL"),
                                          ("outgoing", "smtp", "587", "STARTTLS")):
        server = provider.find(kind + "Server")
        assert server.get("type") == proto
        assert server.findtext("hostname") == server_hostname
        assert server.findtext("port") == number
        assert server.findtext("socketType") == security
        assert server.findtext("authentication") == "password-cleartext"
        assert server.findtext("username") == "%EMAILADDRESS%"
    for host in ["example.org", "autoconfig.unknown.test", "x@autoconfig.example.org"]:
        discovery(host, status=404)
    for path in ["/", "/api/state", "/app.js", "/api/tls"]:
        discovery(path=path, status=404)
    discovery(method="POST", status=405)
    extra = uuid.uuid4().hex + ".example.test"
    other = request("POST", "domains", {"name": extra})["id"]
    provider = ET.fromstring(discovery("autoconfig." + extra)).find("emailProvider")
    assert provider.findtext("domain") == extra
    assert provider.findtext("incomingServer/hostname") == server_hostname
    request("PUT", "domains/" + other, {"name": "other.test"})
    discovery("autoconfig." + extra, status=404)
    discovery("autoconfig.other.test")
    request("DELETE", "domains/" + other)
    discovery("autoconfig.other.test", status=404)


def test_dkim(did):
    url = f"domains/{did}/dkim"
    for selector in ["", "-x", "s.other", "a" * 64]:
        request("POST", url, {"selector": selector}, 400)
    result = request("POST", url, {"selector": "News"})
    record = result["dkim_record"]
    assert record["name"] == "news._domainkey.example.org"
    raw = "".join(record["parts"])
    assert raw.startswith("v=DKIM1; h=sha256; k=rsa; p=")
    assert list(map(len, record["parts"])) == [200, 200, 20]
    assert record["multiline"] == "\n".join(f'"{s}"' for s in record["parts"])
    state = request()
    domain = next(d for d in state["domains"] if d["id"] == did)
    assert domain["dkim_managed"] and domain["dkim_record"] == record
    assert raw == domain["dns"]["dkim"]
    assert "PRIVATE KEY" not in str([result, state]) and "private_pem" not in str(state)
    export = root / "signing.key"
    cmd = [binary, "export-dkim", "example.org", "news", str(export)]
    subprocess.run(cmd, check=True)
    assert export.stat().st_mode & 0o777 == 0o600
    assert subprocess.run(cmd, stderr=subprocess.DEVNULL).returncode != 0
    public = subprocess.check_output(["openssl", "pkey", "-in", export, "-pubout", "-outform", "DER"])
    assert base64.b64decode(raw.split("p=")[1]) == public
    request("POST", url, {"selector": "replacement"}, 409)
    request("PUT", f"domains/{did}", {"name": "example.org", "dns": {"selector": "changed"}}, 409)
    request("PUT", f"domains/{did}", {"name": "example.org", "dns": {"spf": "v=spf1 mx -all"}})
    assert next(d for d in request()["domains"] if d["id"] == did)["dkim_record"] == record
    request("DELETE", url)
    assert sql("SELECT count(*) FROM dkim_keys") == "0"
    request("PUT", f"domains/{did}", {"name": "example.org", "dns": {"dkim": record["multiline"]}})
    external = next(d for d in request()["domains"] if d["id"] == did)
    assert external["dns"]["dkim"] == raw and not external["dkim_managed"]
    request("POST", url, {"selector": "test"}, 409)
    request("PUT", f"domains/{did}", {"name": "example.org"})
    request("POST", url, {"selector": "s2"})


def test():
    state = request()
    assert state["server"] == {"hostname": server_hostname, "ips": [os.environ["MC_TEST_IP"]]}
    assert all(state[k] == [] for k in ("accounts", "domains", "rules", "trash"))
    assert sql("SELECT count(*) FROM dkim_keys") == "0"
    discovery(status=404)
    assert lookup("domains example.org").startswith("NOTFOUND")
    web = http.client.HTTPConnection("127.0.0.1", port)
    web.request("GET", "/api/state")
    assert web.getresponse().status == 401
    web.close()
    web = http.client.HTTPConnection("127.0.0.1", port)
    token = (root / "token").read_text().strip()
    web.request("GET", "/api/state", headers={"Authorization": "Bearer " + token})
    assert json.load(web.getresponse()) == request()
    assert request("GET", "tls") == {"ready": False, "phase": "disabled"}
    tls = dict(email="ops@example.org", challenge="http", mode="test", agree=True)
    request("POST", "tls/start", {**tls, "agree": False}, 400)
    request("POST", "tls/start", {**tls, "hostname": "other.example.org"}, 400)
    request("POST", "tls/start", tls, 412, 0)
    request("POST", "tls/start", tls, 503)
    request("POST", "tls/confirm", {"job": "invalid"}, 400)
    assert (root / "api").stat().st_mode & 0o777 == 0o660
    did = request("POST", "domains", {"name": "Example.org"})["id"]
    test_discovery()
    test_dkim(did)
    request("POST", "domains", {"name": "example.org"}, 409)
    request("POST", "domains", {"name": "mailbox.invalid"}, 400)
    version = request()["version"]
    with concurrent.futures.ThreadPoolExecutor(2) as workers:
        codes = workers.map(lambda i: request("POST", "domains", {"name": f"d{i}.test"},
                                               None, version), range(2))
        assert sorted(codes) == [200, 412]
    assert lookup("domains example.org") == "OK 1"
    login = {"email": "a@login.test", "password": uuid.uuid4().hex}
    a = request("POST", "accounts", login)["id"]
    b = request("POST", "accounts", {**login, "email": "b@login.test"})["id"]
    assert sql("SELECT password FROM accounts LIMIT 1").startswith("{ARGON2ID}$argon2id$")
    assert "password" not in str(request())
    request("PUT", "accounts/" + b, {"email": "c@login.test"})
    rule = dict(domain_id=did, kind="exact", pattern="sales@example.org", targets=[a, b])
    request("POST", "rules", {**rule, "targets": [a, a]}, 400)
    request("POST", "rules", {**rule, "targets": [str(uuid.uuid4())]}, 409)
    request("POST", "rules", {**rule, "kind": "regex", "pattern": "("}, 400)
    r1 = request("POST", "rules", rule)["id"]
    r2 = request("POST", "rules", {**rule, "kind": "regex", "pattern": "sales.*", "targets": [b]})["id"]
    assert lookup("aliases sales@example.org").count("@mailbox.invalid") == 2
    assert lookup("aliases nobody@example.org").startswith("NOTFOUND")
    assert lookup(f"aliases {a}@mailbox.invalid").startswith("NOTFOUND")
    request("DELETE", "accounts/" + a, code=409)
    request("DELETE", "domains/" + did, code=409)
    request("PUT", "rules/order", {"ids": [r1, r1]}, 400)
    request("PUT", "rules/order", {"ids": [r2, r1]})
    assert lookup("aliases SALES@example.org") == f"OK {b}@mailbox.invalid"
    assert request("POST", "test", {"address": rule["pattern"]})["match"]["rule_id"] == r2
    request("DELETE", "rules/" + r1)
    request("DELETE", "rules/" + r2)
    request("DELETE", "domains/" + did)
    assert sql("SELECT count(*) FROM dkim_keys") == "0"
    mail = root / "live" / a / "sample"
    mail.write_text("old")
    inbox = mail.parent / "Maildir" / "new"
    inbox.mkdir(parents=True)
    (inbox / "file").write_text("Subject: hello")
    (inbox / "link").symlink_to("/etc/passwd")
    request("DELETE", "accounts/" + a)
    assert sql(f"SELECT count(*) FROM accounts WHERE id='{a}'") == "0"
    result = request("GET", f"trash/{a}/messages/0")
    assert result["total"] == 1 and result["messages"][0]["preview"] == "Subject: hello"
    c = request("POST", "accounts", login)["id"]
    request("POST", "trash/" + a + "/restore", login, 409)
    d = request("POST", "trash/" + a + "/restore", {**login, "email": "d@login.test"})["id"]
    assert (root / "live" / d / "sample").read_text() == "old"
    assert not (root / "live" / c / "sample").exists()
    request("DELETE", "accounts/" + d)
    sql("UPDATE trash SET deleted_at=now()-interval '8 days'")
    request("POST", "trash/" + d + "/restore", login, 410)
    request("POST", "apply", code=503)
    return c, d


proc = start()
try:
    current, expired = test()
finally:
    proc.kill()
    proc.wait()
# Simulate a crash after the rename but before SQL commit.
sql(f"INSERT INTO movement(kind,source,destination) VALUES('delete','{current}','{current}')")
live = root / "live" / current
live.rename(root / "trash" / current)
proc = start()
try:
    assert live.exists() and not sql("SELECT kind FROM movement")
    assert not request()["trash"] and not (root / "trash" / expired).exists()
finally:
    proc.terminate()
    proc.wait()
print("HTTP, DKIM, concurrency, routing, recovery and expiry passed")
