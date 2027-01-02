#!/usr/bin/env python3
"""A pretend LensFace watch, for trying LensFlash without the hardware.

Serve the watch's web API with canned chats, skills and scripts:

    python3 Tests/fake-watch.py [--port 8099] [--bonjour] [--decline]

In LensFlash choose "Add by Address" and give 127.0.0.1:8099 (or pass --bonjour to be found on
the network; that uses the system's dns-sd tool). Pairing is accepted by itself two seconds
after it is asked for, as if the watch's right button had been pressed. Its screen shows two
eyes that look from side to side and blink; --asleep switches the screen off, and --old leaves
out what older firmware lacks (the screen, the log, questions typed on the Mac, touches and button presses
from the iPhone, and firmware over Wi-Fi). To pair without
touching the window, start the app with the address:

    LensFlash.app/Contents/MacOS/LensFlash -pairWith 127.0.0.1:8099

For the iPhone app, --mac PORT also stands in for LensFlash on a Mac, as far as an iPhone sees
it: it answers /v1/phone/… on that port, lets an iPhone that asks pair two seconds later (one
whose name contains "deny-me" is declined), and hands it this pretend watch's pairing. It runs no
commands. With --bonjour it is announced as "Pretend Mac"; or start the app with its address:

    python3 Tests/fake-watch.py --pair 127.0.0.1:9:$(printf 'a%.0s' {1..64}) --mac 47900
    xcrun simctl launch booted com.syousif.LensFace -pairWithMac 127.0.0.1:47900

Once paired, ask the Mac to run a command the way the watch's agent would:

    python3 Tests/fake-watch.py --run "ls ~/Desktop"
    python3 Tests/fake-watch.py --run "touch ~/Desktop/hello.txt" --write --reason "You asked for a file"

The pairing (where the Mac listens, and the token) is kept in a small state file, so --run
works from another terminal while the server is running, or after it has stopped.
Only the Python standard library is used.
"""
import argparse
import json
import math
import os
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zlib
from http.server import BaseHTTPRequestHandler, HTTPServer

WATCH_ID = "a1b2c3d4e5f6"
VERSION = "0.9.0-fake"


SIDE = 466


