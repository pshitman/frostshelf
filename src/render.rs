//! Off-screen drawing: blurred glass backdrop, anti-aliased tiles, text.
use crate::shell::{w, Item, ICON};
use std::{cell::RefCell, collections::HashMap, ptr::null_mut};
use windows_sys::Win32::{Foundation::{RECT, SIZE}, Graphics::Gdi::*};

/// Tile positions, section headers (x, y, kind, count), content height, tile size.
/// Apps span the screen; folders, images and files sit side by side below them.
/// Coloured cards for the groups, flowing left to right: (card, group, tile columns),
/// and the height where the ordinary sections start.
pub fn group_cards(items: &[Item], width: i32, d: f32) -> (Vec<(RECT, usize, i32)>, i32) {
    let p = |v: f32| (v * d) as i32;
    let (tw, th, gap, pad, inner) = (p(92.0), p(88.0), p(8.0), p(32.0), p(14.0));
    let fit = ((width - 2 * pad - 2 * inner + gap) / (tw + gap)).clamp(1, 6);
    let (mut cards, mut x, mut y, mut row) = (Vec::new(), pad, p(64.0), 0);
    let mut i = 0;
    while i < items.len() && items[i].group > 0 {
        let group = items[i].group;
        let n = items[i..].iter().take_while(|t| t.group == group).count() as i32;
        i += n as usize;
        let cols = n.min(fit);
        let w = (cols * (tw + gap) - gap + 2 * inner).max(p(204.0));
        let h = p(40.0) + (n + cols - 1) / cols * (th + gap) + p(6.0);
        if x > pad && x + w > width - pad { x = pad; y += row + p(14.0); row = 0; }
        cards.push((RECT { left: x, top: y, right: x + w, bottom: y + h }, group, cols));
        x += w + p(14.0);
        row = row.max(h);
    }
    let end = if cards.is_empty() { y } else { y + row + p(18.0) };
    (cards, end)
}

pub fn layout(items: &[Item], width: i32, d: f32) -> (Vec<(i32, i32)>, Vec<(i32, i32, usize, usize)>, i32, (i32, i32)) {
    let p = |v: f32| (v * d) as i32;
    let (tw, th, gap, pad, sep) = (p(92.0), p(88.0), p(8.0), p(32.0), p(40.0));
    let count = |k| items.iter().filter(|i| i.group == 0 && i.kind == k).count();
    let (mut tiles, mut heads) = (Vec::new(), Vec::new());
    let (cards, start) = group_cards(items, width, d);
    for &(card, group, cols) in &cards {
        for i in 0..items.iter().filter(|t| t.group == group).count() as i32 {
            tiles.push((card.left + p(14.0) + i % cols * (tw + gap), card.top + p(40.0) + i / cols * (th + gap)));
        }
    }
    let mut block = |kind: usize, x: i32, y: i32, w: i32| {
        let n = count(kind);
        if n == 0 { return y; }
        let cols = ((w + gap) / (tw + gap)).max(1);
        heads.push((x, y, kind, n));
        for i in 0..n as i32 { tiles.push((x + i % cols * (tw + gap), y + p(28.0) + i / cols * (th + gap))); }
        y + p(28.0) + (n as i32 + cols - 1) / cols * (th + gap) + p(20.0)
    };
    let top = block(0, pad, start, width - 2 * pad);
    let below: Vec<usize> = (1..4).filter(|&k| count(k) > 0).collect();
    let m = (below.len() as i32).max(1);
    let col = (width - 2 * pad - (m - 1) * sep) / m;
    let mut bottom = top;
    for (n, &kind) in below.iter().enumerate() {
        bottom = bottom.max(block(kind, pad + n as i32 * (col + sep), top, col));
    }
    (tiles, heads, bottom + p(8.0), (tw, th))
}

/// Distance inside a rounded rectangle of size w x h, plus the outward normal there.
fn edge(x: f32, y: f32, w: f32, h: f32, radius: f32) -> (f32, f32, f32) {
    let (dx, dy) = (x - w / 2.0, y - h / 2.0);
    let (qx, qy) = (dx.abs() - (w / 2.0 - radius), dy.abs() - (h / 2.0 - radius));
    if qx > 0.0 && qy > 0.0 {
        let len = (qx * qx + qy * qy).sqrt();
        (radius - len, qx / len * dx.signum(), qy / len * dy.signum())
    } else if qx > qy { (radius - qx, dx.signum(), 0.0) } else { (radius - qy, 0.0, dy.signum()) }
}

/// Runs `f` on every row, split between the CPU cores.
fn rows<T: Send>(buf: &mut [T], width: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    static CORES: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let cores = *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()).min(8));
    let height = buf.len() / width;
    // Starting threads costs more than small jobs are worth.
    let parts = if buf.len() < 120_000 { 1 } else { cores };
    if parts == 1 {
        for (y, row) in buf.chunks_mut(width).enumerate() { f(y, row); }
        return;
    }
    let step = height.div_ceil(parts);
    std::thread::scope(|s| {
        for (n, block) in buf.chunks_mut(step * width).enumerate() {
            let f = &f;
            s.spawn(move || for (y, row) in block.chunks_mut(width).enumerate() { f(n * step + y, row); });
        }
    });
}

type Rgb = [f32; 3];

/// A small copy of the backdrop, sampled with bilinear filtering.
struct Small { px: Vec<Rgb>, w: usize, h: usize, scale: f32 }

