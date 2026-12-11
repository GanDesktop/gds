"""TCP tunnels used by GDS Mail's dedicated, short-lived networking workers."""
import base64 as _b64
import ipaddress as _ip
import select as _select
import socket as _socket
import ssl as _ssl
import struct as _struct
import threading as _threading


class ProxyFailure(OSError):
    mail_exit_code = 81


class ProxyAuthentication(ProxyFailure):
    mail_exit_code = 80


def _counted(sock, count):
    result = bytearray()
    while len(result) < count:
        piece = sock.recv(count - len(result))
        if not piece:
            raise ProxyFailure("Proxy closed the connection")
        result.extend(piece)
    return bytes(result)


def _socks(sock, host, port, login):
    methods = b"\x02" if login else b"\x00"
    sock.sendall(b"\x05\x01" + methods)
    selected = _counted(sock, 2)
    if selected != b"\x05" + methods:
        raise ProxyAuthentication("SOCKS proxy did not accept the authentication method")
    if login:
        user, password = [item.encode("utf-8") for item in login]
        if not (0 < len(user) <= 255 and 0 < len(password) <= 255):
            raise ProxyAuthentication("Invalid SOCKS proxy credentials")
        sock.sendall(b"\x01" + bytes([len(user)]) + user + bytes([len(password)]) + password)
        if _counted(sock, 2) != b"\x01\x00":
            raise ProxyAuthentication("SOCKS proxy rejected authentication")
    try:
        address = _ip.ip_address(host)
        target = (b"\x01" if address.version == 4 else b"\x04") + address.packed
    except ValueError:
        name = host.encode("idna")
        if not 0 < len(name) <= 255:
            raise ProxyFailure("Invalid SOCKS destination hostname")
        target = b"\x03" + bytes([len(name)]) + name
    sock.sendall(b"\x05\x01\x00" + target + _struct.pack(">H", port))
    version, reply, reserved, kind = _counted(sock, 4)
    if (version, reply, reserved) != (5, 0, 0):
        raise ProxyFailure("SOCKS proxy could not reach the requested service")
    size = {1: 4, 4: 16}.get(kind)
    if kind == 3:
        size = _counted(sock, 1)[0]
    if size is None:
        raise ProxyFailure("Invalid SOCKS proxy response")
    _counted(sock, size + 2)


def _connect_http(sock, host, port, login):
    target = (("[" + host + "]") if ":" in host else host.encode("idna").decode("ascii")) + ":" + str(port)
    if any(ord(c) < 33 or ord(c) == 127 for c in target):
        raise ProxyFailure("Invalid proxy destination")
    headers = [f"CONNECT {target} HTTP/1.1", f"Host: {target}"]
    if login:
        credentials = _b64.b64encode(":".join(login).encode("utf-8")).decode("ascii")
        headers.append("Proxy-Authorization: Basic " + credentials)
    sock.sendall(("\r\n".join(headers) + "\r\n\r\n").encode("ascii"))
    # Read exactly through the header terminator. Mail servers may already have
    # sent their greeting in the same packet as the proxy's successful reply.
    with sock.makefile("rb", buffering=0) as stream:
        line = stream.readline(8193).split(None, 2)
        if len(line) < 2 or line[0] not in (b"HTTP/1.0", b"HTTP/1.1"):
            raise ProxyFailure("Invalid HTTP proxy response")
        if line[1] == b"407":
            raise ProxyAuthentication("HTTP proxy rejected authentication")
        if not (line[1].isdigit() and 200 <= int(line[1]) < 300):
            raise ProxyFailure("HTTP proxy refused the connection")
        size = 0
        while size < 32768:
            header = stream.readline(8193)
            if header == b"\r\n":
                return
            if not header or len(header) > 8192:
                break
            size += len(header)
    raise ProxyFailure("Invalid HTTP proxy headers")


def _tls_bridge(upstream, timeout):
    """Keep proxy TLS under the mailbox's own independent TLS session."""
    peer, returned = _socket.socketpair()
    returned.settimeout(timeout)
    def forward():
        with upstream, peer:
            buffers = {peer: bytearray(), upstream: bytearray()}
            upstream.setblocking(False)
            peer.setblocking(False)
            try:
                while True:
                    readable = [s for s, other in ((peer,upstream),(upstream,peer)) if len(buffers[other]) < 131072]
                    writable = [s for s in (upstream,peer) if buffers[s]]
                    pending = upstream in readable and upstream.pending() > 0
                    ready, send, _ = _select.select(readable, writable, [], 0 if pending else None)
                    if pending and upstream not in ready:
                        ready.append(upstream)
                    for s in send:
                        try:
                            count = s.send(buffers[s])
                            del buffers[s][:count]
                        except (BlockingIOError, _ssl.SSLWantReadError, _ssl.SSLWantWriteError):
                            pass
                    for s in ready:
                        try:
                            data = s.recv(16384)
                        except (BlockingIOError, _ssl.SSLWantReadError, _ssl.SSLWantWriteError):
                            continue
                        if not data:
                            # Flush bytes already read before forwarding EOF.
                            other = peer if s is upstream else upstream
                            if buffers[other]:
                                other.settimeout(5)
                                other.sendall(buffers[other])
                            return
                        buffers[peer if s is upstream else upstream].extend(data)
            except OSError:
                pass
    _threading.Thread(target=forward, daemon=True).start()
    return returned
