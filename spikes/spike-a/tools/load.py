#!/usr/bin/env python3
"""Spike A: communication load generator (PC side).

Drives the load scenarios of docs/spikes/spike-a-wasm-esp32s3.md §6 against
the firmware in spikes/spike-a/firmware:

  S1  python3 load.py s1 --wifi 192.168.1.50
  S2  python3 load.py s2 --eth 192.168.7.2
  S3  python3 load.py s3 --usb /dev/ttyACM0        (Windows: --usb COM5, needs pyserial)
  S4  python3 load.py s4 --wifi 192.168.1.50 --eth 192.168.7.2 --usb /dev/ttyACM0

S1 also runs a ping flood against the WiFi address (`ping -f` needs root on
Linux; without root a 10 ms interval is used). S5 needs no PC load: type
`scen S5` on the board's console.

Only the standard library is required (plus pyserial on Windows).
"""

import argparse
import os
import platform
import socket
import subprocess
import sys
import threading
import time

CHUNK = 1460
counters = {}
lock = threading.Lock()
stop = threading.Event()


def count(name, n):
    with lock:
        counters[name] = counters.get(name, 0) + n


def tcp_send(host):
    """Sustained upload to the sink port (5001)."""
    name = f"tcp->{host}:5001"
    buf = b"\xaa" * CHUNK
    while not stop.is_set():
        try:
            with socket.create_connection((host, 5001), timeout=5) as s:
                s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                while not stop.is_set():
                    s.sendall(buf)
                    count(name, len(buf))
        except OSError as e:
            print(f"{name}: {e}; retrying in 1 s")
            time.sleep(1)


def tcp_recv(host):
    """Sustained download from the source port (5002)."""
    name = f"tcp<-{host}:5002"
    while not stop.is_set():
        try:
            with socket.create_connection((host, 5002), timeout=5) as s:
                while not stop.is_set():
                    data = s.recv(65536)
                    if not data:
                        break
                    count(name, len(data))
        except OSError as e:
            print(f"{name}: {e}; retrying in 1 s")
            time.sleep(1)


def ping_flood(host):
    if platform.system() == "Windows":
        cmd = ["ping", "-t", "-l", "1000", host]
    elif hasattr(os, "geteuid") and os.geteuid() == 0:
        cmd = ["ping", "-f", "-s", "1000", host]
    else:
        print("ping: not root, using a 10 ms interval instead of -f")
        cmd = ["ping", "-i", "0.01", "-s", "1000", host]
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    stop.wait()
    proc.terminate()


def open_serial(port):
    try:
        import serial  # pyserial

        s = serial.Serial(port, 115200, timeout=0.1, write_timeout=1)
        return s.write, lambda: s.read(4096)
    except ImportError:
        if platform.system() == "Windows":
            sys.exit("--usb on Windows needs pyserial: pip install pyserial")
        import termios
        import tty

        fd = os.open(port, os.O_RDWR | os.O_NOCTTY)
        tty.setraw(fd)
        attrs = termios.tcgetattr(fd)
        attrs[6][termios.VMIN] = 0
        attrs[6][termios.VTIME] = 1
        termios.tcsetattr(fd, termios.TCSANOW, attrs)
        return (lambda b: os.write(fd, b)), (lambda: os.read(fd, 4096))


def usb_echo(port):
    """Sustained bidirectional USB-CDC traffic: the board echoes what it receives."""
    write, read = open_serial(port)
    name = f"usb {port}"
    buf = bytes(range(256)) * 2

    def reader():
        while not stop.is_set():
            data = read()
            if data:
                count(name + " rx", len(data))

    threading.Thread(target=reader, daemon=True).start()
    while not stop.is_set():
        try:
            n = write(buf)
            count(name + " tx", n or 0)
        except OSError as e:
            print(f"{name}: {e}")
            time.sleep(1)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("scenario", choices=["s1", "s2", "s3", "s4"])
    ap.add_argument("--wifi", help="board IP on WiFi (S1, S4)")
    ap.add_argument("--eth", help="board IP on Ethernet/W5500 (S2, S4)")
    ap.add_argument("--usb", help="serial port of the board's native USB connector (S3, S4)")
    ap.add_argument("--seconds", type=float, default=0, help="stop after this many seconds (default: Ctrl-C)")
    a = ap.parse_args()

    need = {"s1": ["wifi"], "s2": ["eth"], "s3": ["usb"], "s4": ["wifi", "eth", "usb"]}[a.scenario]
    missing = [f"--{n}" for n in need if not getattr(a, n)]
    if missing:
        ap.error(f"{a.scenario.upper()} needs {' '.join(missing)}")

    jobs = []
    if "wifi" in need:
        jobs += [(tcp_send, a.wifi), (tcp_recv, a.wifi), (ping_flood, a.wifi)]
    if "eth" in need:
        jobs += [(tcp_send, a.eth), (tcp_recv, a.eth)]
    if "usb" in need:
        jobs += [(usb_echo, a.usb)]
    for fn, arg in jobs:
        threading.Thread(target=fn, args=(arg,), daemon=True).start()

    print(f"{a.scenario.upper()} running. Type `scen {a.scenario.upper()}` on the board console. Ctrl-C to stop.")
    start = last = time.time()
    snapshot = {}
    try:
        while not a.seconds or time.time() - start < a.seconds:
            time.sleep(5)
            now = time.time()
            with lock:
                current = dict(counters)
            rates = [
                f"{k}: {(v - snapshot.get(k, 0)) * 8 / (now - last) / 1e6:.2f} Mbit/s" for k, v in sorted(current.items())
            ]
            print(" | ".join(rates) or "no traffic yet")
            snapshot, last = current, now
    except KeyboardInterrupt:
        pass
    stop.set()


if __name__ == "__main__":
    main()
