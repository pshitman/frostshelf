//! Living pixel scenes described by a text file, one layer per line (see SCENES.md).
//! Pure drawing code, so a scene editor can reuse it unchanged.
pub const W: usize = 320;
pub const H: usize = 180;

pub struct Layer { kind: String, keys: Vec<(String, String)> }
impl Layer {
    fn num(&self, key: &str, or: f32) -> f32 { self.text(key).and_then(|v| v.parse().ok()).filter(|v: &f32| v.is_finite()).unwrap_or(or) }
    fn color(&self, key: &str, or: u32) -> u32 { self.text(key).and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(or) }
    fn text(&self, key: &str) -> Option<&str> { self.keys.iter().find(|k| k.0 == key).map(|k| k.1.as_str()) }
}
pub fn parse(text: &str) -> Vec<Layer> {
    text.lines().filter_map(|line| {
        let mut words = line.split('#').next()?.split_whitespace();
        let kind = words.next()?.to_string();
        Some(Layer { kind, keys: words.filter_map(|w| w.split_once('=')).map(|(a, b)| (a.into(), b.into())).collect() })
    }).take(64).collect()
}

fn hash(a: u32, b: u32) -> u32 {
    let x = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77);
    (x ^ (x >> 13)).wrapping_mul(0x2C1B_3C6D) >> 8
}
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let c = |s: u32| ((((a >> s) & 255) as f32 * (1.0 - t) + ((b >> s) & 255) as f32 * t) as u32) << s;
    c(16) | c(8) | c(0)
}
fn put(px: &mut [u32], x: i32, y: i32, c: u32, a: f32) {
    if x >= 0 && y >= 0 && (x as usize) < W && (y as usize) < H {
        let p = &mut px[y as usize * W + x as usize];
        *p = mix(*p, c, a);
    }
}
fn disc(px: &mut [u32], cx: i32, cy: i32, r: i32, c: u32) {
    for y in -r..=r { for x in -r..=r { if x * x + y * y <= r * r { put(px, cx + x, cy + y, c, 1.0); } } }
}
/// Sky colours through the day: hour, top, horizon.
const SKY: [(f32, u32, u32); 8] = [(0.0, 0x0b0f2b, 0x2c3066), (5.0, 0x141a45, 0x4a3f78), (6.5, 0x3a3a80, 0xff9f7a), (9.0, 0x4a90e2, 0xbfe3ff),
    (16.0, 0x3b7bd4, 0xd5ecff), (18.5, 0x3b2a6e, 0xff8a5c), (20.5, 0x141a45, 0x4a3f78), (24.0, 0x0b0f2b, 0x2c3066)];

