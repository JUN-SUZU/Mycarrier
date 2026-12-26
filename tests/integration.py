"""HTTP, PostgreSQL and socketmap checks in the temporary cluster from integration.sh."""
import concurrent.futures
import http.client
import json
import os
import socket
import subprocess
import time
import uuid
from pathlib import Path

root = Path(os.environ["MC_ROOT"])
with socket.socket() as unused:
    unused.bind(("127.0.0.1", 0))
    port = unused.getsockname()[1]
os.environ["MC_PORT"] = str(port)


def sql(query):
    return subprocess.check_output(["psql", os.environ["DATABASE_URL"], "-XAt", "-v",
                                    "ON_ERROR_STOP=1", "-c", query], text=True).strip()


def start():
    proc = subprocess.Popen(["target/debug/mycarrier", "--standalone"])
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


def test():
    web = http.client.HTTPConnection("127.0.0.1", port)
    web.request("GET", "/api/state")
    assert web.getresponse().status == 401
    web.close()
    web = http.client.HTTPConnection("127.0.0.1", port)
    token = (root / "token").read_text().strip()
    web.request("GET", "/api/state", headers={"Authorization": "Bearer " + token})
    assert json.load(web.getresponse()) == request()
    assert (root / "api").stat().st_mode & 0o777 == 0o660
    did = request("POST", "domains", {"name": "Example.org"})["id"]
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
print("HTTP, concurrency, routing, recovery and expiry passed")
