#!/usr/bin/env python3
"""Test the reTerminal over its USB-serial port: simulated button presses and
the log (runs in the Docker image, which has pyserial; see `make press`).

  console.py --port P press BUTTON [--secs N]  reset the chip and press BUTTON as
                                             the waking button, then the log
                                             until the device sleeps
  console.py --port P send BUTTON [--secs N]  press BUTTON now (device awake);
                                             --when TEXT: once a log line has TEXT;
                                             BUTTON "a;b": a, then b a second later
  console.py --port P settings FILE [--reset] wait for the device to wake (its timer,
                                             or a button; --reset: reset the chip, which
                                             wakes it at once), send FILE as its
                                             settings, the log until it sleeps
  console.py --port P log [--secs N]           the log, no reset

BUTTON: green, next, previous (right, left), "hold green", "hold next".
Opening the port resets nothing (DTR/RTS are changed in a safe order).
"""
import argparse
import sys
import time

import serial


def open_port(name):
    # opened with DTR and RTS both on (the auto-reset circuit does nothing
    # then), RTS goes off first: RTS on alone would pull EN low, a reset
    s = serial.Serial()
    s.port, s.baudrate, s.timeout = name, 115200, 0.2
    s.open()
    s.rts = False  # EN high: running
    s.dtr = False  # GPIO0 high: a reset boots the firmware, not the ROM loader
    return s


def reset(s):
    s.dtr = False
    s.rts = True  # EN low
    time.sleep(0.15)
    s.rts = False


def lines(s, secs):
    """The log's lines for `secs` seconds."""
    end, buf = time.time() + secs, b""
    while time.time() < end:
        buf += s.read(256)
        while b"\n" in buf:
            line, buf = buf.split(b"\n", 1)
            yield line.decode("utf-8", "replace").rstrip("\r")


def settings_lines(data):
    """The file as the firmware takes it (core settings_upload::lines)."""
    out = ["settings begin"]
    out += ["settings data " + data[i:i + 48].hex() for i in range(0, len(data), 48)]
    out.append(f"settings end {len(data)}")
    return out


def lines_until_sleep(s, secs, start):
    for line in lines(s, secs):
        show(line, start)
        yield line
        if "deep sleep for" in line:
            return


def show(line, start):
    print(f"[{time.time() - start:6.1f}] {line}", flush=True)


def follow(s, secs, start, until=None):
    for line in lines(s, secs):
        show(line, start)
        if until and until in line:
            return True
    return False


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", required=True)
    ap.add_argument("what", choices=["press", "send", "settings", "log"])
    ap.add_argument("button", nargs="?", default="")
    ap.add_argument("--secs", type=float, default=None)
    ap.add_argument("--when", default=None, help="send once a log line contains this")
    ap.add_argument("--reset", action="store_true", help="settings: reset the chip instead of waiting for a wake")
    a = ap.parse_args()
    s, start = open_port(a.port), time.time()
    if a.what == "press":
        reset(s)
        # the firmware says when it listens (the first seconds after a reset)
        if not follow(s, 15, start, until="serial: type a button"):
            sys.exit("the device did not offer the serial window after the reset")
        s.write((a.button + "\n").encode())
        show(f">>> {a.button}", start)
        follow(s, a.secs or 300, start, until="deep sleep for")
    elif a.what == "settings":
        text = open(a.button, encoding="utf-8").read()
        if a.reset:
            # a reset wakes it at once; after a reset it listens for settings
            reset(s)
        else:
            # the chip hears nothing in deep sleep, so wait for a wake
            show("waiting for the device to wake (its next timer wake, or press a button on it)", start)
        if not follow(s, a.secs or 24 * 3600, start, until="serial: ready"):
            sys.exit("the device did not wake")
        lines = settings_lines(text.encode())
        for line in lines:
            s.write((line + "\n").encode())
            s.flush()
            time.sleep(0.01)  # the device's buffer is small
        show(f">>> {a.button}: {len(text.encode())} bytes in {len(lines)} lines", start)
        stored = refused = False
        for line in lines_until_sleep(s, a.secs or 300, start):
            stored |= "serial: settings stored" in line
            refused |= "settings refused" in line or "settings not stored" in line
        if refused or not stored:
            sys.exit("the settings were not stored (see the log above)")
    elif a.what == "send":
        if a.when and not follow(s, a.secs or 300, start, until=a.when):
            sys.exit(f"no log line with {a.when!r}")
        for i, button in enumerate(b.strip() for b in a.button.split(";")):
            if i:
                follow(s, 1, start)
            s.write((button + "\n").encode())
            show(f">>> {button}", start)
        follow(s, a.secs or 60, start)
    else:
        follow(s, a.secs or 60, start)


if __name__ == "__main__":
    main()