def screen_frame(now, white=(255, 255, 255)):
    """The screen as /api/screen sends it: black, with two white eyes that drift and blink.
    The eyes take another colour for a moment after a touch or a button press sent to /api/input."""
    look = int(36 * math.sin(now * 1.6))
    lift = int(10 * math.sin(now * 0.9))
    # A blink every four seconds, a fifth of a second long.
    blink = now % 4.0
    half_height = 4 if blink < 0.2 else 50
    half_width = 40
    middle = SIDE // 2 + lift
    centres = (SIDE // 2 - 90 + look, SIDE // 2 + 90 + look)
    runs = []

    def put(count, colour):
        if runs and runs[-1][1] == colour:
            count += runs[-1][0]
            runs.pop()
        while count > 65535:
            runs.append((65535, colour))
            count -= 65535
        if count:
            runs.append((count, colour))

    black, blue = (0, 0, 0), (45, 125, 245)
    for y in range(SIDE):
        dy = y - middle
        if abs(dy) > half_height:
            put(SIDE, black)
            continue
        # An ellipse: the eye is as wide at this row as its height allows.
        reach = int(half_width * math.sqrt(1 - (dy / half_height) ** 2))
        x = 0
        for centre in centres:
            put(centre - reach - x, black)
            if half_height > 10 and 14 <= dy <= 36:
                put(reach - 14, white)
                put(28, blue)
                put(reach - 14 + 1, white)
            else:
                put(2 * reach + 1, white)
            x = centre + reach + 1
        put(SIDE - x, black)
    body = b"LFS1" + struct.pack("<HH", SIDE, SIDE)
    return body + b"".join(struct.pack("<HBBB", count, *colour) for count, colour in runs)


def icon_png(seed):
    """A 96 by 96 PNG as the watch keeps for a script: a disc on a dark square, coloured by `seed`."""
    tint = [80 + (sum(seed.encode()) * k) % 176 for k in (3, 7, 13)]
    rows = b""
    for y in range(96):
        rows += b"\0" + b"".join(bytes(tint if (x - 48) ** 2 + (y - 48) ** 2 < 30 ** 2 else (18, 20, 34)) for x in range(96))
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 96, 96, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


def pairing_code(token):
    """FNV-1a (32 bit) of the token, modulo 10000: the code both ends show."""
    value = 0x811C9DC5
    for byte in token.encode():
        value = ((value ^ byte) * 0x01000193) & 0xFFFFFFFF
    return "%04d" % (value % 10000)


def host_of(name):
    """The host name the watch answers to: letters and digits in lower case, dashes between."""
    words = "".join(c.lower() if c.isascii() and c.isalnum() else " " for c in name).split()
    return "-".join(words) or "lensface"


class Watch:
    def __init__(self, state_file, decline, asleep=False, old=False):
        self.state_file = state_file
        self.decline = decline
        self.asleep = asleep
        self.old = old
        self.version = VERSION
        self.frames = 0
        self.started = time.time()
        self.asked = None       # {"text", "at"}: a question typed on the Mac, being answered
        self.lines = ["boot: LensFace %s" % VERSION, "wifi: joined Pretend Wi-Fi", "web: listening on port 80"]
        self.name = "LensFace (pretend)"
        self.config = {"brightness": 0.8, "volume": 0.8, "cBg": "#000000"}
        self.paired = None      # {"name", "host", "port", "token"}
        self.asking = None      # the same, plus "at"
        self.declined = None    # the token that was turned down
        if os.path.exists(state_file):
            with open(state_file) as file:
                self.paired = json.load(file).get("paired")
        now = int(time.time())
        self.chats = {
            str(now - 86400): [
                {"t": now - 86400, "q": "what's the weather like", "a": "Clear and cold, around three degrees.", "tools": ["Searching: weather"]},
                {"t": now - 86390, "q": "and tomorrow", "a": "Light snow in the afternoon.", "tools": []},
                {"t": now - 86300, "q": "what's on my desktop", "a": "Two folders and a screenshot.", "tools": ["mac: ls ~/Desktop"]},
            ],
            str(now - 3600): [
                {"t": now - 3600, "q": "set a timer for ten minutes", "a": "Ten minutes, starting now.", "tools": ["timer: 600"]},
            ],
        }
        self.skills = {
            "timer": {"description": "Start, stop and read timers.", "instructions": "Use the timer tool.", "builtin": True},
            "coffee": {"description": "Brew ratios for pour-over coffee.", "instructions": "Use 60 g of coffee per litre.\nBloom for 30 seconds.", "builtin": False},
        }
        self.scripts = {
            "blink": {"description": "Blink the screen.", "code": "loop {\n    screen.fill(255, 255, 255);\n    sleep(500);\n    screen.fill(0, 0, 0);\n    sleep(500);\n}\n"},
        }
        self.icons = {"blink": icon_png("blink")}
        self.drawing = {}       # script name -> when its icon is done
        self.running = None
        self.error = None
        self.log = []
        self.input = None       # (colour, when): the last touch or button press sent to /api/input

    def save(self):
        with open(self.state_file, "w") as file:
            json.dump({"paired": self.paired}, file)
        os.chmod(self.state_file, 0o600)

    def tint(self):
        """The colour of the eyes: white, or the colour of an input of the last second and a half."""
        if self.input and time.time() - self.input[1] < 1.5:
            return self.input[0]
        return (255, 255, 255)

    def note(self, line):
        self.lines = (self.lines + ["%7.1f %s" % (time.time() - self.started, line)])[-200:]

    def settle(self):
        """Presses the button two seconds after a pairing was asked for, and answers a question
        two seconds after it was typed."""
        if self.asked and time.time() - self.asked["at"] >= 2:
            asked, self.asked = self.asked, None
            now = int(time.time())
            newest = max(self.chats, key=int) if self.chats else None
            # A question soon after the last one carries the chat on; a later one starts another.
            key = newest if newest and now - self.chats[newest][-1]["t"] < 300 else str(now)
            self.chats.setdefault(key, []).append(
                {"t": now, "q": asked["text"], "a": "You typed: %s. I am only a pretend watch." % asked["text"], "tools": ["Thinking"]})
            self.note("chat: answered")
        if self.asking and time.time() - self.asking["at"] >= 2:
            asking, self.asking = self.asking, None
            if self.decline:
                self.declined = asking["token"]
                print("declined the pairing")
            else:
                self.paired = {key: asking[key] for key in ("name", "host", "port", "token")}
                self.save()
                print("paired with %(name)s at %(host)s:%(port)s" % self.paired)


class Handler(BaseHTTPRequestHandler):
    watch = None

    def log_message(self, format, *args):
        # The screen is asked for several times a second; its lines would bury the others.
        if "/api/screen" not in format % args:
            print("  " + format % args)

    def answer(self, body, status=200):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def send(self, data, kind):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def fail(self, status, message):
        self.answer({"ok": False, "error": message}, status)

    def token(self):
        header = self.headers.get("Authorization", "")
        return header[7:].strip() if header.lower().startswith("bearer ") else None

    def authorised(self):
        paired = self.watch.paired
        if paired and self.token() == paired["token"]:
            return True
        self.fail(401, "This Mac is not paired with the watch")
        return False

    def body(self):
        length = int(self.headers.get("Content-Length", "0"))
        try:
            return json.loads(self.rfile.read(length) or b"{}")
        except ValueError:
            return {}

    def do_GET(self):
        watch = self.watch
        watch.settle()
        url = urllib.parse.urlsplit(self.path)
        query = dict(urllib.parse.parse_qsl(url.query))
        if url.path == "/":
            page = b"<h1>LensFace (pretend)</h1><p>This stands in for the watch's setup page.</p>"
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(page)))
            self.end_headers()
            self.wfile.write(page)
        elif url.path == "/api/state":
            self.answer({
                "config": watch.config,
                "device": {
                    "id": WATCH_ID, "name": watch.name, "host": host_of(watch.name) + ".local", "version": watch.version, "free_heap": 123456,
                    "net": {"sta_ssid": "Pretend Wi-Fi", "sta_ip": "127.0.0.1", "ap": False},
                    "power": {"asleep": watch.asleep, "now": None, "last_sleep": None},
                    "has_key": True, "models": {"chat": "some/model"}, "update": {"available": False},
                    "mac": {"paired": watch.paired is not None, "name": watch.paired["name"] if watch.paired else ""},
                },
            })
        elif url.path == "/api/pair":
            token = self.token()
            if watch.asking and token == watch.asking["token"]:
                state = "waiting"
            elif watch.paired and token == watch.paired["token"]:
                state = "paired"
            elif token and token == watch.declined:
                state = "declined"
            else:
                state = "none"
            self.answer({"ok": True, "state": state})
        elif not self.authorised():
            return
        elif url.path == "/api/screen" and not watch.old:
            if watch.asleep:
                return self.answer({"error": "asleep"}, 409)
            self.send(screen_frame(time.time() - watch.started, watch.tint()), "application/octet-stream")
            watch.frames += 1
            if watch.frames % 20 == 0:
                print("  %d screens sent, %.1f s after starting" % (watch.frames, time.time() - watch.started))
        elif url.path == "/api/log" and not watch.old:
            self.send(("\n".join(watch.lines) + "\n").encode(), "text/plain; charset=utf-8")
        elif url.path == "/api/chats":
            chats = [{"id": key, "at": int(key), "title": turns[0]["q"], "turns": len(turns), "bytes": len(json.dumps(turns))}
                     for key, turns in watch.chats.items()]
            self.answer({"ok": True, "chats": sorted(chats, key=lambda chat: -chat["at"])})
        elif url.path == "/api/chat":
            turns = watch.chats.get(query.get("id", ""))
            if turns is None:
                return self.fail(404, "No such chat")
            self.answer({"ok": True, "id": query["id"], "turns": turns})
        elif url.path == "/api/skills":
            self.answer({"ok": True, "skills": [
                {"name": name, "description": skill["description"], "builtin": skill["builtin"], "bytes": len(skill["instructions"])}
                for name, skill in sorted(watch.skills.items())]})
        elif url.path == "/api/skill":
            skill = watch.skills.get(query.get("name", ""))
            if skill is None:
                return self.fail(404, "No such skill")
            self.answer(dict(skill, ok=True, name=query["name"]))
        elif url.path == "/api/scripts":
            if watch.running:
                watch.log = (watch.log + ["tick %d" % int(time.time())])[-20:]
            # an icon asked for is "drawn" three seconds later
            for name, due in list(watch.drawing.items()):
                if time.time() >= due:
                    del watch.drawing[name]
                    if name in watch.scripts:
                        watch.icons[name] = icon_png(name + str(due))
            self.answer({"ok": True, "scripts": [
                {"name": name, "description": script["description"], "bytes": len(script["code"]), "icon": len(watch.icons.get(name, b""))}
                for name, script in sorted(watch.scripts.items())],
                "running": watch.running, "error": watch.error, "log": watch.log,
                "icons": {"model": not watch.old, "drawing": sorted(watch.drawing), "error": None}})
        elif url.path == "/api/script/icon":
            icon = watch.icons.get(query.get("name", ""))
            if icon is None:
                return self.fail(404, "That script has no icon")
            self.send(icon, "image/png")
        elif url.path == "/api/script":
            script = watch.scripts.get(query.get("name", ""))
            if script is None:
                return self.fail(404, "No such script")
            self.answer(dict(script, ok=True, name=query["name"]))
        else:
            self.fail(404, "No such address")

    def do_POST(self):
        watch = self.watch
        watch.settle()
        path = urllib.parse.urlsplit(self.path).path
        if path == "/api/firmware" and not watch.old:
            # The body is the image itself, not JSON. It is read whole before anything is answered.
            length = int(self.headers.get("Content-Length", "0"))
            image = self.rfile.read(length)
            if not self.authorised():
                return
            if watch.asked:
                return self.fail(400, "Busy: end the chat or the timer first")
            if length < 1024 or len(image) != length or image[0] != 0xE9:
                return self.fail(400, "The image is not a LensFace firmware image")
            watch.version = "0.9.1-fake"
            watch.note("update: installed %d bytes over Wi-Fi; restarting" % length)
            print("installed %d bytes of firmware; now version %s" % (length, watch.version))
            return self.answer({"ok": True})
        body = self.body()
        if path == "/api/pair":
            if not all(body.get(key) for key in ("name", "host", "port", "token")):
                return self.fail(400, "Pairing needs a name, host, port and token")
            watch.asking = dict(body, at=time.time())
            code = pairing_code(body["token"])
            print("pairing asked by %s at %s:%s; the screen shows %s" % (body["name"], body["host"], body["port"], code))
            return self.answer({"ok": True, "code": code})
        if path == "/api/config":
            watch.config.update(body)
            tried = "try" in urllib.parse.urlsplit(self.path).query
            print("%s %s" % ("showing" if tried else "saved", json.dumps(body, sort_keys=True)))
            return self.answer({"ok": True})
        if path == "/api/name" and not watch.old:
            name = str(body.get("name", "")).strip() or "LensFace (pretend)"
            if len(name.encode()) > 32 or "." in name:
                return self.fail(400, "The name must be 1 to 32 characters, with no dot in it")
            watch.name = name
            print("renamed to %s, at %s.local" % (name, host_of(name)))
            return self.answer({"ok": True, "name": name, "host": host_of(name) + ".local"})
        if path == "/api/action":
            if "sleep" in body:
                watch.asleep = bool(body["sleep"])
                print("asleep" if watch.asleep else "awake")
            return self.answer({"ok": True})
        if not self.authorised():
            return
        name = str(body.get("name", ""))
        if path == "/api/mac/hello":
            watch.paired.update({key: body[key] for key in ("name", "host", "port") if key in body})
            watch.save()
            print("the Mac says it is at %(host)s:%(port)s" % watch.paired)
        elif path == "/api/unpair":
            watch.paired = None
            watch.save()
            print("unpaired")
        elif path == "/api/ask" and not watch.old:
            text = str(body.get("text", "")).strip()
            if not text:
                return self.fail(400, "Nothing was asked")
            if watch.asked:
                return self.answer({"error": "busy"}, 409)
            watch.asked = {"text": text, "at": time.time()}
            watch.note("chat: asked from the Mac: " + text)
        elif path == "/api/input" and not watch.old:
            button, touch = body.get("button", ""), body.get("touch", [])
            if button and button not in ("left", "right", "hold"):
                return self.fail(400, "The button is left, right or hold")
            if len(touch) > 64 or any(len(point) != 3 for point in touch):
                return self.fail(400, "A touch is at most 64 points of x, y and milliseconds")
            if watch.asleep:
                # a press only wakes a sleeping watch, and its touch screen is off
                if button:
                    watch.asleep = False
                    print("woken by the %s button" % button)
            elif button:
                watch.input = ({"left": (120, 255, 140), "right": (255, 170, 60), "hold": (120, 200, 255)}[button], time.time())
                print("button: " + button)
                if button == "left":
                    watch.asleep = True
            elif touch:
                watch.input = ((255, 120, 200), time.time())
                print("touch: %d points over %d ms, from %s to %s" % (len(touch), touch[-1][2], touch[0][:2], touch[-1][:2]))
        elif path == "/api/chat/remove":
            if watch.chats.pop(str(body.get("id", "")), None) is None:
                return self.fail(404, "No such chat")
        elif path == "/api/skill":
            if not (0 < len(name) <= 24 and all(c.islower() and c.isalnum() and c.isascii() or c == "-" for c in name)):
                return self.fail(400, "A skill's name is lowercase letters, digits and dashes, at most 24")
            if watch.skills.get(name, {}).get("builtin"):
                return self.fail(400, "Built-in skills cannot be changed")
            watch.skills[name] = {"description": body.get("description", ""), "instructions": body.get("instructions", ""), "builtin": False}
        elif path == "/api/skill/remove":
            if watch.skills.get(name, {}).get("builtin"):
                return self.fail(400, "Built-in skills cannot be removed")
            if watch.skills.pop(name, None) is None:
                return self.fail(404, "No such skill")
        elif path == "/api/script":
            code = body.get("code", "")
            if not name:
                return self.fail(400, "A script needs a name")
            if code.count("{") != code.count("}"):
                line = len(code.splitlines()) or 1
                return self.fail(400, "Compile error: open brace is never closed (line %d, position 1)" % line)
            watch.scripts[name] = {"description": body.get("description", ""), "code": code}
            if name not in watch.icons and not watch.old:
                watch.drawing[name] = time.time() + 3
        elif path == "/api/script/icon":
            if name not in watch.scripts:
                return self.fail(404, "No such script")
            if watch.old:
                return self.fail(400, "Choose an image model under Models on the face's setup page first")
            watch.drawing[name] = time.time() + 3
        elif path == "/api/script/run":
            if name not in watch.scripts:
                return self.fail(404, "No such script")
            watch.running, watch.error, watch.log = name, None, ["started " + name]
            watch.note("script: started " + name)
        elif path == "/api/script/stop":
            watch.running = None
            watch.log.append("stopped")
        elif path == "/api/script/remove":
            if watch.scripts.pop(name, None) is None:
                return self.fail(404, "No such script")
            watch.icons.pop(name, None)
            watch.drawing.pop(name, None)
            if watch.running == name:
                watch.running = None
        else:
            return self.fail(404, "No such address")
        self.answer({"ok": True})


