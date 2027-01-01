//! Small decoders for picture formats Windows has no thumbnail for: TGA, PSD, QOI and PNM.

/// Width, height, premultiplied ARGB.
pub type Picture = (i32, i32, Vec<u32>);

const MAX_PIXELS: usize = 40_000_000;

fn size_ok(w: usize, h: usize) -> bool { w > 0 && h > 0 && w <= 30_000 && h <= 30_000 && w * h <= MAX_PIXELS }

fn argb(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let m = |v: u8| v as u32 * a as u32 / 255;
    (a as u32) << 24 | m(r) << 16 | m(g) << 8 | m(b)
}

fn be32(b: &[u8], at: usize) -> Option<usize> { Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize) }
fn be16(b: &[u8], at: usize) -> Option<usize> { Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize) }

fn tga(b: &[u8]) -> Option<Picture> {
    let head = b.get(..18)?;
    let (kind, depth) = (head[2], head[16] as usize);
    let (w, h) = (u16::from_le_bytes([head[12], head[13]]) as usize, u16::from_le_bytes([head[14], head[15]]) as usize);
    let map_len = u16::from_le_bytes([head[5], head[6]]) as usize;
    let map_bytes = (head[7] as usize + 7) / 8;
    let map_at = 18 + head[0] as usize;
    let map = b.get(map_at..map_at + if head[1] == 1 { map_len * map_bytes } else { 0 })?;
    let rle = kind >= 9;
    let base = kind & 7; // 1 palette, 2 colour, 3 grey
    let size = depth.div_ceil(8);
    if !size_ok(w, h) || !(1..=3).contains(&base) || !(1..=4).contains(&size) { return None; }
    let alpha_bits = head[17] & 15;
    let colour = |p: &[u8]| -> Option<u32> {
        Some(match p.len() {
            1 => argb(p[0], p[0], p[0], 255),
            2 => {
                let v = u16::from_le_bytes([p[0], p[1]]);
                let c = |s: u16| (((v >> s) & 31) * 255 / 31) as u8;
                argb(c(10), c(5), c(0), 255)
            }
            3 => argb(p[2], p[1], p[0], 255),
            4 => argb(p[2], p[1], p[0], if alpha_bits == 0 { 255 } else { p[3] }),
            _ => return None,
        })
    };
    let pixel = |p: &[u8]| -> Option<u32> {
        if base != 1 { return colour(p); }
        let i = (p[0] as usize).checked_sub(u16::from_le_bytes([head[3], head[4]]) as usize)?;
        colour(map.get(i * map_bytes..(i + 1) * map_bytes)?)
    };
    let mut at = map_at + map.len();
    let mut out = Vec::with_capacity(w * h);
    while out.len() < w * h {
        if !rle {
            out.push(pixel(b.get(at..at + size)?)?);
            at += size;
            continue;
        }
        let n = *b.get(at)?;
        at += 1;
        let count = (n & 127) as usize + 1;
        if n & 128 != 0 {
            let p = pixel(b.get(at..at + size)?)?;
            at += size;
            out.extend(std::iter::repeat_n(p, count));
        } else {
            for _ in 0..count { out.push(pixel(b.get(at..at + size)?)?); at += size; }
        }
    }
    out.truncate(w * h);
    if head[17] & 32 == 0 { out = out.chunks(w).rev().flatten().copied().collect(); } // stored bottom-up
    if head[17] & 16 != 0 { out.chunks_mut(w).for_each(|r| r.reverse()); }
    Some((w as i32, h as i32, out))
}

