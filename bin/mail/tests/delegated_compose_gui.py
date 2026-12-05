"""Verify compose controls, local replies and the offline queue for real Graph and EWS profiles."""
import json
import os
import secrets
import subprocess
import sys

import accounts
from desktop_open import wait, windows
from ews_server import Service, LOGIN, OWNER as EWS_OWNER, SHARED as EWS_SHARED
from graph_server import Fixture, OWNER as GRAPH_OWNER, SHARED as GRAPH_SHARED, TENANT
from oauth import install_browser
from oauth_binding import historical_profile
from private_controls import private_controls
from settings_controls import activate, has, key, named, shot
from workspace_settings import main as desktop


CASES = [
    ("graph", "Graph reduced at consent", {"shared": True, "reduced": True}, "Mail.Send.Shared permission", None),
    ("graph", "Graph reduced at refresh", {"refresh": True}, "Graph Mail.Send permission", None),
    ("ews", "EWS sending disabled", {"send": False}, "EWS sending is turned off", None),
    ("graph", "Graph sending allowed", {"shared": True}, None, "queued"),
    ("ews", "EWS scheduling allowed", {}, None, "scheduled"),
]


def focusable(ui, label):
    node = next((n for _, name, n in ui.widgets() if name == label), None)
    if node is None:
        return None
    states = ui.call(node, "org.a11y.atspi.Accessible", "GetState")
    return bool(states[0] & (1 << 11))  # ATSPI_STATE_FOCUSABLE follows the native button's disabled state.