class PretendMac(BaseHTTPRequestHandler):
    """LensFlash as an iPhone sees it: pairing, and the watch's pairing handed over. Nothing else."""
    watch = None
    watch_port = 8099
    phones = {}     # token -> name
    asking = None   # {"token", "name", "at"}
    declined = None

    def log_message(self, format, *args):
        print("  mac: " + format % args)

    def answer(self, body, status=200):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def token(self):
        header = self.headers.get("Authorization", "")
        return header[7:].strip() if header.lower().startswith("bearer ") else ""

    def settle(self):
        cls = PretendMac
        if cls.asking and time.time() - cls.asking["at"] >= 2:
            if "deny-me" in cls.asking["name"]:
                cls.declined = cls.asking["token"]
                print("mac: declined " + cls.asking["name"])
            else:
                cls.phones[cls.asking["token"]] = cls.asking["name"]
                print("mac: paired with " + cls.asking["name"])
            cls.asking = None

    def do_GET(self):
        cls = PretendMac
        self.settle()
        path, token = urllib.parse.urlsplit(self.path).path, self.token()
        if path == "/v1/phone/pair":
            if token in cls.phones:
                state = "paired"
            elif cls.asking and token == cls.asking["token"]:
                state = "waiting"
            else:
                state = "declined" if token and token == cls.declined else "none"
            return self.answer({"state": state})
        if path != "/v1/phone/face":
            return self.answer({"error": "No such address"}, 404)
        if token not in cls.phones:
            return self.answer({"error": "This iPhone is not paired with LensFlash"}, 401)
        answer = {"mac": "Pretend Mac"}
        if cls.watch.paired:
            answer["face"] = {"id": WATCH_ID, "name": "LensFace (pretend)", "address": "127.0.0.1:%d" % cls.watch_port,
                              "token": cls.watch.paired["token"], "mac": "Pretend Mac", "at": cls.watch.started}
        self.answer(answer)

    def do_POST(self):
        cls = PretendMac
        self.settle()
        path = urllib.parse.urlsplit(self.path).path
        try:
            body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        except ValueError:
            body = {}
        if path == "/v1/phone/pair":
            token = str(body.get("token", ""))
            if not (32 <= len(token) <= 128 and token.isalnum() and token.isascii() and body.get("id")):
                return self.answer({"error": "The request needs an id and a token of 32 to 128 letters and digits"}, 400)
            cls.asking = {"token": token, "name": str(body.get("name") or "An iPhone"), "at": time.time()}
            code = pairing_code(token)
            print("mac: %s asks to pair; LensFlash would show %s" % (cls.asking["name"], code))
            return self.answer({"code": code, "mac": "Pretend Mac"})
        if path == "/v1/phone/unpair" and self.token() in cls.phones:
            print("mac: %s left" % cls.phones.pop(self.token()))
            return self.answer({"ok": True})
        self.answer({"error": "This iPhone is not paired with LensFlash"}, 401)


