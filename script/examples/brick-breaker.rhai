// Brick breaker, written to be quick on the face: the bricks are flat lists, not a list of maps, and
// the ball is tested against the one or two bricks it can touch, found from where it is, not all twenty.

fn clamp(v, lo, hi) {
    if v < lo { lo } else if v > hi { hi } else { v }
}

// the grid: 5 across, 4 down
let COLS = 5;
let ROWS = 4;
let BW = 50.0;
let BH = 22.0;
let CW = 56.0;      // a brick and the gap beside it
let CH = 30.0;      // a brick and the gap below it
let X0 = 96.0;
let Y0 = 110.0;
let colors = ["#f472b6", "#c084fc", "#60a5fa", "#34d399"];

// worked out once: where each brick is, and whether it still stands
let xs = [];
let ys = [];
let alive = [];
for row in 0..ROWS {
    for col in 0..COLS {
        xs.push(X0 + col * CW);
        ys.push(Y0 + row * CH);
        alive.push(true);
    }
}
let left = COLS * ROWS;

let hi = load("brick_hi");
if hi == () { hi = 0; }

let state = "serve";
let score = 0;
let lives = 3;
let speed = 5.6;
let score_text = "SCORE 0";
let lives_text = "LIVES 3";

let px = 233.0;
let py = 360.0;
let pw = 80.0;
let ph = 12.0;
let r = 6.0;

let bx = px;
let by = py - r - 6.0;
let vx = 0.0;
let vy = 0.0;

let L = 94.0;
let R = 372.0;
let T = 64.0;
let B = 402.0;
let LP = L + pw / 2.0;
let RP = R - pw / 2.0;
// the rows the bricks fill, widened by the ball: outside them no brick can be hit
let ZONE_TOP = Y0 - r;
let ZONE_BOTTOM = Y0 + ROWS * CH + r;

let flick_ready = millis() + 900;

loop {
    let tp = tap();
    px += (clamp(233.0 - accel().x * 400.0, LP, RP) - px) * 0.3;

    if state == "play" {
        let old_x = bx;
        bx += vx;
        by += vy;

        if bx - r < L { bx = L + r; vx = abs(vx); tone(360, 12); }
        if bx + r > R { bx = R - r; vx = -abs(vx); tone(360, 12); }
        if by - r < T { by = T + r; vy = abs(vy); tone(420, 12); }

        if by > ZONE_TOP && by < ZONE_BOTTOM {
            // the bricks the ball's square overlaps: four at most
            let c0 = max(to_int((bx - r - X0) / CW), 0);
            let c1 = min(to_int((bx + r - X0) / CW), COLS - 1);
            let r0 = max(to_int((by - r - Y0) / CH), 0);
            let r1 = min(to_int((by + r - Y0) / CH), ROWS - 1);
            let hit = false;
            for row in r0..=r1 {
                for col in c0..=c1 {
                    let i = row * COLS + col;
                    if !hit && alive[i] {
                        let x = xs[i];
                        let y = ys[i];
                        if bx + r >= x && bx - r <= x + BW && by + r >= y && by - r <= y + BH {
                            if old_x + r <= x || old_x - r >= x + BW { vx = -vx; } else { vy = -vy; }
                            alive[i] = false;
                            left -= 1;
                            score += 20 + (3 - row) * 10;
                            score_text = `SCORE ${score}`;
                            hit = true;
                            tone(520 + (3 - row) * 80, 22);
                        }
                    }
                }
            }
        }

        if vy > 0.0 && by + r >= py && by - r <= py + ph && bx + r >= px - pw / 2.0 && bx - r <= px + pw / 2.0 {
            by = py - r;
            speed = min(speed + 0.06, 8.2);
            vx = clamp((bx - px) / (pw / 2.0), -1.0, 1.0) * speed * 0.85;
            vy = -sqrt(max(speed * speed - vx * vx, 1.0));
            tone(880, 22);
        }

        if left == 0 {
            state = "won";
            if score > hi { hi = score; save("brick_hi", hi); }
            tone(990, 140);
            tone(1320, 180);
        } else if by > B + r {
            lives -= 1;
            lives_text = `LIVES ${lives}`;
            tone(180, 130);
            if lives <= 0 {
                state = "over";
                if score > hi { hi = score; save("brick_hi", hi); }
            } else {
                state = "serve";
                speed = 5.6;
                flick_ready = millis() + 700;
            }
        }
    } else if state == "serve" {
        bx = px;
        by = py - r - 6.0;
        if millis() > flick_ready {
            let g = gyro();
            if tp != () || pressed("b") || abs(g.x) + abs(g.y) + abs(g.z) > 180.0 {
                let ang = (rand(25) - 12) / 100.0;
                vx = speed * sin(ang);
                vy = -speed * cos(ang);
                state = "play";
                tone(740, 28);
            }
        }
    } else if tp != () || pressed("b") {
        for i in 0..alive.len() { alive[i] = true; }
        left = COLS * ROWS;
        score = 0;
        lives = 3;
        score_text = "SCORE 0";
        lives_text = "LIVES 3";
        speed = 5.6;
        px = 233.0;
        state = "serve";
        flick_ready = millis() + 900;
        tone(620, 35);
    }

    clear("#060a16");
    ring(233, 233, 219, 2, "#1a2748");
    line(L, T, L, B, 2, "#26396b");
    line(R, T, R, B, 2, "#26396b");
    line(L, T, R, T, 2, "#26396b");

    let i = 0;
    for row in 0..ROWS {
        let color = colors[row];
        for col in 0..COLS {
            if alive[i] {
                let x = xs[i];
                let y = ys[i];
                rrect(x, y, BW, BH, 5, color);
                line(x + 7.0, y + 4.0, x + 43.0, y + 4.0, 1, "#ffffff55");
            }
            i += 1;
        }
    }

    rrect(px - 40.0, py, pw, ph, 6, "#38bdf8");
    rrect(px - 26.0, py + 3.0, 52, 3, 1.5, "#e0f2fe");

    if state == "serve" || state == "play" {
        circle(bx, by, r, "white");
        ring(bx, by, 9, 1.5, "#93c5fd");
    }

    text(score_text, 120, 86, 16, "white", "left");
    text(lives_text, 346, 86, 16, "#f9a8d4", "right");

    if state == "serve" {
        rrect(93, 246, 280, 82, 16, "#0a1020ee");
        text("TILT TO STEER", 233, 270, 20, "#67e8f9");
        text("twist or tap to serve", 233, 300, 16, "#cbd5e1");
    } else if state != "play" {
        rrect(78, 176, 310, 178, 20, "#0b1224f2");
        if state == "over" {
            text("GAME OVER", 233, 212, 30, "#fb7185");
            text("tap or press B", 233, 326, 16, "#cbd5e1");
        } else {
            text("BOARD CLEARED!", 233, 212, 24, "#34d399");
            text("tap to play again", 233, 326, 16, "#cbd5e1");
        }
        text(`SCORE ${score}`, 233, 258, 22, "white");
        text(`BEST ${hi}`, 233, 288, 16, "#fbbf24");
    }

    show();
}