def session(root, binary):
    index = int(os.environ["GDS_TEST_DELEGATED_COMPOSE_CASE"])
    kind, label, settings, reason, queued = CASES[index]
    home = root / "home"
    service_dir = home / "exchange"
    service_dir.mkdir()
    with private_controls(root, f"delegated-compose-{index}.log") as (env, stack, launch, ui, evidence, _):
        graph = stack.enter_context(Fixture().running())
        ews = stack.enter_context(Service(service_dir).running())
        stack.enter_context(accounts.keyring(secrets.token_urlsafe(18)))
        install_browser(home)
        env["GDS_MAIL_PYTHON"] = sys.executable

        def run(*args, secret=None):
            return subprocess.run([binary, *map(str, args)], env=env, capture_output=True, timeout=36,
                                  check=True, input=json.dumps({"imap": secret}).encode() if secret else None).stdout

        def cli(*args, **kw):
            return json.loads(run(*args, **kw))

        def account(kind, label, *, shared=False, send=True, reduced=False, refresh=False):
            if kind == "graph":
                cfg = {"name": label, "from": GRAPH_OWNER, "oauth": {
                    "client_id": "graph-desktop", "provider": "microsoft-graph", "tenant": TENANT,
                    "mailbox": GRAPH_SHARED if shared else None, "send": send, "write": True, "test_origin": graph.url,
                }}
            else:
                cfg = {"name": label, "from": EWS_OWNER, "ews": {
                    "url": ews.url, "user": LOGIN, "mailbox": EWS_SHARED, "write": True, "send": send
                }, "network": {"mode": "direct", "ca_file": ews.cert}}
            settings = home / (label + ".json")
            settings.write_text(json.dumps(cfg))
            if kind == "ews":
                return cli("accounts", "add", "--settings", settings, secret=ews.pw)["id"]
            graph.force_readonly = reduced
            profile = cli("accounts", "authorize", "--settings", settings)
            assert profile["settings"]["oauth"]["send"] == (send and not reduced)
            if refresh:
                historical_profile(profile["id"], "scope", expired=True)
                graph.force_readonly = True
                assert not cli("--account", profile["id"], "graph-session")["sendScope"]
                # The stored profile still reflects initial consent; its keyring now holds a narrower scope.
                assert next(p for p in cli("accounts", "list")["accounts"] if p["id"] == profile["id"])["settings"]["oauth"]["send"]
            graph.force_readonly = False
            return profile["id"]

        profile = account(kind, label, **settings)
        if kind == "graph":
            target = GRAPH_SHARED if settings.get("shared") else GRAPH_OWNER
            graph.add(target, label)
        else:
            ews.add(EWS_SHARED, label)
        prefix = ("--account", profile)
        page = cli(*prefix, "headers")
        source = next(row for row in page["messages"] if row["subject"] == label)
        run(*prefix, "receive", "--uid", source["uid"], "--uid-validity", page["uid_validity"])
        counts = len(graph.requests), len(graph.tokens), len(ews.calls)
        chinese = kind == "ews" and not settings.get("send", True)
        now, later, message, reply, when = (
            ("立即发送", "稍后发送", "正文", "回复", "本地日期和时间")
            if chinese else ("Send now", "Send later", "Message", "Reply", "Local date and time")
        )
        if chinese:
            reason = "当前账户已关闭 EWS 发件"
        cfg = dict(env, LANGUAGE="zh_CN", LANG="zh_CN.UTF-8", LC_ALL="zh_CN.UTF-8") if chinese else env
        app = launch([binary, *prefix, "--new-instance", "--offline"], cfg)
        wait(lambda: any(pid == app.pid for _, pid in windows(env)), label + " native window")
        row = wait(lambda: has(ui, " · " + label + " ·"), "cached message row " + label)
        ui.click(row)
        wait(lambda: named(ui, label), "cached reader")
        activate(ui, reply)
        wait(lambda: named(ui, now) and not has(ui, "Checking the saved Graph"), "reply editor")
        if reason:
            wait(lambda: has(ui, reason), label + " sending permission notice")
        for action in (now, later):
            wait(lambda: focusable(ui, action) is (reason is None), label + " / " + action)

        marker = "Draft reply " + label
        wait(lambda: cli(*prefix, "server-drafts", "list")["drafts"], "saved initial reply")
        subprocess.run(["swaymsg", '[app_id="io.github.GanDesktop.Mail"] focus'], env=env,
                       stdout=subprocess.DEVNULL, check=True)
        node = next(n for _, name, n in ui.widgets() if name == message)
        assert ui.call(node, "org.a11y.atspi.Component", "GrabFocus")
        key(env, "-s", "150", "-k", "End", "--", marker)
        def written():
            entries = cli(*prefix, "server-drafts", "list")["drafts"]
            for entry in entries:
                fields = cli(*prefix, "server-drafts", "show", entry["id"])["local"]
                if marker in fields["body"]:
                    assert fields["thread"]["in_reply_to"] and fields["to"]
                    return entry
        entry = wait(written, "local edited reply with thread headers")
        if reason:
            ui.click(later)
            assert not named(ui, when)
            schedule_button = next(n for _, name, n in ui.widgets() if name == later)
            ui.call(schedule_button, "org.a11y.atspi.Action", "DoAction", "i", (0,))
            ui.click(now)
            states = ui.call(schedule_button, "org.a11y.atspi.Accessible", "GetState")
            assert not states[0] & (1 << 10) and not named(ui, when)  # ATSPI_STATE_EXPANDED
            key(env, "-M", "ctrl", "-k", "Return", "-m", "ctrl")
            assert named(ui, message) and not has(ui, "set up outgoing mail") and not has(ui, "配置发信服务器")
            assert cli(*prefix, "outbox", "list") == []
            assert cli(*prefix, "server-drafts", "show", entry["id"])["local"]["body"].find(marker) >= 0
            shot(env, evidence, label.replace(" ", "-").lower())
        elif queued == "queued":
            activate(ui, later)
            wait(lambda: named(ui, when), "allowed scheduling menu")
            activate(ui, later)
            activate(ui, now)
        else:
            activate(ui, later)
            activate(ui, "Schedule")
        if queued:
            def queued_state():
                items = cli(*prefix, "outbox", "list")
                return len(items) == 1 and items[0]["delivery"] == queued
            wait(queued_state, label + " normal offline outbox")
        assert counts == (len(graph.requests), len(graph.tokens), len(ews.calls)), label + " unexpected provider request"
        assert not graph.submitted and not ews.sends
        app.terminate()
        app.wait(timeout=10)
        wait(lambda: not windows(env), "close native profile window")
        print("PASS", label, flush=True)

if __name__ == "__main__":
    if "--private" in sys.argv:
        desktop(script=__file__, exercise=session)
    else:
        for index in range(len(CASES)):
            os.environ["GDS_TEST_DELEGATED_COMPOSE_CASE"] = str(index)
            desktop(script=__file__, exercise=session)
