//! Image preprocessing, body mask/distance transform and sampling helpers.

use ndarray::Array2;

use crate::imaging::apply_clahe;

use super::params::Params;

// ---------------------------------------------------------------------------
// Low-level numeric helpers
// ---------------------------------------------------------------------------

fn reflect101(index: i32, len: i32) -> usize {
    if len <= 1 {
        return 0;
    }
    let period = 2 * (len - 1);
    let mut value = index % period;
    if value < 0 {
        value += period;
    }
    if value >= len {
        value = period - value;
    }
    value as usize
}

fn percentile_f32(values: &mut [f32], q: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    if values.len() == 1 {
        return values[0] as f64;
    }
    let pos = (values.len() - 1) as f64 * q / 100.0;
    let lo = pos.floor() as usize;
    let hi = (pos.ceil() as usize).min(values.len() - 1);
    let frac = pos - lo as f64;
    values.select_nth_unstable_by(lo, |a, b| a.total_cmp(b));
    let a = values[lo] as f64;
    if hi == lo {
        return a;
    }
    values.select_nth_unstable_by(hi, |a, b| a.total_cmp(b));
    let b = values[hi] as f64;
    a * (1.0 - frac) + b * frac
}

fn gaussian_blur_u8(src: &[u8], w: usize, h: usize, sigma: f64) -> Vec<u8> {
    if w == 0 || h == 0 || sigma <= 1e-9 {
        return src.to_vec();
    }
    // Python cv2.GaussianBlur operates on the original uint8 image with
    // ksize=0: for CV_8U OpenCV uses ksize = cvRound(sigma*6 + 1) | 1.
    let ksize = ((sigma * 6.0 + 1.0).round_ties_even() as i32).max(1) | 1;
    let radius = ksize / 2;
    let mut kernel = Vec::with_capacity((2 * radius + 1) as usize);
    let mut sum = 0.0f64;
    for i in -radius..=radius {
        let value = (-(i as f64 * i as f64) / (2.0 * sigma * sigma)).exp();
        kernel.push(value as f64);
        sum += value;
    }
    for value in kernel.iter_mut() {
        *value /= sum;
    }
    let r = radius as usize;
    let mut horizontal = vec![0.0f64; w * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let dst = &mut horizontal[y * w..(y + 1) * w];
        for x in 0..w {
            let mut acc = 0.0f64;
            for (tap, &weight) in kernel.iter().enumerate() {
                let sx = reflect101(x as i32 + tap as i32 - r as i32, w as i32);
                acc += row[sx] as f64 * weight;
            }
            dst[x] = acc;
        }
    }
    let mut output = vec![0u8; w * h];
    for y in 0..h {
        let dst = &mut output[y * w..(y + 1) * w];
        for x in 0..w {
            let mut acc = 0.0f64;
            for (tap, &weight) in kernel.iter().enumerate() {
                let sy = reflect101(y as i32 + tap as i32 - r as i32, h as i32);
                acc += horizontal[sy * w + x] * weight;
            }
            dst[x] = acc.round_ties_even().clamp(0.0, 255.0) as u8;
        }
    }
    output
}

pub(super) fn sobel_normalized_preprocess(
    gray: &[f32],
    w: usize,
    h: usize,
    sigma: f64,
    params: &Params,
) -> (Vec<f32>, Vec<f32>) {
    let gray_u8: Vec<u8> = gray
        .iter()
        .map(|value| value.round_ties_even().clamp(0.0, 255.0) as u8)
        .collect();
    let blurred = gaussian_blur_u8(&gray_u8, w, h, sigma);
    let arr = match Array2::from_shape_vec((h, w), blurred) {
        Ok(array) => array,
        Err(_) => return (vec![0.0f32; w * h], vec![0.0f32; w * h]),
    };
    let clahe = apply_clahe(&arr, params.clahe_clip, params.clahe_grid);
    let xf: Vec<f32> = clahe.iter().map(|&v| v as f32).collect();

    let mut xm1 = vec![0usize; w];
    let mut xp1 = vec![0usize; w];
    let mut ym1 = vec![0usize; h];
    let mut yp1 = vec![0usize; h];
    for x in 0..w {
        xm1[x] = reflect101(x as i32 - 1, w as i32);
        xp1[x] = reflect101(x as i32 + 1, w as i32);
    }
    for y in 0..h {
        ym1[y] = reflect101(y as i32 - 1, h as i32);
        yp1[y] = reflect101(y as i32 + 1, h as i32);
    }

    let mut gx = vec![0.0f32; w * h];
    let mut gy = vec![0.0f32; w * h];
    let mut mag = vec![0.0f32; w * h];
    for y in 0..h {
        let row = y * w;
        let r_top = ym1[y] * w;
        let r_bot = yp1[y] * w;
        for x in 0..w {
            let xl = xm1[x];
            let xr = xp1[x];
            // Matches cv2.Sobel(ksize=3) correlation convention.
            let gxx = xf[r_top + xr]
                + 2.0 * xf[row + xr]
                + xf[r_bot + xr]
                - xf[r_top + xl]
                - 2.0 * xf[row + xl]
                - xf[r_bot + xl];
            let gyy = xf[r_bot + xl]
                + 2.0 * xf[r_bot + x]
                + xf[r_bot + xr]
                - xf[r_top + xl]
                - 2.0 * xf[r_top + x]
                - xf[r_top + xr];
            let idx = row + x;
            gx[idx] = gxx;
            gy[idx] = gyy;
            mag[idx] = (gxx * gxx + gyy * gyy).sqrt();
        }
    }

    let mut sorted_mag = mag.clone();
    let mref = (percentile_f32(&mut sorted_mag, params.mref_pct) * params.mref_scale).max(1e-3)
        as f32;
    let mut out_x = vec![0.0f32; w * h];
    let mut out_y = vec![0.0f32; w * h];
    for i in 0..w * h {
        let m = mag[i];
        let wmag = m / (m + mref);
        let inv = 1.0 / (m + 1e-6);
        out_x[i] = gx[i] * inv * wmag;
        out_y[i] = gy[i] * inv * wmag;
    }
    (out_x, out_y)
}

