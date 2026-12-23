#!/usr/bin/env python3
"""Mail servers on this computer to try Kuvert against, without an account or
a network: a login page like Google's and Microsoft's, a real IMAP server
(Dovecot) that only takes the tokens from it, and a server to send to.

    python3 tests/servers.py            # what the tests use
    python3 tests/servers.py --demo     # an inbox to look at

It prints a line KUVERT_TEST_SERVER=http,imap,smtp; start Kuvert (built with
--features demo) with it. Everything is gone when it ends.
"""

import argparse
import asyncio
import base64
import email
import email.utils
import hashlib
import grp
import json
import os
import pwd
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import traceback
import time
import urllib.parse
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import letters  # noqa: E402

ACCOUNTS = {"google": ("sam@example.com", "Sam Ek"), "microsoft": ("sam.ek@hotmail.example", "Sam Ek")}
FOLDERS = {"Sent": "\\Sent", "Archive": "\\Archive", "Trash": "\\Trash", "Junk": "\\Junk", "Drafts": "\\Drafts", "Kvitton": ""}


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Login:
    """What Google's and Microsoft's login does, as far as Kuvert can see."""

    def __init__(self, life):
        self.life, self.codes, self.refresh, self.access = life, {}, {}, {}
        # Accounts that may not send with SMTP, and the tokens for the other way
        self.closed, self.sending, self.sent = set(), {}, None

    def new(self, email, scope="mail"):
        a = "access-" + secrets.token_hex(8)
        if scope == "send":
            self.sending[a] = email
        else:
            self.access[a] = (email, time.time() + self.life)
        return a

    def answer(self, method, url, body, auth=""):
        u = urllib.parse.urlsplit(url)
        q = dict(urllib.parse.parse_qsl(u.query))
        f = dict(urllib.parse.parse_qsl(body))
        match (method, u.path):
            case ("GET", "/authorize"):
                assert q["code_challenge_method"] == "S256" and len(q["state"]) > 20
                email, name = ACCOUNTS["google" if "google" in q["client_id"] else "microsoft"]
                code = secrets.token_hex(8)
                self.codes[code] = (q, email, name)
                back = q["redirect_uri"] + "/?" + urllib.parse.urlencode({"code": code, "state": q["state"]})
                return 302, {"Location": back}, ""
            case ("POST", "/token") if f.get("grant_type") == "authorization_code":
                q, email, name = self.codes.pop(f["code"])
                challenge = base64.urlsafe_b64encode(hashlib.sha256(f["code_verifier"].encode()).digest()).decode().rstrip("=")
                if challenge != q["code_challenge"] or f["redirect_uri"] != q["redirect_uri"] or f["client_id"] != q["client_id"]:
                    return 400, {}, json.dumps({"error": "invalid_grant"})
                r = "refresh-" + secrets.token_hex(8)
                self.refresh[r] = (email, q["scope"].split())
                claims = {"aud": f["client_id"], "nonce": q["nonce"], "email": email, "name": name}
                token = "e30." + base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=") + ".x"
                return 200, {}, json.dumps({"access_token": self.new(email), "refresh_token": r, "expires_in": 3600, "id_token": token})
            case ("POST", "/token"):
                email, leave = self.refresh.get(f.get("refresh_token"), (None, []))
                scope = f.get("scope", "mail")
                if email and scope not in leave:
                    return 400, {}, json.dumps({"error": "invalid_grant", "error_description": "AADSTS65001", "suberror": "consent_required"})
                if not email:
                    return 400, {}, json.dumps({"error": "invalid_grant", "error_description": "Token has been revoked."})
                return 200, {}, json.dumps({"access_token": self.new(email, scope), "expires_in": 3600})
            # As Microsoft Graph takes a message
            case ("POST", "/sendMail"):
                email = self.sending.get(auth.removeprefix("Bearer "))
                if not email:
                    return 401, {}, json.dumps({"error": {"code": "InvalidAuthenticationToken", "message": "no"}})
                self.sent(email, base64.b64decode(body, validate=True))
                return 202, {}, ""
            case ("POST", "/close"):
                self.closed.add(body)
                return 200, {}, "{}"
            case ("POST", "/revoke"):
                self.refresh.pop(f.get("token"), None)
                return 200, {}, "{}"
            case ("GET", "/tokeninfo"):
                email = self.who(q.get("access_token"))
                return (200, {}, json.dumps({"email": email})) if email else (400, {}, '{"error":"invalid_token"}')
            # For the tests: every access token stops working
            case ("POST", "/forget"):
                self.access.clear()
                return 200, {}, "{}"
        return 404, {}, "{}"

    def who(self, token):
        email, until = self.access.get(token, (None, 0))
        return email if until > time.time() else None

    async def serve(self, r, w):
        try:
            method, url, _ = (await r.readline()).decode().split(" ")
            size, auth = 0, ""
            while (line := (await r.readline()).decode().strip()):
                k, v = line.split(":", 1)
                if k.lower() == "content-length":
                    size = int(v)
                elif k.lower() == "authorization":
                    auth = v.strip()
            body = (await r.readexactly(size)).decode()
            code, head, text = self.answer(method, url, body, auth)
            head = {"Content-Type": "application/json", "Content-Length": str(len(text.encode())), "Connection": "close", **head}
            w.write((f"HTTP/1.1 {code} X\r\n" + "".join(f"{k}: {v}\r\n" for k, v in head.items()) + "\r\n" + text).encode())
            await w.drain()
        except Exception as e:  # noqa: BLE001
            print("http:", repr(e), file=sys.stderr)
        w.close()