/// The flattened picture stored in every Photoshop file (8 and 16 bit, grey, RGB or CMYK).
fn psd(b: &[u8]) -> Option<Picture> {
    if b.get(..4)? != b"8BPS" || be16(b, 4)? != 1 { return None; }
    let (channels, h, w, depth, mode) = (be16(b, 12)?, be32(b, 14)?, be32(b, 18)?, be16(b, 22)?, be16(b, 24)?);
    if !size_ok(w, h) || !(depth == 8 || depth == 16) || !(1..=56).contains(&channels) { return None; }
    let need = match mode { 1 => 1, 3 => 3, 4 => 4, _ => return None };
    if channels < need { return None; }
    let mut at = 26;
    for _ in 0..3 { at += 4 + be32(b, at)?; } // colour data, resources, layers
    let packing = be16(b, at)?;
    at += 2;
    let used = channels.min(need + usize::from(mode != 4));
    let bytes = depth / 8;
    let row = w * bytes;
    let mut planes = vec![vec![0u8; w * h]; used];
    match packing {
        0 => for (c, plane) in planes.iter_mut().enumerate() {
            let data = b.get(at + c * row * h..at + (c + 1) * row * h)?;
            for (d, s) in plane.iter_mut().zip(data.chunks(bytes)) { *d = s[0]; }
        },
        1 => {
            let table = at;
            let mut src = at + channels * h * 2;
            let mut line = Vec::with_capacity(row);
            for (c, plane) in planes.iter_mut().enumerate() {
                for y in 0..h {
                    let len = be16(b, table + (c * h + y) * 2)?;
                    let mut data = b.get(src..src + len)?;
                    src += len;
                    line.clear();
                    while line.len() < row {
                        let (&n, rest) = data.split_first()?;
                        data = rest;
                        if n < 128 {
                            line.extend_from_slice(data.get(..n as usize + 1)?);
                            data = &data[n as usize + 1..];
                        } else if n > 128 {
                            let (&v, rest) = data.split_first()?;
                            data = rest;
                            line.extend(std::iter::repeat_n(v, 257 - n as usize));
                        }
                    }
                    for x in 0..w { plane[y * w + x] = line[x * bytes]; }
                }
            }
        }
        _ => return None,
    }
    let out = (0..w * h).map(|i| {
        let v = |c: usize| planes[c][i];
        let alpha = if used > need { v(need) } else { 255 };
        match mode {
            1 => argb(v(0), v(0), v(0), alpha),
            3 => argb(v(0), v(1), v(2), alpha),
            _ => { let k = |c: usize| (v(c) as u32 * v(3) as u32 / 255) as u8; argb(k(0), k(1), k(2), 255) }
        }
    }).collect();
    Some((w as i32, h as i32, out))
}

fn qoi(b: &[u8]) -> Option<Picture> {
    if b.get(..4)? != b"qoif" { return None; }
    let (w, h) = (be32(b, 4)?, be32(b, 8)?);
    if !size_ok(w, h) { return None; }
    let (mut at, mut px, mut seen) = (14, [0u8, 0, 0, 255], [[0u8; 4]; 64]);
    let mut out = Vec::with_capacity(w * h);
    while out.len() < w * h {
        let tag = *b.get(at)?;
        at += 1;
        let mut run = 1;
        match tag {
            0xfe => { px[..3].copy_from_slice(b.get(at..at + 3)?); at += 3; }
            0xff => { px.copy_from_slice(b.get(at..at + 4)?); at += 4; }
            _ => match tag >> 6 {
                0 => px = seen[tag as usize],
                1 => for n in 0..3 { px[n] = px[n].wrapping_add((tag >> (4 - 2 * n)) & 3).wrapping_sub(2); },
                2 => {
                    let second = *b.get(at)?;
                    at += 1;
                    let green = (tag & 63).wrapping_sub(32);
                    px[0] = px[0].wrapping_add(green).wrapping_add(second >> 4).wrapping_sub(8);
                    px[1] = px[1].wrapping_add(green);
                    px[2] = px[2].wrapping_add(green).wrapping_add(second & 15).wrapping_sub(8);
                }
                _ => run = (tag & 63) as usize + 1,
            },
        }
        seen[(px[0] as usize * 3 + px[1] as usize * 5 + px[2] as usize * 7 + px[3] as usize * 11) % 64] = px;
        out.extend(std::iter::repeat_n(argb(px[0], px[1], px[2], px[3]), run));
    }
    out.truncate(w * h);
    Some((w as i32, h as i32, out))
}