def local_host():
    """This computer's name on the local network, as LensFlash announces it: "Sammys-Mac.local"."""
    name = subprocess.run(["scutil", "--get", "LocalHostName"], capture_output=True, text=True).stdout.strip()
    return name + ".local" if name else "localhost"


def ask_mac(state_file, command, write, reason, source):
    """What the watch's agent does: ask the Mac to run a command, then wait for the answer."""
    try:
        with open(state_file) as file:
            paired = json.load(file).get("paired")
    except (OSError, ValueError):
        paired = None
    if not paired:
        sys.exit("Not paired yet: run the pretend watch and pair LensFlash with it first.")
    base = "http://%(host)s:%(port)s/v1/run" % paired
    headers = {"Authorization": "Bearer " + paired["token"], "Content-Type": "application/json"}

    def call(request):
        try:
            with urllib.request.urlopen(request, timeout=40) as reply:
                return json.load(reply)
        except urllib.error.HTTPError as error:
            sys.exit("HTTP %d: %s" % (error.code, error.read().decode()))
        except OSError as error:
            sys.exit("Could not reach LensFlash at %s: %s" % (base, error))

    body = json.dumps({"command": command, "write": write, "reason": reason, "source": source}).encode()
    answer = call(urllib.request.Request(base, data=body, headers=headers))
    print(json.dumps(answer))
    started = time.time()
    while answer.get("status") == "pending" and time.time() - started < 400:
        query = urllib.parse.urlencode({"id": answer["id"], "wait": 25})
        answer = dict(call(urllib.request.Request(base + "?" + query, headers=headers)), id=answer["id"])
        print(json.dumps(answer))
    if answer.get("status") == "done":
        sys.stdout.write(answer.get("output", ""))
        sys.exit(int(answer.get("exit", 0)) and 1)
    sys.exit(0 if answer.get("status") == "done" else 2)


