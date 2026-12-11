"""Resolve system or explicit proxy policy before connecting to a mail endpoint."""
import ctypes as _ct
import ctypes.util as _ctutil
import json as _json
import os as _os
import urllib.parse as _urls
import urllib.request as _web
from pathlib import Path as _Path

_network = _json.loads(_os.environ.get("GDS_MAIL_NETWORK", "{}"))
_original_connect = _socket.create_connection
_system_context = _ssl.create_default_context


def _network_context(*args, **kwargs):
    ctx = _system_context(*args, **kwargs)
    if file := _network.get("ca_file"):
        try:
            # A missing/malformed trust bundle must never fall back to an unverified connection.
            if not _Path(file).is_file() or _Path(file).stat().st_size > 8 * 1024 * 1024:
                raise ValueError
            ctx.load_verify_locations(cafile=file)
        except (ValueError, OSError):
            raise _ssl.SSLError("The additional certificate bundle could not be loaded") from None
    return ctx


def _desktop_proxy(uri):
    library = _os.environ.get("GDS_MAIL_GIO_LIBRARY") or _ctutil.find_library("gio-2.0")
    if not library:
        return None
    gio = _ct.CDLL(library)
    gio.g_proxy_resolver_get_default.restype = _ct.c_void_p
    gio.g_proxy_resolver_lookup.argtypes = [_ct.c_void_p, _ct.c_char_p, _ct.c_void_p, _ct.POINTER(_ct.c_void_p)]
    gio.g_proxy_resolver_lookup.restype = _ct.POINTER(_ct.c_char_p)
    gio.g_strfreev.argtypes = [_ct.POINTER(_ct.c_char_p)]
    gio.g_error_free.argtypes = [_ct.c_void_p]
    err = _ct.c_void_p()
    result = gio.g_proxy_resolver_lookup(gio.g_proxy_resolver_get_default(), uri.encode("ascii"), None, _ct.byref(err))
    if not result:
        if err:
            gio.g_error_free(err)
        raise ProxyFailure("The desktop proxy resolver could not select a route")
    try:
        route = result[0].decode() if result[0] else "direct://"
        return None if route == "direct://" else route
    finally:
        gio.g_strfreev(result)


def _route(host, port):
    mode = _network.get("mode", "system")
    if mode == "direct":
        return None
    if mode != "system":
        secret = _json.loads(_os.environ.get("GDS_MAIL_PROXY_LOGIN", "null"))
        return mode, _network["host"], _network["port"], (secret["user"], secret["password"]) if secret else None
    # Explicit environment proxy settings are the conventional per-session override.
    # Loopback is always direct in system mode (including browser OAuth test issuers).
    if host.lower() == "localhost":
        return None
    try:
        if _ip.ip_address(host).is_loopback:
            return None
    except ValueError:
        pass
    proxies = _web.getproxies_environment()
    if _web.proxy_bypass_environment(host, proxies) or _web.proxy_bypass_environment(host + ":" + str(port), proxies):
        return None
    uri = proxies.get("https") or proxies.get("all") or proxies.get("http")
    if not uri:
        destination = ("[" + host + "]") if ":" in host else host.encode("idna").decode()
        uri = _desktop_proxy("https://" + destination + ":" + str(port) + "/")
    if not uri:
        return None
    try:
        parsed = _urls.urlsplit(uri if "://" in uri else "http://" + uri)
        kind = {"http":"http","https":"https","socks":"socks5","socks5":"socks5","socks5h":"socks5"}[parsed.scheme]
        if not parsed.hostname or parsed.query or parsed.fragment or parsed.path not in ("", "/"):
            raise ValueError
        login = None if parsed.username is None else (_urls.unquote(parsed.username), _urls.unquote(parsed.password or ""))
        return kind, parsed.hostname, parsed.port or {"http":80,"https":443,"socks5":1080}[kind], login
    except (KeyError, ValueError, UnicodeError):
        raise ProxyFailure("The configured system proxy is invalid or unsupported") from None


def _network_connect(address, timeout=_socket._GLOBAL_DEFAULT_TIMEOUT, source_address=None, **options):
    host, port = address
    route = _route(host, port)
    if route is None:
        return _original_connect(address, timeout, source_address, **options)
    mode, proxy, proxy_port, login = route
    def local(name):
        if name.lower() == "localhost":
            return True
        try:
            return _ip.ip_address(name).is_loopback
        except ValueError:
            return False
    if local(host) and not local(proxy):
        raise ProxyFailure("A loopback destination requires a loopback proxy")
    sock = _original_connect((proxy, proxy_port), timeout, source_address, **options)
    try:
        if mode == "https":
            sock = _network_context().wrap_socket(sock, server_hostname=proxy)
        if mode == "socks5":
            _socks(sock, host, port, login)
        else:
            _connect_http(sock, host, port, login)
        if mode == "https":
            sock = _tls_bridge(sock, sock.gettimeout())
        return sock
    except BaseException:
        sock.close()
        raise


_socket.create_connection = _network_connect
_ssl.create_default_context = _network_context
_ssl._create_default_https_context = _network_context