// ---------------------------------------------------------------------------
// Body mask and distance transform
// ---------------------------------------------------------------------------

fn binary_open_square(mask: &[bool], w: usize, h: usize, radius: i32) -> Vec<bool> {
    if w == 0 || h == 0 || radius <= 0 {
        return mask.to_vec();
    }
    let r = radius;
    let mut horizontal = vec![false; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut all = true;
            for dx in -r..=r {
                let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                if !mask[row + sx] {
                    all = false;
                    break;
                }
            }
            horizontal[row + x] = all;
        }
    }
    let mut eroded = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut all = true;
            for dy in -r..=r {
                let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                if !horizontal[sy * w + x] {
                    all = false;
                    break;
                }
            }
            eroded[y * w + x] = all;
        }
    }
    let mut hdil = vec![false; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut any = false;
            for dx in -r..=r {
                let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                if eroded[row + sx] {
                    any = true;
                    break;
                }
            }
            hdil[row + x] = any;
        }
    }
    let mut out = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut any = false;
            for dy in -r..=r {
                let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                if hdil[sy * w + x] {
                    any = true;
                    break;
                }
            }
            out[y * w + x] = any;
        }
    }
    out
}

fn largest_component_8(mask: &[bool], w: usize, h: usize) -> Option<Vec<bool>> {
    let n = w * h;
    let mut labels = vec![0u32; n];
    let mut next_label = 1u32;
    let mut best_label = 0u32;
    let mut best_area = 0usize;
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..n {
        if !mask[start] || labels[start] != 0 {
            continue;
        }
        let label = next_label;
        next_label += 1;
        let mut area = 0usize;
        labels[start] = label;
        stack.push(start);
        while let Some(idx) = stack.pop() {
            area += 1;
            let x = idx % w;
            let y = idx / w;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let nidx = ny as usize * w + nx as usize;
                    if mask[nidx] && labels[nidx] == 0 {
                        labels[nidx] = label;
                        stack.push(nidx);
                    }
                }
            }
        }
        if area > best_area {
            best_area = area;
            best_label = label;
        }
    }
    if best_label == 0 {
        None
    } else {
        Some(labels.iter().map(|&l| l == best_label).collect())
    }
}