class Mail:
    """The folders on disk, as Dovecot reads them."""

    def __init__(self, base, uid):
        self.base, self.uid, self.n = base, uid, 0

    def put(self, email, folder, raw, seen=False, starred=False, when=None):
        self.n += 1
        d = self.base / email / "Maildir"
        d = d if folder == "INBOX" else d / f".{folder}"
        for p in ("tmp", "new", "cur"):
            (d / p).mkdir(parents=True, exist_ok=True)
        when = when or time.time()
        name = f"{int(when)}.{self.n:06}.kuvert"
        if seen or starred:
            p = d / "cur" / (name + ":2," + ("F" if starred else "") + ("S" if seen else ""))
        else:
            p = d / "new" / name
        tmp = d / "tmp" / name
        tmp.write_bytes(raw)
        os.utime(tmp, (when, when))
        self.own()
        tmp.rename(p)

    def own(self):
        if os.getuid() == 0:
            for p in [self.base, *self.base.rglob("*")]:
                try:
                    os.chown(p, self.uid, self.uid)
                except FileNotFoundError:
                    pass


class Smtp:
    def __init__(self, login, mail, log):
        self.login, self.mail, self.log = login, mail, log

        login.sent = self.by_headers

    def by_headers(self, sender, raw):
        head = email.message_from_bytes(raw)
        to = [a for _, a in email.utils.getaddresses(head.get_all("To", []) + head.get_all("Cc", []))]
        print("other way", file=self.log, flush=True)
        # Exchange gives it a name of its own
        raw = re.sub(rb"(?im)^message-id:.*(?:\r\n[ \t].*)*", b"Message-ID: <" + secrets.token_hex(8).encode() + b"@outlook.example>", raw, count=1)
        self.sent(sender, to, raw)

    def sent(self, sender, to, raw):
        print("sent:", json.dumps({"from": sender, "to": to, "raw": raw.decode(errors="replace")}), file=self.log, flush=True)
        self.mail.put(sender, "Sent", raw, seen=True)
        for a in to:
            if a in [e for e, _ in ACCOUNTS.values()]:
                self.mail.put(a, "INBOX", b"Received: from test by test; " + secrets.token_hex(6).encode() + b"\r\n" + raw)

    async def serve(self, r, w):
        async def say(s):
            w.write((s + "\r\n").encode())
            await w.drain()

        who, sender, to = None, None, []
        await say("220 test ESMTP")
        while (line := (await r.readline()).decode().rstrip("\r\n")):
            up = line.upper()
            if up.startswith("EHLO"):
                print("ehlo:", line, file=self.log, flush=True)
                await say("250-test\r\n250-8BITMIME\r\n250-SMTPUTF8\r\n250 AUTH XOAUTH2")
            elif up.startswith("AUTH XOAUTH2"):
                user, token = base64.b64decode(line.split(" ")[2]).decode().split("\x01")[:2]
                who = self.login.who(token.removeprefix("auth=Bearer "))
                if who in self.login.closed:
                    who = None
                    await say("535 5.7.139 Authentication unsuccessful, SmtpClientAuthentication is disabled for the Mailbox. Visit https://aka.ms/smtp_auth_disabled for more information.")
                elif who and user == f"user={who}":
                    await say("235 ok")
                else:
                    await say("334 eyJzdGF0dXMiOiI0MDAifQ==")
                    await r.readline()
                    await say("535 5.7.8 Username and Password not accepted")
            elif up.startswith("MAIL FROM"):
                sender, to = line.split("<")[1].split(">")[0], []
                await say("250 ok" if who and sender == who else "550 not you")
            elif up.startswith("RCPT TO"):
                a = line.split("<")[1].split(">")[0]
                if a.startswith("nobody@"):
                    await say("550 5.1.1 The email account that you tried to reach does not exist.")
                else:
                    to.append(a)
                    await say("250 ok")
            elif up == "DATA":
                await say("354 go")
                raw = b""
                while (part := await r.readline()) != b".\r\n":
                    raw += part[1:] if part.startswith(b"..") else part
                self.sent(sender, to, raw)
                await say("250 ok")
            elif up == "QUIT":
                await say("221 bye")
                break
            else:
                await say("250 ok")
        w.close()


