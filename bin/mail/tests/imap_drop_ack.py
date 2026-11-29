"""Private TCP relay used to lose exactly one tagged COPY acknowledgement in IMAP tests."""
import contextlib
import re
import select
import socket
import socketserver
import threading


@contextlib.contextmanager
def drop_one_copy_reply(upstream_port):
    armed = threading.Event()
    dropped = threading.Event()

    class Relay(socketserver.BaseRequestHandler):
        def handle(self):
            with socket.create_connection(("127.0.0.1", upstream_port), timeout=5) as upstream:
                tag = None
                withheld = b""
                control = b""
                try:
                    while True:
                        ready, _, _ = select.select([self.request, upstream], [], [], 15)
                        if not ready:
                            return
                        for current in ready:
                            data = current.recv(65536)
                            if not data:
                                return
                            if current is self.request:
                                if armed.is_set() and tag is None:
                                    control = (control + data)[-2048:]
                                    command = re.search(rb"(?:^|\r\n)([A-Za-z0-9]+) UID COPY ", control, re.I)
                                    if command:
                                        tag = command[1]
                                        armed.clear()
                                upstream.sendall(data)
                            elif tag is not None:
                                withheld += data
                                if re.search(rb"(?:^|\r\n)" + re.escape(tag) + rb" OK\b[^\r\n]*\r\n", withheld, re.I):
                                    dropped.set()
                                    return
                            else:
                                self.request.sendall(data)
                except (ConnectionError, OSError):
                    return

    class Listener(socketserver.ThreadingTCPServer):
        daemon_threads = True

    with Listener(("127.0.0.1", 0), Relay) as listener:
        thread = threading.Thread(target=listener.serve_forever, daemon=True)
        thread.start()
        try:
            yield listener.server_address[1], armed, dropped
        finally:
            listener.shutdown()
            thread.join(timeout=5)