fn fill_holes(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let n = w * h;
    if n == 0 {
        return Vec::new();
    }
    let mut visited = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    // cv2.floodFill default connectivity is 4.
    for x in 0..w {
        for y in [0usize, h - 1] {
            let idx = y * w + x;
            if !mask[idx] && !visited[idx] {
                visited[idx] = true;
                stack.push(idx);
            }
        }
    }
    for y in 0..h {
        for x in [0usize, w - 1] {
            let idx = y * w + x;
            if !mask[idx] && !visited[idx] {
                visited[idx] = true;
                stack.push(idx);
            }
        }
    }
    while let Some(idx) = stack.pop() {
        let x = idx % w;
        let y = idx / w;
        if x > 0 {
            let nidx = idx - 1;
            if !mask[nidx] && !visited[nidx] {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if x + 1 < w {
            let nidx = idx + 1;
            if !mask[nidx] && !visited[nidx] {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if y > 0 {
            let nidx = idx - w;
            if !mask[nidx] && !visited[nidx] {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if y + 1 < h {
            let nidx = idx + w;
            if !mask[nidx] && !visited[nidx] {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
    }
    visited.iter().map(|&v| !v).collect()
}

fn dt1d(f: &[f64], out: &mut [f64]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f64; n + 1];
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    for q in 1..n {
        loop {
            let qf = q as f64;
            let vkf = v[k] as f64;
            let s = ((f[q] + qf * qf) - (f[v[k]] + vkf * vkf)) / (2.0 * (qf - vkf));
            if s <= z[k] && k > 0 {
                k -= 1;
            } else {
                if s <= z[k] && k == 0 {
                    // Should not normally happen; keep envelope valid.
                }
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f64::INFINITY;
                break;
            }
        }
    }
    k = 0;
    for q in 0..n {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let d = q as f64 - v[k] as f64;
        out[q] = d * d + f[v[k]];
    }
}

fn distance_transform_edt(mask: &[bool], w: usize, h: usize) -> Vec<f32> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let inf = 1e15f64;
    let mut rows = vec![0.0f64; w * h];
    let mut f = vec![0.0f64; w.max(h)];
    let mut out = vec![0.0f64; w.max(h)];
    for y in 0..h {
        for x in 0..w {
            f[x] = if mask[y * w + x] { inf } else { 0.0 };
        }
        dt1d(&f[..w], &mut out[..w]);
        rows[y * w..(y + 1) * w].copy_from_slice(&out[..w]);
    }
    let mut result = vec![0.0f32; w * h];
    for x in 0..w {
        for y in 0..h {
            f[y] = rows[y * w + x];
        }
        dt1d(&f[..h], &mut out[..h]);
        for y in 0..h {
            result[y * w + x] = out[y].max(0.0).sqrt() as f32;
        }
    }
    result
}

pub(super) struct BodyResult {
    pub(super) mask: Vec<bool>,
    pub(super) dt: Vec<f32>,
    pub(super) bg: usize,
}

pub(super) fn body_region(gray: &[f32], w: usize, h: usize) -> BodyResult {
    let mut hist = [0.0f64; 256];
    for &v in gray {
        let bin = v.round_ties_even().clamp(0.0, 255.0) as usize;
        hist[bin] += 1.0;
    }
    let mut hs = [0.0f64; 256];
    for i in 0..256 {
        let mut acc = 0.0f64;
        for j in -3i32..=3 {
            let idx = i as i32 + j;
            if idx >= 0 && idx < 256 {
                acc += hist[idx as usize];
            }
        }
        hs[i] = acc / 7.0;
    }
    let mut bg = 0usize;
    let mut best = f64::NEG_INFINITY;
    for (i, &value) in hs.iter().enumerate() {
        if value > best {
            best = value;
            bg = i;
        }
    }
    let mut mask = vec![false; w * h];
    for (i, &v) in gray.iter().enumerate() {
        if (v - bg as f32).abs() > 18.0 {
            mask[i] = true;
        }
    }
    let b = 8usize.min(h / 8).min(w / 8);
    if b > 0 {
        for y in 0..b {
            for x in 0..w {
                mask[y * w + x] = false;
                mask[(h - 1 - y) * w + x] = false;
            }
        }
        for y in 0..h {
            for x in 0..b {
                mask[y * w + x] = false;
                mask[y * w + (w - 1 - x)] = false;
            }
        }
    }
    let opened = binary_open_square(&mask, w, h, 3);
    let Some(largest) = largest_component_8(&opened, w, h) else {
        let dt = distance_transform_edt(&opened, w, h);
        return BodyResult {
            mask: opened,
            dt,
            bg,
        };
    };
    let filled = fill_holes(&largest, w, h);
    let dt = distance_transform_edt(&filled, w, h);
    BodyResult {
        mask: filled,
        dt,
        bg,
    }
}

// ---------------------------------------------------------------------------
// Downsampling (area interpolation)
// ---------------------------------------------------------------------------

pub(super) fn resize_area(src: &[f32], w: usize, h: usize, nw: usize, nh: usize) -> Vec<f32> {
    if w == 0 || h == 0 || nw == 0 || nh == 0 {
        return Vec::new();
    }
    if w == nw && h == nh {
        return src.to_vec();
    }
    let mut out = vec![0.0f32; nw * nh];
    let sx_scale = w as f64 / nw as f64;
    let sy_scale = h as f64 / nh as f64;
    for dy in 0..nh {
        let fy0 = dy as f64 * sy_scale;
        let fy1 = (dy + 1) as f64 * sy_scale;
        let y_start = fy0.floor() as usize;
        let y_end = (fy1.ceil() as usize).min(h);
        for dx in 0..nw {
            let fx0 = dx as f64 * sx_scale;
            let fx1 = (dx + 1) as f64 * sx_scale;
            let x_start = fx0.floor() as usize;
            let x_end = (fx1.ceil() as usize).min(w);
            let mut acc = 0.0f64;
            let mut wsum = 0.0f64;
            for sy in y_start..y_end {
                let oy = (fy1.min((sy + 1) as f64) - fy0.max(sy as f64)).max(0.0);
                if oy <= 0.0 {
                    continue;
                }
                let row = sy * w;
                for sx in x_start..x_end {
                    let ox = (fx1.min((sx + 1) as f64) - fx0.max(sx as f64)).max(0.0);
                    if ox <= 0.0 {
                        continue;
                    }
                    let weight = ox * oy;
                    acc += src[row + sx] as f64 * weight;
                    wsum += weight;
                }
            }
            out[dy * nw + dx] = if wsum > 0.0 {
                (acc / wsum) as f32
            } else {
                0.0
            };
        }
    }
    out
}

pub(super) fn max_filter_square(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let n = w * h;
    if n == 0 || radius == 0 {
        return src.to_vec();
    }
    let cval = -1e9f32;
    let win = 2 * radius + 1;
    let mut horizontal = vec![0.0f32; n];
    let mut padded = vec![cval; w + 2 * radius];
    let mut deque: Vec<usize> = Vec::with_capacity(w + 2 * radius);
    for y in 0..h {
        let src_row = &src[y * w..(y + 1) * w];
        padded[..radius].fill(cval);
        padded[radius..radius + w].copy_from_slice(src_row);
        padded[radius + w..].fill(cval);
        deque.clear();
        let mut head = 0usize;
        let stride = w + 2 * radius;
        for i in 0..stride {
            let v = padded[i];
            while deque.len() > head && padded[deque[deque.len() - 1]] <= v {
                deque.pop();
            }
            deque.push(i);
            if deque[head] + win <= i {
                head += 1;
            }
            if i + 1 >= win {
                horizontal[y * w + (i + 1 - win)] = padded[deque[head]];
            }
        }
    }
    let mut out = vec![0.0f32; n];
    let mut col = vec![cval; h + 2 * radius];
    let stride = h + 2 * radius;
    for x in 0..w {
        col[..radius].fill(cval);
        for y in 0..h {
            col[radius + y] = horizontal[y * w + x];
        }
        col[radius + h..].fill(cval);
        deque.clear();
        let mut head = 0usize;
        for i in 0..stride {
            let v = col[i];
            while deque.len() > head && col[deque[deque.len() - 1]] <= v {
                deque.pop();
            }
            deque.push(i);
            if deque[head] + win <= i {
                head += 1;
            }
            if i + 1 >= win {
                out[(i + 1 - win) * w + x] = col[deque[head]];
            }
        }
    }
    out
}

pub(super) fn bilinear_at(field: &[f32], w: usize, h: usize, x: f64, y: f64) -> f64 {
    if w < 2 || h < 2 || field.is_empty() {
        return 0.0;
    }
    let max_x = (w as f64 - 1.001).max(0.0);
    let max_y = (h as f64 - 1.001).max(0.0);
    let xs = x.clamp(0.0, max_x);
    let ys = y.clamp(0.0, max_y);
    let x0 = xs.floor() as usize;
    let y0 = ys.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = xs - x0 as f64;
    let fy = ys - y0 as f64;
    let i00 = y0 * w + x0;
    let i01 = y0 * w + x1;
    let i10 = y1 * w + x0;
    let i11 = y1 * w + x1;
    let a00 = field[i00] as f64;
    let a01 = field[i01] as f64;
    let a10 = field[i10] as f64;
    let a11 = field[i11] as f64;
    (a00 * (1.0 - fx) + a01 * fx) * (1.0 - fy)
        + (a10 * (1.0 - fx) + a11 * fx) * fy
}

pub(super) fn gaussian_blur_f32(src: &[f32], w: usize, h: usize, sigma: f64) -> Vec<f32> {
    if w == 0 || h == 0 || sigma <= 1e-9 {
        return src.to_vec();
    }
    let ksize = ((sigma * 8.0 + 1.0).round_ties_even() as i32).max(1) | 1;
    let radius = ksize / 2;
    let mut kernel = Vec::with_capacity((2 * radius + 1) as usize);
    let mut sum = 0.0f64;
    for i in -radius..=radius {
        let v = (-(i as f64 * i as f64) / (2.0 * sigma * sigma)).exp();
        kernel.push(v);
        sum += v;
    }
    for v in kernel.iter_mut() {
        *v /= sum;
    }
    let r = radius as i32;
    let mut horizontal = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f64;
            for (tap, &weight) in kernel.iter().enumerate() {
                let sx = reflect101(x as i32 + tap as i32 - r, w as i32);
                acc += src[y * w + sx] as f64 * weight;
            }
            horizontal[y * w + x] = acc as f32;
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f64;
            for (tap, &weight) in kernel.iter().enumerate() {
                let sy = reflect101(y as i32 + tap as i32 - r, h as i32);
                acc += horizontal[sy * w + x] as f64 * weight;
            }
            out[y * w + x] = acc as f32;
        }
    }
    out
}