impl Small {
    /// Box blur with running sums, so the cost does not grow with the radius.
    /// Three passes are close to a Gaussian.
    fn blur(&mut self, r: usize, passes: usize) {
        let (w, h) = (self.w, self.h);
        let norm = 1.0 / (2 * r + 1) as f32;
        for _ in 0..passes {
            let old = std::mem::take(&mut self.px);
            let mut tmp = vec![[0.0f32; 3]; w * h];
            rows(&mut tmp, w, |y, row| {
                let src = &old[y * w..(y + 1) * w];
                let at = |i: isize| src[i.clamp(0, w as isize - 1) as usize];
                let mut sum = [0.0f32; 3];
                for i in -(r as isize)..=r as isize { for n in 0..3 { sum[n] += at(i)[n]; } }
                for (x, out) in row.iter_mut().enumerate() {
                    for n in 0..3 { out[n] = sum[n] * norm; }
                    let (add, sub) = (at((x + r + 1) as isize), at(x as isize - r as isize));
                    for n in 0..3 { sum[n] += add[n] - sub[n]; }
                }
            });
            let row = |i: isize| { let y = i.clamp(0, h as isize - 1) as usize; &tmp[y * w..(y + 1) * w] };
            let mut sum = vec![[0.0f32; 3]; w];
            for i in -(r as isize)..=r as isize { for (s, p) in sum.iter_mut().zip(row(i)) { for n in 0..3 { s[n] += p[n]; } } }
            let mut out = old;
            for y in 0..h {
                let (add, sub) = (row((y + r + 1) as isize), row(y as isize - r as isize));
                for x in 0..w {
                    for n in 0..3 {
                        out[y * w + x][n] = sum[x][n] * norm;
                        sum[x][n] += add[x][n] - sub[x][n];
                    }
                }
            }
            self.px = out;
        }
    }

    /// Richer colour, then tinted so white text stays readable.
    fn grade(&mut self, gain: f32) {
        let w = self.w;
        rows(&mut self.px, w, |_, row| for p in row {
            let luma = 0.21 * p[0] + 0.72 * p[1] + 0.07 * p[2];
            // Bright patches are pulled down more than the rest.
            let soften = if luma * gain > 100.0 { (100.0 + (luma * gain - 100.0) * 0.3) / (luma * gain) } else { 1.0 };
            for v in p.iter_mut() { *v = ((luma + (*v - luma) * 1.55).clamp(0.0, 255.0) * gain * soften * 0.9).min(255.0); }
        });
    }