def dovecot(base, http, imap):
    root = os.getuid() == 0
    me = pwd.getpwuid(os.getuid()).pw_name
    user = "nobody" if root else me
    uid = pwd.getpwnam(user).pw_uid
    boxes = "\n".join(f"    mailbox {n} {{\n      auto = create\n      {'special_use = ' + u if u else ''}\n    }}" for n, u in FOLDERS.items())
    # Without root nothing can change user or lock itself in
    plain = "" if root else f"""
default_internal_user = {me}
default_login_user = {me}
default_internal_group = {grp.getgrgid(os.getgid()).gr_name}
service anvil {{
  chroot =
}}
service imap-login {{
  chroot =
}}
service stats {{
  chroot =
}}
"""
    (base / "oauth.conf").write_text(f"tokeninfo_url = http://127.0.0.1:{http}/tokeninfo?access_token=\nintrospection_mode =\nusername_attribute = email\ntimeout_msecs = 5000\n")
    conf = base / "dovecot.conf"
    conf.write_text(f"""
protocols = imap
listen = 127.0.0.1
base_dir = {base}/run
state_dir = {base}/state
log_path = {base}/dovecot.log
ssl = no
disable_plaintext_auth = no
auth_mechanisms = xoauth2
auth_verbose = yes
first_valid_uid = 1
last_valid_uid = 0
mail_location = maildir:~/Maildir
{plain}
passdb {{
  driver = oauth2
  mechanisms = xoauth2 oauthbearer
  args = {base}/oauth.conf
}}
userdb {{
  driver = static
  args = uid={uid} gid={uid} home={base}/mail/%u
}}
namespace inbox {{
  inbox = yes
{boxes}
}}
service imap-login {{
  inet_listener imap {{
    port = {imap}
  }}
  inet_listener imaps {{
    port = 0
  }}
}}
""")
    return subprocess.Popen(["dovecot", "-F", "-c", str(conf)], stdout=sys.stderr, stderr=sys.stderr), uid


async def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--demo", action="store_true", help="an inbox to look at")
    p.add_argument("--life", type=float, default=3600, help="seconds that an access token works")
    p.add_argument("--log", default=None, help="where to write what is sent")
    a = p.parse_args()
    base = Path(tempfile.mkdtemp(prefix="kuvert-"))
    base.chmod(0o755)
    (base / "mail").mkdir()
    log = open(a.log, "w") if a.log else sys.stderr
    http, imap, smtp = port(), port(), port()
    server, uid = dovecot(base, http, imap)
    code = 1
    try:
        login, mail = Login(a.life), Mail(base / "mail", uid)
        for account, folder, raw, more in letters.demo() if a.demo else letters.few():
            mail.put(ACCOUNTS[account][0], folder, raw, **more)
        mail.own()
        post = Smtp(login, mail, log)
        await asyncio.start_server(login.serve, "127.0.0.1", http)
        await asyncio.start_server(post.serve, "127.0.0.1", smtp)
        for _ in range(100):
            try:
                socket.create_connection(("127.0.0.1", imap), 1).close()
                break
            except OSError:
                await asyncio.sleep(0.1)
        else:
            sys.exit("dovecot did not start: " + (base / "dovecot.log").read_text())
        print(f"KUVERT_TEST_SERVER={http},{imap},{smtp}", flush=True)
        print(f"MAIL={base / 'mail'}", flush=True)
        stop = asyncio.Event()
        for s in (signal.SIGINT, signal.SIGTERM):
            asyncio.get_running_loop().add_signal_handler(s, stop.set)
        # Or when the one that started it has gone
        asyncio.get_running_loop().run_in_executor(None, sys.stdin.read).add_done_callback(lambda _: stop.set()) if not sys.stdin.isatty() else None
        await stop.wait()
        code = 0
    except (Exception, SystemExit):
        traceback.print_exc()
    finally:
        server.terminate()
        server.wait()
        if os.environ.get("KEEP"):
            print("kept:", base, file=sys.stderr)
        else:
            shutil.rmtree(base, ignore_errors=True)
        sys.stderr.flush()
        os._exit(code)


if __name__ == "__main__":
    asyncio.run(main())
