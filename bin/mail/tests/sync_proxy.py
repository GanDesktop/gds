"""Fault controls for one private loopback IMAP endpoint, preserving protocol literals."""

import contextlib
import re
import socket
import threading


class Proxy:
    def __init__(self, port):
        self.port = port
        self.offline = False
        self.reject_login = False
        self.mask_idle = False
        self.closed = False
        self.idles = 0
        self.lock = threading.Lock()
        self.active = set()
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.local = self.listener.getsockname()[1]
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while not self.closed:
            try:
                downstream, _ = self.listener.accept()
            except OSError:
                break
            if self.offline:
                downstream.close()
                continue
            threading.Thread(
                target=self.connect, args=(downstream,), daemon=True
            ).start()

    def connect(self, downstream):
        with downstream, socket.create_connection(("127.0.0.1", self.port)) as upstream:
            with self.lock:
                self.active.update((downstream, upstream))

            def commands():
                try:
                    with downstream.makefile("rb") as source:
                        for line in source:
                            if (
                                re.match(rb"^[^ ]+ LOGIN ", line, re.I)
                                and self.reject_login
                            ):
                                downstream.sendall(
                                    line.split(b" ", 1)[0]
                                    + b" NO [AUTHENTICATIONFAILED] fixture sign-in required\r\n"
                                )
                            else:
                                if line.strip().upper().endswith(b" IDLE"):
                                    self.idles += 1
                                upstream.sendall(line)
                except OSError:
                    pass
                finally:
                    with contextlib.suppress(OSError):
                        upstream.shutdown(socket.SHUT_RDWR)

            thread = threading.Thread(target=commands, daemon=True)
            thread.start()
            try:
                with upstream.makefile("rb") as responses:
                    while line := responses.readline():
                        if self.mask_idle and line.upper().startswith(b"* CAPABILITY "):
                            line = re.sub(rb" IDLE(?= |\r)", b"", line, flags=re.I)
                        downstream.sendall(line)
                        literal = re.search(rb"\{([0-9]+)\}\r\n$", line)
                        if literal:
                            downstream.sendall(responses.read(int(literal[1])))
            except OSError:
                pass
            finally:
                with contextlib.suppress(OSError):
                    downstream.shutdown(socket.SHUT_RDWR)
                with self.lock:
                    self.active.difference_update((downstream, upstream))

    def disconnect(self):
        with self.lock:
            for connection in self.active:
                with contextlib.suppress(OSError):
                    connection.shutdown(socket.SHUT_RDWR)

    def close(self):
        self.closed = True
        self.disconnect()
        self.listener.close()
