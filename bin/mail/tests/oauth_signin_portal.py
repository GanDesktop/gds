"""Forward validated OpenURI requests on the fixture's private desktop bus."""
import os
import subprocess


def portal(home, validate):
    """Delegate the real OpenURI request to the private session's registered Firefox."""
    from jeepney import (
        DBusAddress,
        message_bus,
        new_error,
        new_method_return,
        new_signal,
    )
    from jeepney.io.blocking import open_dbus_connection
    from jeepney.low_level import HeaderFields, MessageType

    assert str(home.parent / "runtime") in os.environ["DBUS_SESSION_BUS_ADDRESS"]
    with open_dbus_connection() as bus:
        name = "org.freedesktop.portal.Desktop"
        assert bus.send_and_get_reply(message_bus.RequestName(name)).body == (1,)
        (home / "portal-ready").touch()
        for msg in iter(bus.receive, None):
            if msg.header.message_type != MessageType.method_call:
                continue
            method = msg.header.fields[HeaderFields.member]
            if method == "Get" and msg.body[1] == "version":
                reply = new_method_return(msg, "v", (("u", 5),))
            elif method == "GetAll":
                reply = new_method_return(msg, "a{sv}", ({"version": ("u", 5)},))
            elif method == "OpenURI":
                _, uri, options = msg.body
                validate(home, uri)
                sender = msg.header.fields[HeaderFields.sender]
                handle = options["handle_token"][1]
                path = f"/org/freedesktop/portal/desktop/request/{sender[1:].replace('.', '_')}/{handle}"
                bus.send(new_method_return(msg, "o", (path,)))
                reply = new_signal(
                    DBusAddress(path, interface="org.freedesktop.portal.Request"),
                    "Response",
                    "ua{sv}",
                    (0, {}),
                )
                reply.header.fields[HeaderFields.destination] = sender
                (home / "browser-open").touch()
                if not (home / "hold").exists():
                    subprocess.run(["gio", "open", uri], check=True, timeout=8)
            else:
                reply = new_error(msg, "org.freedesktop.DBus.Error.UnknownMethod")
            bus.send(reply)