/// `t` is seconds since start, `hour` the local time (0 to 24).
pub fn draw(layers: &[Layer], px: &mut [u32], t: f32, hour: f32) {
    let i = SKY.iter().position(|k| hour < k.0).unwrap_or(7).max(1);
    let (a, b) = (SKY[i - 1], SKY[i]);
    let k = ((hour - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    let (top, low) = (mix(a.1, b.1, k), mix(a.2, b.2, k));
    // 0 at night, 1 in full day.
    let day = ((hour - 5.5) / 2.0).clamp(0.0, 1.0) * ((20.0 - hour) / 2.0).clamp(0.0, 1.0);
    let night = 1.0 - day;
    let lit = |c: u32| mix(c, 0x070a1c, night * 0.68);
    for y in 0..H {
        for x in 0..W {
            let level = y as f32 / 126.0 * 11.0 + if (x + y) % 2 == 0 { 0.25 } else { -0.25 };
            px[y * W + x] = mix(top, low, (level.round() / 11.0).clamp(0.0, 1.0));
        }
    }
    for l in layers {
        let count = l.num("count", 20.0).clamp(0.0, 400.0) as u32;
        match l.kind.as_str() {
            "arena" => arena(px, t),
            "hero" => hero(px, l.text("kind").unwrap_or("auto"), l.num("x", 160.0) as i32, l.num("y", 158.0) as i32, t),
            "stars" => for i in 0..count {
                let glow = 0.6 + 0.4 * (t * 1.6 + i as f32).sin();
                put(px, (hash(i, 1) % W as u32) as i32, (hash(i, 2) % 80) as i32, 0xffffff, glow * night);
            },
            // Sun by day, moon by night, both crossing the sky with the clock.
            "sun" | "moon" => {
                let sun = l.kind == "sun";
                let p = (hour - if sun { 6.0 } else { 19.0 }).rem_euclid(24.0) / if sun { 13.0 } else { 11.0 };
                if p <= 1.0 {
                    let (x, y) = ((20.0 + p * 280.0) as i32, (90.0 - (p * std::f32::consts::PI).sin() * 66.0) as i32);
                    disc(px, x, y, 12, if sun { 0xffd86b } else { 0xf4efd0 });
                    if !sun { disc(px, x - 4, y - 3, 3, 0xd6d0b4); disc(px, x + 5, y + 4, 2, 0xd6d0b4); }
                }
            }
            "clouds" => for i in 0..count {
                let x = ((hash(i, 21) % 400) as f32 + t * (1.5 + (i % 3) as f32)) % 400.0 - 40.0;
                let y = 12 + (hash(i, 22) % 50) as i32;
                for (dx, dy, r) in [(0, 0, 6), (8, -3, 8), (17, 0, 6)] {
                    for yy in -r..=2 { for xx in -r..=r { if xx * xx + yy * yy <= r * r { put(px, x as i32 + dx + xx, y + dy + yy, mix(0xffffff, low, night * 0.8), 0.25); } } }
                }
            },
            "birds" if day > 0.5 => for i in 0..count.min(30) {
                let x = ((hash(i, 31) % 60) as f32 + t * 11.0) % 420.0 - 50.0;
                let y = 30 + (hash(i, 32) % 30) as i32;
                let wing = if (t * 5.0 + i as f32).sin() > 0.0 { -1 } else { 1 };
                for (dx, dy) in [(0, 0), (-1, wing), (1, wing), (-2, wing), (2, wing)] { put(px, x as i32 + dx, y + dy, 0x1c2240, 0.8); }
            },
            "shooting" if night > 0.8 && t % 17.0 < 0.8 => {
                let seed = (t / 17.0) as u32;
                let (x, y) = (40.0 + (hash(seed, 41) % 220) as f32 + t % 17.0 * 90.0, 10.0 + (hash(seed, 42) % 30) as f32 + t % 17.0 * 35.0);
                for k in 0..14 { put(px, x as i32 - k, y as i32 - k * 2 / 5, 0xffffff, 1.0 - k as f32 / 14.0); }
            }
            "hills" => {
                let (base, height, c) = (l.num("y", 100.0), l.num("height", 14.0), lit(l.color("color", 0x3d5a80)));
                for x in 0..W {
                    let f = x as f32 + l.num("shift", 0.0);
                    let ridge = base + (f * 0.021).sin() * height + (f * 0.067).sin() * height / 3.0;
                    for y in ridge.max(0.0) as usize..H {
                        let snow = l.num("snow", 0.0) > 0.0 && (y as f32) < ridge + (base - 4.0 - ridge).max(0.0);
                        px[y * W + x] = if snow { mix(0xf2f6ff, 0x6a75ad, night) } else { c };
                    }
                }
            }
            "trees" => {
                let (ground, c) = (l.num("y", 126.0) as i32, lit(l.color("color", 0x1f3b2c)));
                for i in 0..count {
                    let (x, tall) = ((hash(i, 7) % W as u32) as i32, 10 + (hash(i, 9) % 18) as i32);
                    let sway = (t * 1.3 + i as f32).sin() * 1.2;
                    for row in 0..tall {
                        let half = (row % 6 + row / 3) / 2;
                        let lean = (sway * (tall - row) as f32 / tall as f32).round() as i32;
                        for dx in -half..=half { put(px, x + dx + lean, ground - tall + row, c, 1.0); }
                    }
                }
            }
            "city" => {
                let (ground, tall, c) = (l.num("y", 126.0) as i32, l.num("height", 40.0) as i32, lit(l.color("color", 0x3a3660)));
                let (mut x, mut i, seed) = (-8i32, 0u32, tall as u32);
                while x < W as i32 {
                    let width = 16 + (hash(i, seed) % 22) as i32;
                    let roof = ground - tall / 2 - (hash(i, seed + 5) % tall.max(1) as u32) as i32;
                    for dx in 0..width - 1 { for y in roof..ground { put(px, x + dx, y, c, 1.0); } }
                    for wy in (roof + 4..ground - 4).step_by(6) {
                        for wx in (x + 3..x + width - 4).step_by(5) {
                            // Windows switch on and off now and then, more of them after dark.
                            let n = hash(wx as u32 + seed, wy as u32);
                            let on = (hash(n, ((t + (n % 97) as f32) / 23.0) as u32) % 100) as f32 / 100.0 < 0.05 + night * 0.3;
                            if on { for k in 0..4 { put(px, wx + k % 2, wy + k / 2, 0xffd47a, 1.0); } }
                        }
                    }
                    x += width;
                    i += 1;
                }
            }
            "water" => {
                let shore = l.num("y", 126.0).clamp(90.0, 170.0) as usize;
                for y in shore..H {
                    let depth = y - shore;
                    let shift = ((depth as f32 * 0.9 + t * 2.0).sin() * (1.0 + depth as f32 / 18.0)).round() as i32;
                    for x in 0..W {
                        let from = (x as i32 + shift).clamp(0, W as i32 - 1) as usize;
                        px[y * W + x] = mix(px[(shore - 1 - depth) * W + from], lit(l.color("color", 0x24508a)), 0.45 + depth as f32 / 200.0);
                    }
                }
            }
            "fireflies" => for i in 0..count {
                let p = t * 0.35 + i as f32 * 1.9;
                let x = (hash(i, 3) % W as u32) as i32 + (p.sin() * 9.0) as i32;
                let y = 105 + (hash(i, 4) % 40) as i32 + ((p * 1.7).cos() * 5.0) as i32;
                put(px, x, y, 0xf6ff8a, (t * 2.0 + i as f32 * 2.3).sin().max(0.0) * night);
            },
            // "weather" picks clear, rain or snow every five minutes; "rain" and "snow" are constant.
            "weather" | "rain" | "snow" => {
                let spell = (hour * 12.0) as u32;
                let into = (hour * 12.0).fract() * 300.0;
                let (kind, strength) = match l.kind.as_str() {
                    "weather" => (["clear", "rain", "snow", "clear"][hash(spell, 77) as usize % 4], (into / 12.0).min((300.0 - into) / 12.0).clamp(0.0, 1.0)),
                    other => (other, 1.0),
                };
                if kind == "clear" { continue; }
                let rain = kind == "rain";
                for i in 0..(l.num("count", 140.0).clamp(0.0, 400.0) * strength) as u32 {
                    let speed = if rain { 130.0 } else { 16.0 } + (hash(i, 11) % 30) as f32;
                    let y = ((hash(i, 12) % 200) as f32 + t * speed) % 200.0 - 10.0;
                    let drift = if rain { -y * 0.22 } else { (t + i as f32).sin() * 4.0 };
                    let x = (hash(i, 13) % 360) as f32 + drift;
                    for k in 0..if rain { 4 } else { 1 } { put(px, x as i32 - k / 2, y as i32 + k, if rain { 0xbcd0ff } else { 0xffffff }, if rain { 0.4 } else { 0.85 }); }
                }
            }
            _ => {}
        }
    }
}

pub const DEFAULTS: [(&str, &str); 3] = [
    ("arena", "sky\nstars count=90\nshooting\nmoon\nsun\nclouds count=3\nhills color=3a3468 y=92 height=16 shift=60\nhills color=282348 y=116 height=8\narena\nhero kind=auto x=160 y=158\nfireflies count=12\n"),
    ("lake", "sky\nstars count=110\nshooting\nsun\nmoon\nclouds count=5\nbirds count=5\nhills color=5b6fae y=78 height=18 snow=1\nhills color=33507a y=104 height=9 shift=140\ntrees count=34 color=1f4a38\nwater y=126 color=24508a\nfireflies count=18\nweather\n"),
    ("city", "sky\nstars count=60\nsun\nmoon\nclouds count=4\ncity y=126 height=70 color=6a5a8c\ncity y=126 height=34 color=332b50\nwater y=126 color=2a2350\nweather count=180\n"),
];

// ---- original arena heroes ----------------------------------------------------

/// A small transparent sheet a hero is painted on before being outlined.
struct Sprite([u32; 80 * 80]);
const CLEAR: u32 = 0xff00_0000;
impl Sprite {
    fn dot(&mut self, x: i32, y: i32, c: u32) { if (0..80).contains(&x) && (0..80).contains(&y) { self.0[(y * 80 + x) as usize] = c; } }
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) { for yy in y..y + h { for xx in x..x + w { self.dot(xx, yy, c); } } }
    fn oval(&mut self, cx: i32, cy: i32, rx: i32, ry: i32, c: u32) {
        for y in -ry..=ry { for x in -rx..=rx { if (x * x) * (ry * ry) + (y * y) * (rx * rx) <= (rx * rx) * (ry * ry) { self.dot(cx + x, cy + y, c); } } }
    }
    fn line(&mut self, a: (i32, i32), b: (i32, i32), size: i32, c: u32) {
        let n = (b.0 - a.0).abs().max((b.1 - a.1).abs()).max(1);
        for i in 0..=n { self.rect(a.0 + (b.0 - a.0) * i / n, a.1 + (b.1 - a.1) * i / n, size, size, c); }
    }
}

fn fox(s: &mut Sprite, t: f32) {
    let hop = ((t * 6.0).sin().abs() * 4.0) as i32;
    let y = -hop;
    s.oval(22, 58 + y, 9, 5, 0xe8762c); s.oval(16, 55 + y, 4, 4, 0xfff1dc); // tail
    s.rect(32, 66 + y, 5, 8 + hop, 0x5a3424); s.rect(44, 66 + y, 5, 8 + hop, 0x5a3424);
    s.oval(40, 56 + y, 11, 12, 0x2f8f6b); s.rect(30, 58 + y, 21, 3, 0xd9b44a);
    s.oval(40, 36 + y, 13, 11, 0xe8762c);
    for side in [-1, 1] { for i in 0..9 { s.rect(40 + side * 8 - (8 - i) / 2, 19 + i + y, 9 - i + i / 2, 1, 0xe8762c); } s.rect(39 + side * 9, 23 + y, 2, 5, 0x5a3424); }
    s.oval(40, 41 + y, 8, 5, 0xfff1dc); s.rect(38, 38 + y, 4, 2, 0x231416);
    s.rect(33, 33 + y, 3, 4, 0x231416); s.rect(44, 35 + y, 5, 2, 0x231416); // a wink
    if t % 3.0 > 1.4 { s.rect(39, 44 + y, 4, 5, 0xff6b8a); } else { s.rect(36, 43 + y, 8, 1, 0x231416); }
    let a = t * 9.0;
    let hand = (57, 50 + y);
    s.line((49, 54 + y), hand, 3, 0xe8762c);
    let tip = (hand.0 + (a.cos() * 16.0) as i32, hand.1 + (a.sin() * 16.0) as i32);
    s.line(hand, tip, 2, 0xdfe8f5); s.rect(hand.0 - 1, hand.1 - 1, 5, 5, 0xd9b44a);
}

fn frog(s: &mut Sprite, t: f32) {
    let y = -(((t * 3.0).sin().max(0.0) * 10.0) as i32);
    let puff = ((t * 7.0).sin() * 2.5) as i32;
    s.oval(28, 70 + y, 8, 4, 0x3f9a46); s.oval(52, 70 + y, 8, 4, 0x3f9a46);
    s.oval(40, 58 + y, 17, 14, 0x5cbf52); s.oval(40, 62 + y, 10 + puff, 8 + puff, 0xe9f0a0);
    for x in [30, 50] { s.oval(x, 43 + y, 7, 7, 0x5cbf52); s.oval(x, 43 + y, 4, 4, 0xffffff); s.rect(x - 1, 42 + y, 3, 3, 0x14201a); }
    s.rect(31, 52 + y, 19, 2, 0x1f4a2a);
    for i in 0..18 { s.rect(40 - i / 2 + (18 - i) / 4, 20 + i + y, i + 1, 1, 0x6a46b8); }
    s.rect(27, 37 + y, 27, 3, 0x6a46b8); s.rect(39, 29 + y, 3, 3, 0xffe27a);
    s.line((62, 72 + y), (62, 34 + y), 2, 0x8a5a32);
    s.oval(63, 30 + y, 5, 5, if (t * 8.0) as i32 % 2 == 0 { 0x8ff4ff } else { 0x49c6ee });
    s.line((53, 56 + y), (61, 52 + y), 3, 0x5cbf52);
}

fn golem(s: &mut Sprite, t: f32) {
    let flex = (((t * 4.0).sin() + 1.0) * 5.0) as i32;
    let stomp = if t % 3.0 < 0.25 { 2 } else { 0 };
    s.rect(28, 62, 9, 12, 0x6d7389); s.rect(44, 62 + stomp, 9, 12 - stomp, 0x6d7389);
    s.rect(25, 38, 31, 26, 0x8a90a6); s.rect(29, 42, 8, 3, 0xaab0c4); s.rect(43, 56, 9, 2, 0x5c6178);
    s.rect(31, 24, 19, 15, 0x9aa0b6); s.rect(35, 29, 4, 3, 0x6ff7ff); s.rect(44, 29, 4, 3, 0x6ff7ff); s.rect(36, 35, 10, 2, 0x3c4054);
    for (shoulder, side) in [(25, -1), (55, 1)] {
        let elbow = (shoulder + side * 10, 46);
        let fist = (shoulder + side * 9, 32 - flex);
        s.line((shoulder - 2, 42), elbow, 7, 0x767c93); s.line(elbow, fist, 6, 0x767c93);
        s.rect(fist.0 - 2, fist.1 - 5, 10, 9, 0x9aa0b6);
    }
    s.rect(30, 23, 13, 3, 0x57a54a); s.rect(27, 38, 9, 3, 0x57a54a);
    s.line((46, 24), (46, 17), 1, 0x57a54a); s.oval(46, 16, 3, 3, 0xff8fb1); s.dot(46, 16, 0xffe27a);
}

/// Paints the hero with a dark outline, then a laugh bubble every few seconds.
fn hero(px: &mut [u32], name: &str, cx: i32, feet: i32, t: f32) {
    let name = if name == "auto" { ["fox", "frog", "golem"][(t / 12.0) as usize % 3] } else { name };
    let mut s = Sprite([CLEAR; 80 * 80]);
    match name { "frog" => frog(&mut s, t), "golem" => golem(&mut s, t), _ => fox(&mut s, t) }
    for y in -6..=8 { let half = 26 - (y as i32).abs() * 2; for x in -half..=half { put(px, cx + x, feet + y / 2, 0x000000, 0.25); } }
    let solid = |x: i32, y: i32| (0..80).contains(&x) && (0..80).contains(&y) && s.0[(y * 80 + x) as usize] != CLEAR;
    for y in 0..80 { for x in 0..80 {
        let (dx, dy) = (cx - 40 + x, feet - 74 + y);
        if solid(x, y) { put(px, dx, dy, s.0[(y * 80 + x) as usize], 1.0); }
        else if solid(x - 1, y) || solid(x + 1, y) || solid(x, y - 1) || solid(x, y + 1) { put(px, dx, dy, 0x120c1c, 1.0); }
    } }
    if t % 3.0 > 1.6 {
        let (bx, by) = (cx + 24, feet - 74 - ((t % 3.0 - 1.6) * 5.0) as i32);
        for y in 0..11 { for x in 0..35 { put(px, bx + x, by + y, 0xffffff, 1.0); } }
        for k in 0..3 { put(px, bx + 4 - k, by + 11 + k, 0xffffff, 1.0); }
        // "HA HA" in a 3 x 5 pixel font.
        for (i, letter) in [0b101_101_111_101_101u16, 0b010_101_111_101_101, 0, 0b101_101_111_101_101, 0b010_101_111_101_101].iter().enumerate() {
            for bit in 0..15 { if letter >> (14 - bit) & 1 == 1 { for d in 0..1 { put(px, bx + 6 + i as i32 * 5 + bit % 3 + d, by + 3 + bit / 3, 0xc4283c, 1.0); } } }
        }
    }
}

/// Ruined arena: pillars, banners, flickering torches and a stone floor.
fn arena(px: &mut [u32], t: f32) {
    for y in 136..H { for x in 0..W {
        let row = (y - 136) / 9;
        let edge = (y - 136) % 9 == 0 || (x + row * 13) % 26 == 0;
        px[y * W + x] = if y < 139 { 0x8b86a8 } else if edge { 0x1d1a2e } else { mix(0x4a4666, 0x2a2740, (y - 136) as f32 / 44.0) };
    } }
    for (i, x) in [22i32, 74, 236, 288].into_iter().enumerate() {
        let top = if i == 0 || i == 3 { 46 } else { 74 };
        for y in top..136 { for dx in 0..16 { put(px, x + dx, y, if dx < 4 { 0x6e698c } else if dx > 11 { 0x302c48 } else { 0x4f4a6c }, 1.0); } }
        for y in top - 5..top { for dx in -3..19 { put(px, x + dx, y, 0x6e698c, 1.0); } }
        let banner = if i < 2 { 0x1f9e8f } else { 0xa93567 };
        for dx in 3..13i32 { let wave = ((t * 3.0 + dx as f32 * 0.6 + i as f32).sin() * 1.5) as i32; for dy in 0..26 - (dx - 8).abs() { put(px, x + dx, top + 8 + dy + wave, banner, 1.0); } }
        if i == 1 || i == 2 {
            let flick = hash((t * 11.0) as u32, i as u32) % 4;
            for (r, c, a) in [(16i32, 0xff9a3c, 0.14), (6, 0xff7a2a, 1.0), (3, 0xffe27a, 1.0)] {
                for yy in -r..=r / 2 { for xx in -r..=r { if xx * xx + yy * yy <= r * r { put(px, x + 8 + xx, top - 10 + yy - if yy < 0 { flick as i32 } else { 0 }, c, a); } } }
            }
        }
    }
}
