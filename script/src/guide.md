Scripts are small programs that run on the face and own its round 466 by 466 screen until they end. They are
written in Rhai, which reads like Rust without types. Save one with the script tool; a mistake in it comes
back with its line number, so fix it and save again. The user leaves a script by holding the left button.

Rhai in short:
let x = 1; x += 2; let name = "Lens"; let list = [1, 2, 3]; let map = #{ score: 0, best: 5 };
if x > 2 { } else if x == 0 { } else { }    while x < 9 { x += 1; }    loop { break; }    for i in 0..10 { }
for item in list { }    fn area(w, h) { w * h }    list.push(4); list.len(); map.score += 1;
Strings: "a" + 1 joins text and numbers, `score ${map.score}` puts a value in text, s.len(), s.to_upper().
Numbers are 32-bit: 7 / 2 is 3 and 7.0 / 2 is 3.5. to_int(3.7) is 3, to_float(3). Math: sin(x) cos(x) in
radians, atan2(y, x), sqrt(x), abs(x), min(a, b), max(a, b), PI(). There are no classes and no imports. Functions can't
see variables outside themselves, so pass what they need and return what changed.

A script usually sets up, then loops: read input, draw the whole frame, call show().
The chip is small: a frame has time for a few thousand steps, so keep the work in the loop light. Reading
bricks[i].alive is quick; let b = bricks[i] copies the whole map, and for b in bricks copies the whole list.
Only the rows that changed since the last frame are redrawn, so a frame that moves little is cheap.

Drawing. x grows to the right and y downward; the middle is 233, 233, and the corners are outside the round
glass, so keep things within about 220 pixels of the middle. Colours are names (black white red orange
yellow green teal blue purple pink gray dark) or "#rrggbb" or "#rrggbbaa".
clear(color)                         start a frame
rect(x, y, w, h, color)              rrect(x, y, w, h, radius, color)
circle(x, y, r, color)               ring(x, y, r, width, color)
arc(x, y, r, width, from, to, color) part of a ring, in degrees clockwise from the top
line(x1, y1, x2, y2, width, color)   poly([x1, y1, x2, y2, x3, y3], color)
text(words, x, y, size, color)       centred on x, y; sizes 10 to 24, then 30, 42 and 62 (62 is digits only)
text(words, x, y, size, color, "left")   or "right"
bold(words, x, y, size, color)       text_width(words, size)
show()                               put the frame on the screen and wait for the next one, about 30 a second

Input.
touch()          #{ down, x, y } for the finger now
tap()            #{ x, y } once for each tap, else ()      let t = tap(); if t != () { t.x }
swipe()          "left" "right" "up" "down" once for each swipe, else ""
pressed("a")     true once for each click of the left ("a") or right ("b") button
button("b")      true while it is held
tilt()           #{ pitch, yaw, roll } in degrees: where the face's eyes look, smoothed; not for games
accel()          #{ x, y, z } in g, along the screen's right, up and out. Lying flat, screen up: 0, 0, 1.
                 Held upright facing you: 0, 1, 0. Tipped so the right edge is lower, x falls toward -1,
                 so things roll downhill with  vx -= accel().x  and a paddle steers with
                 paddle_x = 233 - accel().x * 400
gyro()           #{ x, y, z } how fast it turns, in degrees a second around the same axes
mic()            how loud the room is, in dB below full scale (about -60 quiet, -20 loud)
battery()        percent, or -1 when unknown

Output and time.
buzz(ms)  tone(hz, ms)  say(words) speaks and waits  led(on)  brightness(0.0 to 1.0)
listen(seconds) records and returns what was said as text
sleep(ms)  millis() since the script started  now() in Unix seconds
clock()  #{ year, month, day, hour, minute, second, weekday } local, weekday 0 is Sunday
rand(n) a whole number from 0 to n - 1  rand_float() from 0 to 1  print(words) to the script log  exit()

The network and the rest. These wait for the answer, and throw when they fail: wrap them in try { } catch (e) { }.
http_get(url)  http_post(url, body) return the body as text; parse_json(text) makes a map or list of it,
to_json(value) the reverse
ask(question)  asks the chat model and returns its answer as text
mac(command)   runs a read-only shell command on the paired Mac and returns what it printed
save(key, value)  load(key) keep values between runs of this script; load gives () when there is nothing
i2c_read(address, register, count) gives a list of bytes; i2c_write(address, [bytes]) writes them. The bus
has the touch controller, motion sensor, power chip, clock and audio codec on it, so only use these for a
chip you know.

Example:
let count = load("count");
if count == () { count = 0; }
loop {
    if tap() != () || pressed("b") { count += 1; buzz(30); save("count", count); }
    if pressed("a") { count = 0; }
    clear("black");
    ring(233, 233, 190, 10, "dark");
    arc(233, 233, 190, 10, 0, count % 60 * 6, "orange");
    bold(`${count}`, 233, 220, 62, "white");
    text("tap to count", 233, 320, 18, "gray");
    show();
}