def main():
    parser = argparse.ArgumentParser(description="A pretend LensFace watch for trying LensFlash.")
    parser.add_argument("--port", type=int, default=8099)
    parser.add_argument("--state-file", default=os.path.join(tempfile.gettempdir(), "lensface-fake-watch.json"))
    parser.add_argument("--bonjour", action="store_true", help="advertise _lensface._tcp with dns-sd so the app finds it")
    parser.add_argument("--decline", action="store_true", help="decline pairing instead of accepting it")
    parser.add_argument("--asleep", action="store_true", help="the screen is off: /api/screen answers 409")
    parser.add_argument("--old", action="store_true", help="older firmware: no /api/screen, /api/ask, /api/log or /api/firmware")
    parser.add_argument("--pair", metavar="HOST:PORT:TOKEN", help="start already paired with a Mac at this address")
    parser.add_argument("--mac", type=int, metavar="PORT", help="also stand in for LensFlash toward the iPhone app, on this port")
    parser.add_argument("--run", metavar="COMMAND", help="ask the paired Mac to run a command, then exit")
    parser.add_argument("--write", action="store_true", help="with --run: the command changes things, so it needs approval")
    parser.add_argument("--reason", default="Trying LensFlash")
    parser.add_argument("--source", default="chat")
    options = parser.parse_args()

    if options.run is not None:
        ask_mac(options.state_file, options.run, options.write, options.reason, options.source)

    watch = Watch(options.state_file, options.decline, options.asleep, options.old)
    if options.pair:
        host, port, token = options.pair.rsplit(":", 2)
        watch.paired = {"name": "Mac", "host": host, "port": int(port), "token": token}
        watch.save()
    Handler.watch = watch
    advert = None
    if options.bonjour:
        advert = subprocess.Popen(["dns-sd", "-R", "LensFace (pretend)", "_lensface._tcp", "local", str(options.port),
                                   "id=" + WATCH_ID, "v=" + VERSION, "paired=%d" % (watch.paired is not None),
                                   "ip=127.0.0.1", "port=%d" % options.port], stdout=subprocess.DEVNULL)
    adverts = [advert] if advert else []
    if options.mac:
        import threading
        PretendMac.watch, PretendMac.watch_port = watch, options.port
        mac = HTTPServer(("0.0.0.0", options.mac), PretendMac)
        threading.Thread(target=mac.serve_forever, daemon=True).start()
        print("pretend Mac for the iPhone app on port %d" % options.mac)
        if options.bonjour:
            adverts.append(subprocess.Popen(["dns-sd", "-R", "Pretend Mac", "_lensflash._tcp", "local", str(options.mac),
                                             "id=pretend-mac", "name=Pretend Mac", "host=" + local_host(), "port=%d" % options.mac],
                                            stdout=subprocess.DEVNULL))
    # One request at a time, like the watch.
    server = HTTPServer(("0.0.0.0", options.port), Handler)
    print("pretend watch %s on port %d; pairing is kept in %s" % (WATCH_ID, options.port, options.state_file))
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        for advert in adverts:
            advert.terminate()


if __name__ == "__main__":
    sys.stdout.reconfigure(line_buffering=True)
    main()
