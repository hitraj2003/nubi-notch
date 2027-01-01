"""Lets xtool in Ubuntu reach the iPhone through Apple's own service on Windows, so the iPhone stays usable in Windows.

In Ubuntu:  python3 usb_bridge.py    listens on 127.0.0.1:27015, inside Ubuntu only
            USBMUXD_SOCKET_ADDRESS=127.0.0.1:27015 xtool devices
For every connection it starts itself with the Windows Python ("pipe"), which talks to the service.
"""
import glob
import os
import socket
import subprocess
import sys
import threading

ADDRESS = ("127.0.0.1", 27015)
WINDOWS_PYTHON = next(iter(sorted(glob.glob("/mnt/c/Users/*/AppData/Local/Programs/Python/Python3*/python.exe"), reverse=True)), "python.exe")


def pipe():
    import msvcrt

    for fd in (0, 1):
        msvcrt.setmode(fd, os.O_BINARY)
    s = socket.create_connection(ADDRESS, 5)
    s.settimeout(None)

    def up():
        while data := os.read(0, 65536):
            s.sendall(data)
        os._exit(0)

    threading.Thread(target=up, daemon=True).start()
    while data := s.recv(65536):
        while data:
            data = data[os.write(1, data):]
    os._exit(0)


def handle(client):
    script = subprocess.check_output(["wslpath", "-w", os.path.abspath(__file__)], text=True).strip()
    p = subprocess.Popen([WINDOWS_PYTHON, "-u", script, "pipe"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)

    def up():
        try:
            while data := client.recv(65536):
                p.stdin.write(data)
        except OSError:
            pass
        p.stdin.close()

    threading.Thread(target=up, daemon=True).start()
    try:
        while data := p.stdout.read(65536):
            client.sendall(data)
    except OSError:
        pass
    client.close()
    p.kill()
    p.wait()


if sys.argv[1:] == ["pipe"]:
    pipe()
else:
    server = socket.create_server(ADDRESS)
    while True:
        threading.Thread(target=handle, args=(server.accept()[0],), daemon=True).start()