    /// `x`, `y` are in full-size pixels.
    #[inline]
    fn sample(&self, x: f32, y: f32) -> Rgb {
        let u = (x / self.scale - 0.5).clamp(0.0, (self.w - 1) as f32);
        let v = (y / self.scale - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (i, j) = ((u as usize).min(self.w - 2), (v as usize).min(self.h - 2));
        let (fx, fy) = (u - i as f32, v - j as f32);
        let p = j * self.w + i;
        let (a, b, c, d) = (self.px[p], self.px[p + 1], self.px[p + self.w], self.px[p + self.w + 1]);
        let mut out = [0.0; 3];
        for n in 0..3 {
            let top = a[n] + (b[n] - a[n]) * fx;
            out[n] = top + (c[n] + (d[n] - c[n]) * fx - top) * fy;
        }
        out
    }
}

/// How far a ray moves sideways after passing through a convex "squircle" bevel
/// (Snell's law, index of refraction 1.5). Entry i is at depth i / 255 of the bevel.
fn refraction(bevel: f32) -> [f32; 256] {
    let thickness = bevel * 1.9;
    std::array::from_fn(|i| {
        let t = (i as f32 / 255.0).max(0.02);
        let inv = 1.0 - t;
        let base = 1.0 - inv.powi(4);
        let height = base.powf(0.25);
        let slope = inv.powi(3) / base.powf(0.75) * thickness / bevel;
        let incident = slope.atan();
        let refracted = (incident.sin() / 1.5).asin();
        // Fade in over the outermost pixels so the rim does not alias.
        height * thickness * (incident - refracted).tan() * (i as f32 / 20.0).min(1.0)
    })
}

/// Light from the top left; a weaker reflection appears on the opposite side.
fn specular(inside: f32, nx: f32, ny: f32, t: f32) -> f32 {
    let facing = -(nx * 0.55 + ny * 0.835);
    let lit = facing.max(0.0).powi(2) + 0.65 * (-facing).max(0.0).powi(2);
    // The rim line is invisible a few pixels in, so skip its exponential there.
    let line = if inside < 6.0 { (-((inside - 1.1) / 1.1).powi(2)).exp() * (0.14 + 0.52 * lit) } else { 0.0 };
    let glow = (1.0 - t).max(0.0).powi(3) * (0.05 * lit);
    (line + glow).min(1.0)
}

/// Shape and tint of one piece of glass. `pill` is a second lens inside it.
pub struct Style { pub radius: f32, pub bevel: f32, pub luma: f32, pub pill: Option<RECT> }

/// A raised lens on top of already finished glass (the search field).
fn lens(px: &mut [u32], width: usize, r: RECT, d: f32) {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if r.left < 0 || r.top < 0 || w < 2 || h < 2 || r.right as usize > width || r.bottom as usize * width > px.len() { return; }
    let (w, h, left, top) = (w as usize, h as usize, r.left as usize, r.top as usize);
    let old: Vec<u32> = (0..h).flat_map(|y| px[(top + y) * width + left..][..w].to_vec()).collect();
    let bevel = h as f32 * 0.42;
    let bend = refraction(bevel);
    for y in 0..h {
        for x in 0..w {
            let (inside, nx, ny) = edge(x as f32 + 0.5, y as f32 + 0.5, w as f32, h as f32, h as f32 / 2.0);
            if inside <= -0.5 { continue; }
            let t = (inside / bevel).clamp(0.0, 1.0);
            let shift = bend[(t * 255.0) as usize] * 0.8;
            let shine = specular(inside / d.max(1.0), nx, ny, t);
            let cover = (inside + 0.5).clamp(0.0, 1.0);
            let sx = (x as f32 - nx * shift).round().clamp(0.0, w as f32 - 1.0) as usize;
            let sy = (y as f32 - ny * shift).round().clamp(0.0, h as f32 - 1.0) as usize;
            let (lensed, behind) = (old[sy * w + sx], old[y * w + x]);
            let mut out = 0;
            for s in [16, 8, 0] {
                let mut c = ((lensed >> s) & 255) as f32 * 0.86;
                c *= 1.0 + 0.7 * shine;
                let b = ((behind >> s) & 255) as f32;
                out |= ((b + (c - b) * cover) as u32).min(255) << s;
            }
            px[(top + y) * width + left + x] = out;
        }
    }
}

pub struct Layer { px: Vec<u32>, spans: Vec<(usize, usize)>, height: i32 }

impl Layer {
    /// The same tiles `dy` pixels lower and `alpha`/256 as opaque, for view transitions.
    pub fn risen(&self, dy: usize, alpha: u32) -> Layer {
        let width = self.px.len() / self.spans.len().max(1);
        let mut px = vec![0u32; self.px.len()];
        let mut spans = vec![(0, 0); self.spans.len()];
        for y in dy..self.spans.len() {
            spans[y] = self.spans[y - dy];
            for (out, &s) in px[y * width..(y + 1) * width].iter_mut().zip(&self.px[(y - dy) * width..]) {
                if s != 0 { *out = ((((s >> 8) & 0x00ff00ff) * alpha) & 0xff00ff00) | ((((s & 0x00ff00ff) * alpha) >> 8) & 0x00ff00ff); }
            }
        }
        Layer { px, spans, height: self.height }
    }
}

/// Red, green and blue in separate 16-bit lanes, so pixels can be summed with plain additions.
#[inline]
fn lanes(p: u32) -> u64 { let p = p as u64; (p & 0xff) | ((p & 0xff00) << 8) | ((p & 0xff0000) << 16) }

#[inline]
fn unpack(v: u64, k: f32) -> Rgb { [((v >> 32) & 0xffff) as f32 * k, ((v >> 16) & 0xffff) as f32 * k, (v & 0xffff) as f32 * k] }

/// Sums 2 x 2 blocks.
fn halve(sw: usize, sh: usize, get: impl Fn(usize, usize) -> u64 + Sync) -> (Vec<u64>, usize, usize) {
    let (w, h) = ((sw / 2).max(2), (sh / 2).max(2));
    let mut px = vec![0u64; w * h];
    rows(&mut px, w, |y, row| {
        let (y0, y1) = ((y * 2).min(sh - 1), (y * 2 + 1).min(sh - 1));
        for (x, out) in row.iter_mut().enumerate() {
            let (x0, x1) = ((x * 2).min(sw - 1), (x * 2 + 1).min(sw - 1));
            *out = get(x0, y0) + get(x1, y0) + get(x0, y1) + get(x1, y1);
        }
    });
    (px, w, h)
}

/// Richer colour, then tinted so white text stays readable.
#[inline]
fn graded(p: &mut Rgb, gain: f32) {
    let luma = 0.21 * p[0] + 0.72 * p[1] + 0.07 * p[2];
    // Bright patches are pulled down more than the rest.
    let soften = if luma * gain > 100.0 { (100.0 + (luma * gain - 100.0) * 0.3) / (luma * gain) } else { 1.0 };
    for v in p.iter_mut() { *v = ((luma + (*v - luma) * 1.55).clamp(0.0, 255.0) * gain * soften * 0.9).min(255.0); }
}

/// The lightly blurred, half-size picture seen bending at the rim. Only the outer
/// `margin` pixels are ever looked at, so only those are computed.
fn rim(sums: &[u64], w: usize, h: usize, margin: usize, gain: f32) -> Small {
    let mut px = vec![[0.0f32; 3]; w * h];
    let edge = margin / 2 + 2;
    rows(&mut px, w, |y, row| {
        let near = y < edge || y + edge >= h;
        let (above, below) = (y.saturating_sub(1), (y + 1).min(h - 1));
        for (x, out) in row.iter_mut().enumerate() {
            if !near && x >= edge && x + edge < w { continue; }
            let (left, right) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let mut sum = 0u64; // 9 values of at most 1020 each fit in a lane
            for v in [above, y, below] { sum += sums[v * w + left] + sums[v * w + x] + sums[v * w + right]; }
            let mut c = unpack(sum, 1.0 / 36.0);
            graded(&mut c, gain);
            *out = c;
        }
    });
    Small { px, w, h, scale: 2.0 }
}

/// Fine grain hides colour banding in smooth areas.
#[inline]
fn grain(x: usize, y: usize) -> f32 {
    let seed = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    let noise = (seed ^ (seed >> 15)).wrapping_mul(0x2C1B_3C6D) >> 24;
    noise as f32 / 255.0 * 3.0 - 1.5
}

/// The frosted centre, which is most of the panel: all three colours of a pixel at once.
#[cfg(target_arch = "x86_64")]
fn blend_row(out: &mut [u32], columns: &[(usize, f32)], line: &[Rgb], from: usize, y: usize) {
    use std::arch::x86_64::*;
    // SSE2 is part of every 64-bit x86 processor.
    unsafe {
        let load = |c: &Rgb| _mm_set_ps(0.0, c[2], c[1], c[0]);
        let (zero, full) = (_mm_setzero_ps(), _mm_set1_ps(255.0));
        for (n, (o, &(i, f))) in out.iter_mut().zip(columns).enumerate() {
            let a = load(&line[i]);
            let b = load(&line[i + 1]);
            let mixed = _mm_add_ps(a, _mm_mul_ps(_mm_sub_ps(b, a), _mm_set1_ps(f)));
            let lit = _mm_min_ps(_mm_max_ps(_mm_add_ps(mixed, _mm_set1_ps(grain(from + n, y))), zero), full);
            // Red goes to the third byte, green to the second, blue to the first.
            let ints = _mm_shuffle_epi32::<0b11_00_01_10>(_mm_cvttps_epi32(lit));
            let words = _mm_packs_epi32(ints, ints);
            *o = _mm_cvtsi128_si32(_mm_packus_epi16(words, words)) as u32 & 0x00ff_ffff;
        }
    }
}
#[cfg(not(target_arch = "x86_64"))]
fn blend_row(out: &mut [u32], columns: &[(usize, f32)], line: &[Rgb], from: usize, y: usize) {
    for (n, (o, &(i, f))) in out.iter_mut().zip(columns).enumerate() {
        let (a, b, g) = (line[i], line[i + 1], grain(from + n, y));
        let c = |k: usize| (a[k] + (b[k] - a[k]) * f + g).clamp(0.0, 255.0) as u32;
        *o = c(0) << 16 | c(1) << 8 | c(2);
    }
}

pub fn render_glass(src: &[u32], w: usize, h: usize, d: f32, style: &Style) -> Vec<u32> {
    let rgb = |p: u32| [((p >> 16) & 255) as f32, ((p >> 8) & 255) as f32, (p & 255) as f32];
    // Half size: what you see bending at the edge. Quarter size: the frosted centre.
    let (half, hw, hh) = halve(w, h, |x, y| lanes(src[y * w + x]));
    let (quarter, qw, qh) = halve(hw, hh, |x, y| half[y * hw + x]);
    let mut frost = Small { px: quarter.iter().map(|&v| unpack(v, 1.0 / 16.0)).collect(), w: qw, h: qh, scale: 4.0 };
    frost.blur(((2.6 * d) as usize).max(2), 3);
    let mean = frost.px.iter().map(|p| 0.21 * p[0] + 0.72 * p[1] + 0.07 * p[2]).sum::<f32>() / frost.px.len() as f32;
    let gain = (style.luma / mean.max(1.0)).min(1.0);
    frost.grade(gain);
    let bevel = style.bevel;
    let bend = refraction(bevel);
    // How far in from the border a bent ray can land.
    let reach = bend.iter().fold(0.0f32, |a, &b| a.max(b)) * 1.08 + bevel.max(style.radius);
    let clear = rim(&half, hw, hh, reach as usize + 4, gain);
    // Every row of the centre samples the same columns, so work them out once.
    let columns: Vec<(usize, f32)> = (0..w).map(|x| {
        let u = ((x as f32 + 0.5) / 4.0 - 0.5).clamp(0.0, (qw - 1) as f32);
        let i = (u as usize).min(qw - 2);
        (i, u - i as f32)
    }).collect();
    let mut out = vec![0u32; w * h];
    rows(&mut out, w, |y, row| {
        let fy = y as f32 + 0.5;
        let deep = |x: usize| {
            let fx = x as f32 + 0.5;
            x as f32 > bevel && y as f32 > bevel && fx < w as f32 - bevel - 1.0 && fy < h as f32 - bevel - 1.0
                && ((fx > style.radius && fx < w as f32 - style.radius) || (fy > style.radius && fy < h as f32 - style.radius))
        };
        let from = (0..w).position(deep).unwrap_or(w);
        let to = (0..w).rposition(deep).map_or(w, |x| x + 1);
        if from < to {
            // Blend the two source rows once, then only sideways for each pixel.
            let v = (fy / 4.0 - 0.5).clamp(0.0, (qh - 1) as f32);
            let j = (v as usize).min(qh - 2);
            let t = v - j as f32;
            let line: Vec<Rgb> = (0..qw).map(|i| {
                let (a, b) = (frost.px[j * qw + i], frost.px[(j + 1) * qw + i]);
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
            }).collect();
            blend_row(&mut row[from..to], &columns[from..to], &line, from, y);
        }
        for (x, o) in row.iter_mut().enumerate() {
            if x >= from && x < to { continue; }
            let fx = x as f32 + 0.5;
            let grain = grain(x, y);
            let (mut c, cover) = {
                let (inside, nx, ny) = edge(fx, fy, w as f32, h as f32, style.radius);
                if inside <= -0.5 { *o = src[y * w + x]; continue; }
                let t = (inside / bevel).clamp(0.0, 1.0);
                let mut c = if t >= 1.0 { frost.sample(fx, fy) } else {
                    let shift = bend[(t * 255.0) as usize];
                    let sharp = 1.0 - t * t * t;
                    let mut c = [0.0; 3];
                    // Red, green and blue bend by slightly different amounts.
                    for (n, k) in [0.93f32, 1.0, 1.08].into_iter().enumerate() {
                        let (sx, sy) = (fx - nx * shift * k, fy - ny * shift * k);
                        let soft = frost.sample(sx, sy)[n];
                        c[n] = soft + (clear.sample(sx, sy)[n] - soft) * sharp;
                    }
                    c
                };
                let shine = specular(inside / d.max(1.0), nx, ny, t);
                for v in &mut c { *v = (*v * (1.0 + 0.7 * shine)).min(255.0); }
                (c, (inside + 0.5).clamp(0.0, 1.0))
            };
            for v in &mut c { *v = (*v + grain).clamp(0.0, 255.0); }
            if cover < 1.0 {
                let behind = rgb(src[y * w + x]);
                for n in 0..3 { c[n] = behind[n] + (c[n] - behind[n]) * cover; }
            }
            *o = (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32;
        }
    });
    if let Some(pill) = style.pill { lens(&mut out, w, pill, d); }
    out
}

pub struct Canvas { pub dc: HDC, bmp: HBITMAP, bits: *mut u32, pub w: i32, pub h: i32 }
impl Drop for Canvas { fn drop(&mut self) { unsafe { DeleteDC(self.dc); DeleteObject(self.bmp); } } }

impl Canvas {
    pub unsafe fn new(w: i32, h: i32) -> Canvas {
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
        let dc = CreateCompatibleDC(null_mut());
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        assert!(!bmp.is_null());
        SelectObject(dc, bmp);
        Canvas { dc, bmp, bits: bits as *mut u32, w, h }
    }

    /// A copy of one part of the canvas; pixels outside repeat the nearest edge.
    /// Draws `paint` over `r` at the given opacity (GDI text has none of its own).
    pub fn faded(&self, r: RECT, alpha: f32, paint: impl FnOnce()) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let before = self.crop(r.left, r.top, w, h);
        paint();
        let a = (alpha.clamp(0.0, 1.0) * 256.0) as u32;
        let px = self.px();
        for y in 0..h {
            for x in 0..w {
                let (old, p) = (before[(y * w + x) as usize], &mut px[((r.top + y) * self.w + r.left + x) as usize]);
                let rb = ((old & 0x00ff00ff) * (256 - a) + (*p & 0x00ff00ff) * a) >> 8;
                let g = ((old & 0x0000ff00) * (256 - a) + (*p & 0x0000ff00) * a) >> 8;
                *p = (rb & 0x00ff00ff) | (g & 0x0000ff00);
            }
        }
    }

    pub fn crop(&self, x: i32, y: i32, w: i32, h: i32) -> Vec<u32> {
        let px = self.px();
        (0..w * h).map(|i| px[((y + i / w).clamp(0, self.h - 1) * self.w + (x + i % w).clamp(0, self.w - 1)) as usize]).collect()
    }

    /// Fills the canvas with a finished image of the same size.
    pub fn copy_from(&self, src: &[u32]) -> bool {
        let fits = src.len() == self.px().len();
        if fits { self.px().copy_from_slice(src); }
        fits
    }

    pub fn px(&self) -> &mut [u32] { unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) } }

    /// Liquid glass from a snapshot of what is behind: frosted centre, clear
    /// refracting bevel with colour dispersion, lit rim and smooth round corners.
    /// Returns None when nothing behind has changed since the last call.
    pub unsafe fn glass(&self, x: i32, y: i32, d: f32, style: &Style, seen: &mut u64) -> Option<Vec<u32>> {
        let screen = GetDC(null_mut());
        let copied = BitBlt(self.dc, 0, 0, self.w, self.h, screen, x, y, SRCCOPY);
        ReleaseDC(null_mut(), screen);
        GdiFlush();
        if copied == 0 && *seen != 0 { return None; }
        let hash = self.px().iter().step_by(5).fold(0xcbf29ce484222325u64, |h, &p| (h ^ p as u64).wrapping_mul(0x100000001b3));
        if hash == *seen { return None; }
        *seen = hash;
        Some(render_glass(self.px(), self.w as usize, self.h as usize, d, style))
    }

    pub fn round(&self, r: RECT, radius: f32, color: u32, alpha: f32) {
        let px = self.px();
        let blend = |p: &mut u32, a: u32| {
            let inv = 256 - a;
            let rb = ((*p & 0x00ff00ff) * inv + (color & 0x00ff00ff) * a) >> 8;
            let g = ((*p & 0x0000ff00) * inv + (color & 0x0000ff00) * a) >> 8;
            *p = (rb & 0x00ff00ff) | (g & 0x0000ff00);
        };
        let (x0, x1) = (r.left.max(0), r.right.min(self.w));
        // Only the corner columns need a square root; the middle of a row has one alpha.
        let left = ((r.left as f32 + radius).ceil() as i32).clamp(x0, x1.max(x0));
        let right = ((r.right as f32 - radius).floor() as i32).clamp(left, x1.max(left));
        for y in r.top.max(0)..r.bottom.min(self.h) {
            let cy = y as f32 + 0.5;
            let dy = (r.top as f32 + radius - cy).max(cy - (r.bottom as f32 - radius)).max(0.0);
            let cover = |dx: f32| ((radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0) * alpha * 256.0) as u32;
            let at = (y * self.w) as usize;
            for x in (x0..left).chain(right..x1) {
                let cx = x as f32 + 0.5;
                let dx = (r.left as f32 + radius - cx).max(cx - (r.right as f32 - radius)).max(0.0);
                blend(&mut px[at + x as usize], cover(dx));
            }
            if left < right {
                let a = cover(0.0);
                for p in &mut px[at + left as usize..at + right as usize] { blend(p, a); }
            }
        }
    }

    /// Area-averaged downscale of a premultiplied icon, blended over the canvas.
    fn icon(&self, x: i32, y: i32, size: i32, src: &[u32]) {
        if src.len() != ICON * ICON {
            return self.round(RECT { left: x, top: y, right: x + size, bottom: y + size }, size as f32 / 5.0, 0xffffff, 0.12);
        }
        let n = size as usize;
        let span = |i: usize| (i * ICON / n, ((i + 1) * ICON / n).max(i * ICON / n + 1));
        let px = self.px();
        for j in 0..n { for i in 0..n {
            let (dx, dy) = (x + i as i32, y + j as i32);
            if dx < 0 || dy < 0 || dx >= self.w || dy >= self.h { continue; }
            let ((a, b), (c, d)) = (span(i), span(j));
            let mut sum = [0u32; 4];
            for v in c..d { for u in a..b { for k in 0..4 { sum[k] += (src[v * ICON + u] >> (k * 8)) & 255; } } }
            let count = ((b - a) * (d - c)) as u32;
            let s = sum.map(|v| v / count);
            let p = &mut px[(dy * self.w + dx) as usize];
            let mix = |k: usize| (s[k] + ((*p >> (k * 8)) & 255) * (255 - s[3]) / 255).min(255);
            *p = mix(2) << 16 | mix(1) << 8 | mix(0);
        }}
    }

    pub unsafe fn glyph(&self, g: &str, r: RECT, size: f32, color: u32) {
        self.draw_text("Segoe MDL2 Assets", &w(g), r, size, 400, color, DT_LEFT);
    }

    pub unsafe fn text(&self, t: &[u16], r: RECT, size: f32, weight: i32, color: u32, flags: u32) {
        self.draw_text("Segoe UI", t, r, size, weight, color, flags);
    }

    pub unsafe fn draw_text(&self, face: &str, t: &[u16], mut r: RECT, size: f32, weight: i32, color: u32, flags: u32) {
        // Creating a font is slow, so each one is made once and kept.
        thread_local!(static FONTS: RefCell<HashMap<(String, i32, i32), isize>> = RefCell::default());
        let font = FONTS.with_borrow_mut(|f| *f.entry((face.to_string(), size as i32, weight)).or_insert_with(||
            CreateFontW(-(size as i32), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 4, 0, w(face).as_ptr()) as isize)) as HFONT;
        let old = SelectObject(self.dc, font);
        SetBkMode(self.dc, TRANSPARENT as _);
        SetTextColor(self.dc, color);
        DrawTextW(self.dc, t.as_ptr(), -1, &mut r, flags | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
        SelectObject(self.dc, old);
        GdiFlush();
    }

    /// Fixed-width text for source code.
    pub unsafe fn mono(&self, t: &[u16], r: RECT, size: f32, color: u32) {
        self.draw_text("Consolas", t, r, size, 400, color, DT_LEFT);
    }

    /// Width of one fixed-width character.
    pub unsafe fn advance(&self, size: f32) -> f32 {
        let font = CreateFontW(-(size as i32), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, w("Consolas").as_ptr());
        let old = SelectObject(self.dc, font);
        let mut s: SIZE = std::mem::zeroed();
        GetTextExtentPoint32W(self.dc, w("0000000000").as_ptr(), 10, &mut s);
        SelectObject(self.dc, old);
        DeleteObject(font);
        s.cx as f32 / 10.0
    }

    /// A picture fitted inside `r` (never enlarged more than twice), with round corners.
    pub fn picture(&self, r: RECT, sw: i32, sh: i32, src: &[u32], radius: f32) {
        if sw < 1 || sh < 1 || src.len() < (sw * sh) as usize { return; }
        let k = ((r.right - r.left) as f32 / sw as f32).min((r.bottom - r.top) as f32 / sh as f32).min(2.0);
        let (w, h) = ((sw as f32 * k) as i32, (sh as f32 * k) as i32);
        let (left, top) = ((r.left + r.right - w) / 2, (r.top + r.bottom - h) / 2);
        let px = self.px();
        for j in 0..h {
            let y = top + j;
            if y < 0 || y >= self.h { continue; }
            for i in 0..w {
                let x = left + i;
                if x < 0 || x >= self.w { continue; }
                let inside = edge(i as f32 + 0.5, j as f32 + 0.5, w as f32, h as f32, radius).0;
                if inside <= -0.5 { continue; }
                // Average four samples so reduced pictures stay smooth.
                let mut sum = [0u32; 4];
                for (ox, oy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                    let u = (((i as f32 + ox) / k) as i32).min(sw - 1);
                    let v = (((j as f32 + oy) / k) as i32).min(sh - 1);
                    let c = src[(v * sw + u) as usize];
                    for (n, s) in sum.iter_mut().enumerate() { *s += (c >> (n * 8)) & 255; }
                }
                let cover = (inside + 0.5).clamp(0.0, 1.0);
                let alpha = (sum[3] / 4) as f32 * cover;
                let p = &mut px[(y * self.w + x) as usize];
                let mix = |n: usize| ((sum[n] / 4) as f32 * cover + ((*p >> (n * 8)) & 255) as f32 * (1.0 - alpha / 255.0)).min(255.0) as u32;
                *p = mix(2) << 16 | mix(1) << 8 | mix(0);
            }
        }
    }


    pub unsafe fn button(&self, d: f32) {
        self.px().fill(0x2a2430);
        let s = self.w;
        for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (x, y) = (s * 3 / 10 + i * s / 5 + i * 2, s * 3 / 10 + j * s / 5 + j * 2);
            self.round(RECT { left: x, top: y, right: x + s / 5, bottom: y + s / 5 }, 3.0 * d, 0xffffff, 0.85);
        }
    }

    /// Shows the part of `card` that `shape` uncovers, at its real size and place
    /// (`panel` is where the card will end up), with the button picture laid over it
    /// at the given opacity. Nothing behind the glass is stretched or squeezed.
    pub fn morph(&self, card: &Canvas, button: &Canvas, panel: RECT, shape: RECT, over: f32) {
        let (w, h) = (shape.right - shape.left, shape.bottom - shape.top);
        if w < 1 || h < 1 || card.w < 1 || card.h < 1 { return; }
        let (src, icon) = (card.px(), button.px());
        let (cw, ch, bw, bh) = (card.w as usize, card.h as usize, button.w as usize, button.h as usize);
        let top = shape.top.clamp(0, self.h) as usize;
        let bottom = shape.bottom.clamp(0, self.h) as usize;
        let (left, right) = (shape.left.clamp(0, self.w), shape.right.clamp(0, self.w));
        if top >= bottom || left >= right { return; }
        let width = self.w as usize;
        let over = (over.clamp(0.0, 1.0) * 256.0) as u32;
        rows(&mut self.px()[top * width..bottom * width], width, |n, row| {
            let y = (top + n) as i32;
            // The small overshoot reaches just past the card: repeat its edge there.
            let line = &src[(y - panel.top).clamp(0, ch as i32 - 1) as usize * cw..][..cw];
            let by = ((y - shape.top) as usize * bh / h as usize).min(bh - 1);
            let mix = |p: u32, q: u32, f: u32| {
                let rb = ((p & 0xff00ff) * (256 - f) + (q & 0xff00ff) * f) >> 8;
                let g = ((p & 0x00ff00) * (256 - f) + (q & 0x00ff00) * f) >> 8;
                (rb & 0xff00ff) | (g & 0x00ff00)
            };
            for x in left..right {
                let mut c = line[(x - panel.left).clamp(0, cw as i32 - 1) as usize];
                if over > 0 { c = mix(c, icon[by * bw + ((x - shape.left) as usize * bw / w as usize).min(bw - 1)], over); }
                row[x as usize] = c;
            }
        });
    }

    /// Tiles as a transparent layer (premultiplied). Drawn over black and over
    /// white: the difference gives the alpha, including for text edges.
    pub unsafe fn sheet(&self, items: &[Item], d: f32) -> Layer {
        let p = |v: f32| (v * d) as i32;
        let (tiles, heads, height, (tw, th)) = layout(items, self.w, d);
        let height = height.max(self.h);
        let draw = |fill: u32| {
            let c = Canvas::new(self.w, height);
            c.px().fill(fill);
            for (card, group, _) in group_cards(items, self.w, d).0 {
                let Some(g) = crate::groups::GROUPS.lock().unwrap().get(group - 1).cloned() else { continue };
                c.round(card, 24.0 * d, g.color, 0.27);
                c.round(RECT { left: card.left + p(24.0), top: card.top, right: card.right - p(24.0), bottom: card.top + 1 }, 0.0, 0xffffff, 0.45);
                c.round(RECT { left: card.left + p(16.0), top: card.top + p(15.0), right: card.left + p(26.0), bottom: card.top + p(25.0) }, 5.0 * d, g.color, 1.0);
                c.text(&w(&g.name), RECT { left: card.left + p(34.0), top: card.top + p(10.0), right: card.right - p(12.0), bottom: card.top + p(34.0) }, 14.0 * d, 600, 0xffffff, 0);
            }
            for (it, &(x, y)) in items.iter().zip(&tiles) {
                c.icon(x + (tw - p(40.0)) / 2, y + p(14.0), p(40.0), &it.icon);
                c.text(&it.name, RECT { left: x + p(6.0), top: y + p(62.0), right: x + tw - p(6.0), bottom: y + th }, 12.0 * d, 400, 0xffffff, DT_CENTER);
            }
            for &(x, y, kind, n) in &heads {
                let t = w(&format!("{}  {n}", ["Apps", "Folders", "Images", "Files"][kind]));
                c.text(&t, RECT { left: x, top: y, right: c.w, bottom: y + p(22.0) }, 13.0 * d, 600, 0xf0f0f0, DT_LEFT);
            }
            c
        };
        let (black, white) = (draw(0), draw(0xffffff));
        let px: Vec<u32> = black.px().iter().zip(white.px().iter()).map(|(&k, &l)| {
            let alpha = 255 - ((l >> 8) & 255).saturating_sub((k >> 8) & 255);
            // Premultiplied colour may never exceed alpha, or blending would overflow.
            let c = |s: u32| ((k >> s) & 255).min(alpha) << s;
            alpha << 24 | c(16) | c(8) | c(0)
        }).collect();
        // Remember where each row has something, so blending can skip the rest.
        let spans = px.chunks(self.w as usize).map(|row| {
            let first = row.iter().position(|&p| p >> 24 != 0).unwrap_or(0);
            let last = row.iter().rposition(|&p| p >> 24 != 0).map_or(0, |i| i + 1);
            (first, last)
        }).collect();
        Layer { px, spans, height }
    }

    pub unsafe fn compose(&self, layer: &Layer, back: &[u32], items: &[Item], scroll: i32, hover: Option<usize>, query: &[u16], note: &str, d: f32) {
        let p = |v: f32| (v * d) as i32;
        let (cw, ch, band) = (self.w as usize, self.h as usize, p(26.0) as usize);
        let scroll = scroll.clamp(0, layer.height - self.h);
        let (top, bottom, fade) = (p(56.0) as usize, ch.saturating_sub(band), p(18.0).max(1) as usize);
        let more = (layer.height - self.h - scroll) as usize;
        rows(self.px(), cw, |row, out| {
            out.copy_from_slice(&back[row * cw..(row + 1) * cw]);
            if row < top || row >= bottom { return; }
            // Tiles melt away at the top and bottom instead of being cut off.
            let mut vis = 256usize;
            if (scroll as usize) > 0 && row - top < fade { vis = (row - top) * 256 / fade; }
            if more > 0 && bottom - row < fade { vis = vis.min((bottom - row) * 256 / fade); }
            let vis = vis as u32;
            let y = row + scroll as usize;
            let (a0, a1) = layer.spans[y];
            let (from, to) = (a0.max(band), a1.min(cw - band));
            if from >= to { return; }
            for (under, &s) in out[from..to].iter_mut().zip(&layer.px[y * cw + from..y * cw + to]) {
                let mut s = s;
                if s >> 24 == 0 { continue; }
                if vis < 256 {
                    s = ((((s >> 8) & 0x00ff00ff) * vis) & 0xff00ff00) | ((((s & 0x00ff00ff) * vis) >> 8) & 0x00ff00ff);
                }
                let mut inv = 255 - (s >> 24);
                inv += inv >> 7;
                let rb = (((*under & 0x00ff00ff) * inv) >> 8) & 0x00ff00ff;
                let g = (((*under & 0x0000ff00) * inv) >> 8) & 0x0000ff00;
                *under = (s & 0x00ffffff) + (rb | g);
            }
        });
        if let Some(i) = hover.filter(|&i| i < items.len()) {
            let (tiles, _, _, (tw, th)) = layout(items, self.w, d);
            let (x, y) = (tiles[i].0, tiles[i].1 - scroll);
            if y >= p(56.0) && y + th <= self.h - p(26.0) {
                self.round(RECT { left: x, top: y, right: x + tw, bottom: y + th }, 20.0 * d, 0x000000, 0.28);
                self.icon(x + (tw - p(46.0)) / 2, y + p(11.0), p(46.0), &items[i].icon);
                self.text(&items[i].name, RECT { left: x + p(6.0), top: y + p(62.0), right: x + tw - p(6.0), bottom: y + th }, 12.0 * d, 400, 0xffffff, DT_CENTER);
            }
        }
        self.text(&w("FrostShelf"), RECT { left: p(44.0), top: p(15.0), right: self.w, bottom: p(46.0) }, 18.0 * d, 600, 0xffffff, DT_LEFT);
        // Search text; the glass pill under it is part of the backdrop.
        let pill = search_pill(self.w, d);
        self.glyph("\u{E721}", RECT { left: pill.left + p(14.0), top: p(20.0), right: pill.left + p(34.0), bottom: pill.bottom }, 14.0 * d, 0xe0dada);
        let mut shown = if query.is_empty() { w("Search…") } else { query.to_vec() };
        if !query.is_empty() { shown.push(0); }
        let color = if query.is_empty() { 0xd0c8ca } else { 0xffffff };
        self.text(&shown, RECT { left: pill.left + p(42.0), top: p(17.0), right: pill.right - p(14.0), bottom: pill.bottom }, 14.0 * d, 400, color, DT_LEFT);
        self.text(&w(note), RECT { left: pill.right, top: p(18.0), right: self.w - p(46.0), bottom: p(46.0) }, 12.0 * d, 400, 0xd0c8c8, DT_RIGHT);
        if items.is_empty() { self.text(&w(if note.starts_with("Recycle Bin is empty") { "" } else if query.is_empty() { "Loading…" } else { "No results" }), RECT { left: 0, top: p(80.0), right: self.w, bottom: p(120.0) }, 14.0 * d, 400, 0xffffff, DT_CENTER); }
    }
}

/// The search field in the middle of the header.
pub fn search_pill(width: i32, d: f32) -> RECT {
    let p = |v: f32| (v * d) as i32;
    RECT { left: width / 2 - p(180.0), top: p(10.0), right: width / 2 + p(180.0), bottom: p(46.0) }
}

/// The large panel.
pub fn panel_style(width: i32, d: f32) -> Style {
    Style { radius: 44.0 * d, bevel: 42.0 * d, luma: 80.0, pill: Some(search_pill(width, d)) }
}
