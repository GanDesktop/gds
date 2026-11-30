"""File the selected Inbox message with the normal A shortcut on a private Wayland desktop."""
import json
import os
from pathlib import Path
import subprocess
import time

from desktop_open import wait, windows
from gmail_archive import ALL, OFFSET, original, local_server, peer
from workspace_settings import main as private_desktop


def session(root, binary):
    runtime = root / "runtime"
    env = dict(os.environ)
    assert env["XDG_RUNTIME_DIR"] == str(runtime) and str(runtime) in env["DBUS_SESSION_BUS_ADDRESS"]
    (root / "sway.conf").write_text("output * mode 1100x740\ndefault_border none\n")
    processes = []

    def start(args, config, **kwargs):
        process = subprocess.Popen(args, env=config, **kwargs)
        processes.append(process)
        return process

    with (root / "gui.log").open("w") as log:
        try:
            start(["sway", "-c", root / "sway.conf"], env, stdout=log, stderr=log)
            env["WAYLAND_DISPLAY"] = wait(lambda: next((p.name for p in runtime.glob("wayland-*") if p.is_socket()), None),
                                          "private Wayland")
            env["SWAYSOCK"] = str(wait(lambda: next(runtime.glob("sway-ipc*.sock"), None), "private compositor"))
            pointer = start([env["GDS_MAIL_TEST_POINTER"]], env, stdin=subprocess.PIPE, text=True)
            start(["wtype", "-s", "3600000"], env)
            with local_server(False) as (config, ports, _), peer(config, ports["imap"]) as (port, state, authenticated):
                config.update(WAYLAND_DISPLAY=env["WAYLAND_DISPLAY"], SWAYSOCK=env["SWAYSOCK"], GDS_MAIL_IMAP_PORT=str(port))
                def cli(*args):
                    return json.loads(subprocess.check_output([binary, *args], env=config))
                cli("folders")
                cli("headers")
                app = start([binary, "--new-instance"], config, stdout=log, stderr=log)
                wait(lambda: any(pid == app.pid for _,pid in windows(config)), "mail window")
                time.sleep(1.2)
                for press in (1, 0):
                    pointer.stdin.write(f"310 154 {press}\n")
                    pointer.stdin.flush()
                    time.sleep(.16)
                subprocess.run(["wtype", "-k", "a"], env=config, check=True)
                wait(lambda: len(state["changes"]) == 1, "archive from native mail window")
                def applied():
                    return next((x for x in cli("actions", "list") if x["state"] == "applied" and x["target"] == ALL), None)
                item = wait(applied, "confirmed persistent Gmail archive")
                assert item["folder"] == "INBOX" and item["uid"] == state["changes"][0]
                number = item["uid"]
                assert item["target_uid"] == number + OFFSET[ALL]
                with authenticated() as observer:
                    observer.select(f'"{ALL}"', readonly=True)
                    rows = observer.uid("FETCH", str(item["target_uid"]), "(UID BODY.PEEK[])")[1]
                    assert [r[1] for r in rows if isinstance(r, tuple)] == [original(number)]
                    observer.select("INBOX", readonly=True)
                    assert not any(isinstance(r,tuple) for r in observer.uid("FETCH",str(number),"(UID BODY.PEEK[])")[1])
                if destination := env.get("GDS_MAIL_TEST_ARTIFACT_DIR"):
                    subprocess.run(["grim", Path(destination) / "gmail-archived.png"], env=config, check=True)
                print(f"PASS native A shortcut archived Inbox UID {number}; All Mail UID {item['target_uid']} retains exact bytes.")
        finally:
            for process in reversed(processes):
                if process.poll() is None:
                    process.terminate()
                    process.wait(timeout=8)


if __name__ == "__main__":
    private_desktop(__file__, session)