/// PBM, PGM and PPM (P1 to P6).
fn pnm(b: &[u8]) -> Option<Picture> {
    let kind = b.get(1)?.checked_sub(b'0')?;
    if b[0] != b'P' || !(1..=6).contains(&kind) { return None; }
    let mut at = 2;
    let number = |at: &mut usize, single: bool| -> Option<usize> {
        loop {
            match *b.get(*at)? {
                b'#' => while *b.get(*at)? != b'\n' { *at += 1; },
                c if c.is_ascii_digit() => break,
                _ => *at += 1,
            }
        }
        let mut v = 0usize;
        while let Some(c) = b.get(*at).filter(|c| c.is_ascii_digit()) {
            v = v.checked_mul(10)?.checked_add((c - b'0') as usize)?;
            *at += 1;
            if single { break; }
        }
        Some(v)
    };
    let (w, h) = (number(&mut at, false)?, number(&mut at, false)?);
    let bitmap = kind == 1 || kind == 4;
    let max = if bitmap { 1 } else { number(&mut at, false)? };
    if !size_ok(w, h) || max == 0 || max > 65535 { return None; }
    let channels = if kind == 3 || kind == 6 { 3 } else { 1 };
    let mut values = Vec::with_capacity(w * h * channels);
    if kind <= 3 {
        for _ in 0..w * h * channels {
            let v = number(&mut at, bitmap)?;
            values.push(if bitmap { (1 - v.min(1)) * 255 } else { v.min(max) * 255 / max });
        }
    } else {
        at += 1;
        if bitmap {
            for y in 0..h { for x in 0..w { values.push(if b.get(at + y * w.div_ceil(8) + x / 8)? >> (7 - x % 8) & 1 == 1 { 0 } else { 255 }); } }
        } else {
            let size = if max > 255 { 2 } else { 1 };
            for s in b.get(at..at + w * h * channels * size)?.chunks(size) {
                let v = if size == 2 { u16::from_be_bytes([s[0], s[1]]) as usize } else { s[0] as usize };
                values.push(v.min(max) * 255 / max);
            }
        }
    }
    let out = values.chunks(channels).map(|c| {
        let (r, g, bl) = if channels == 3 { (c[0], c[1], c[2]) } else { (c[0], c[0], c[0]) };
        argb(r as u8, g as u8, bl as u8, 255)
    }).collect();
    Some((w as i32, h as i32, out))
}

/// Averages large pictures down so the card stays light on memory.
fn shrink((w, h, px): Picture, max: i32) -> Picture {
    let step = (w.max(h) + max - 1) / max;
    if step <= 1 { return (w, h, px); }
    let (nw, nh) = ((w / step).max(1), (h / step).max(1));
    let out = (0..nw * nh).map(|i| {
        let (mut sum, mut n) = ([0u64; 4], 0u64);
        for y in (i / nw * step)..((i / nw + 1) * step).min(h) {
            for x in (i % nw * step)..((i % nw + 1) * step).min(w) {
                let c = px[(y * w + x) as usize];
                for (k, s) in sum.iter_mut().enumerate() { *s += ((c >> (k * 8)) & 255) as u64; }
                n += 1;
            }
        }
        sum.iter().enumerate().fold(0u32, |a, (k, s)| a | ((s / n.max(1)) as u32) << (k * 8))
    }).collect();
    (nw, nh, out)
}

pub fn decode(ext: &str, bytes: &[u8]) -> Option<Picture> {
    let picture = match ext {
        "tga" => tga(bytes),
        "psd" => psd(bytes),
        "qoi" => qoi(bytes),
        "pbm" | "pgm" | "ppm" | "pnm" => pnm(bytes),
        _ => None,
    }?;
    Some(shrink(picture, 900))
}
