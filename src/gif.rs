//! A dependency-free animated GIF89a encoder with median-cut color quantization.
//!
//! Limits: alpha is ignored (BGRA pixels are treated as opaque), there is no
//! dithering, and frames whose length is not `width * height * 4` are skipped.
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::io::{Result, Write};

/// A quick hash for the small whole numbers used here; the standard one is most of the work.
#[derive(Default)]
struct Quick(u64);

impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u32(b as u32));
    }
    fn write_u32(&mut self, n: u32) {
        let mixed = (self.0 ^ n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = mixed ^ mixed >> 32;
    }
}

type Map<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;

/// Writes frames as they come, so a long GIF never sits in memory. Call `finish` at the end.
pub struct Gif<W: Write> {
    out: W,
    width: u16,
    height: u16,
}

impl<W: Write> Gif<W> {
    /// Dimensions above 65535 are clamped to the GIF field limit.
    pub fn new(mut out: W, width: u32, height: u32) -> Result<Gif<W>> {
        let (width, height) = (width.min(u16::MAX as u32) as u16, height.min(u16::MAX as u32) as u16);
        let mut head = b"GIF89a".to_vec();
        put16(&mut head, width);
        put16(&mut head, height);
        // No global color table: every frame carries its own local table.
        head.extend_from_slice(&[0x00, 0x00, 0x00]);
        // Netscape looping extension; a loop count of 0 means forever.
        head.extend_from_slice(&[0x21, 0xFF, 0x0B]);
        head.extend_from_slice(b"NETSCAPE2.0");
        head.extend_from_slice(&[0x03, 0x01, 0x00, 0x00, 0x00]);
        out.write_all(&head)?;
        Ok(Gif { out, width, height })
    }

    /// Encode and add a picture.
    #[cfg(test)]
    pub fn frame(&mut self, bgra: &[u8], delay_cs: u16) -> Result<()> {
        let block = self.shape().encode(bgra, delay_cs);
        self.add(&block)
    }

    /// The part that encodes pictures, which other threads can use.
    pub fn shape(&self) -> Shape {
        Shape { width: self.width, height: self.height }
    }

    /// Write a picture that `Shape::encode` made. They play in the order they are added.
    pub fn add(&mut self, block: &[u8]) -> Result<()> {
        self.out.write_all(block)
    }

    pub fn finish(mut self) -> Result<()> {
        self.out.write_all(&[0x3B])?;
        self.out.flush()
    }
}

/// The size of a GIF's pictures. Each picture has its own colours, so they can be made side by side.
#[derive(Clone, Copy)]
pub struct Shape {
    width: u16,
    height: u16,
}

impl Shape {
    /// Encode a picture of packed BGRA (`width * height * 4` bytes), shown for `delay_cs`
    /// hundredths of a second. A picture of another size gives nothing.
    pub fn encode(self, bgra: &[u8], delay_cs: u16) -> Vec<u8> {
        if bgra.is_empty() || bgra.len() != self.width as usize * self.height as usize * 4 {
            return Vec::new();
        }
        let colors = quantize(bgra, 256);
        let table = colors.len().max(2).next_power_of_two();
        let bits = table.trailing_zeros(); // 1..=8, the size field is bits - 1
        let min = bits.max(2) as u8; // GIF forbids a minimum LZW code size below 2
        let data = lzw(&index_pixels(bgra, &colors), min);

        // Graphic control extension: no transparency, and full frames overwrite their
        // predecessor, so "do not dispose" keeps every frame visible on its own.
        let mut head = vec![0x21, 0xF9, 0x04, 0x04];
        put16(&mut head, delay_cs);
        head.extend_from_slice(&[0x00, 0x00]);
        // Image descriptor covering the whole screen, with a local color table.
        head.push(0x2C);
        put16(&mut head, 0);
        put16(&mut head, 0);
        put16(&mut head, self.width);
        put16(&mut head, self.height);
        head.push(0x80 | (bits - 1) as u8);
        for i in 0..table {
            head.extend_from_slice(&colors.get(i).copied().unwrap_or([0, 0, 0]));
        }
        head.push(min);
        for chunk in data.chunks(255) {
            head.push(chunk.len() as u8);
            head.extend_from_slice(chunk);
        }
        head.push(0x00);
        head
    }
}

/// How long to show a picture that is up from tick `from` to `to`, in hundredths of a second.
/// The rounding is spread over the pictures, so 15 or 30 a second play at the right speed.
pub fn delay(from: usize, to: usize, fps: u32) -> u16 {
    let at = |n: usize| (n * 100 + fps as usize / 2) / fps as usize;
    (at(to) - at(from)) as u16
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// Pack a BGRA pixel into RGB bits, dropping alpha.
fn key(p: &[u8]) -> u32 {
    p[2] as u32 | (p[1] as u32) << 8 | (p[0] as u32) << 16
}

fn rgb(key: u32) -> [u8; 3] {
    [key as u8, (key >> 8) as u8, (key >> 16) as u8]
}

/// Median-cut palette: split the widest box at its weighted median until `max` boxes exist.
fn quantize(bgra: &[u8], max: usize) -> Vec<[u8; 3]> {
    let mut hist: Map<u32, u32> = Map::default();
    for p in bgra.as_chunks::<4>().0 {
        *hist.entry(key(p)).or_insert(0) += 1;
    }
    // HashMap order is random; sort so equal inputs give equal output.
    let mut colors: Vec<(u32, u32)> = hist.into_iter().collect();
    colors.sort_unstable_by_key(|&(key, _)| key);
    if colors.len() <= max {
        return colors.into_iter().map(|(key, _)| rgb(key)).collect();
    }

    let mut buckets = vec![Bucket {
        start: 0,
        end: colors.len(),
        channel: 0,
        range: 0,
    }];
    buckets[0].measure(&colors);
    while buckets.len() < max {
        let Some(i) = (0..buckets.len())
            .filter(|&i| buckets[i].end - buckets[i].start > 1)
            .max_by_key(|&i| buckets[i].range)
        else {
            break;
        };
        let bucket = buckets.swap_remove(i);
        let channel = bucket.channel;
        colors[bucket.start..bucket.end]
            .sort_unstable_by_key(|&(key, _)| (key >> (channel * 8)) as u8);
        let total: u64 = colors[bucket.start..bucket.end]
            .iter()
            .map(|&(_, n)| n as u64)
            .sum();
        let mut acc = 0;
        let mut split = bucket.end - 1;
        for (n, &(_, count)) in colors[bucket.start..bucket.end].iter().enumerate() {
            acc += count as u64;
            if acc * 2 >= total {
                split = bucket.start + n + 1;
                break;
            }
        }
        let split = split.clamp(bucket.start + 1, bucket.end - 1);
        let (mut left, mut right) = (
            Bucket {
                start: bucket.start,
                end: split,
                channel: 0,
                range: 0,
            },
            Bucket {
                start: split,
                end: bucket.end,
                channel: 0,
                range: 0,
            },
        );
        left.measure(&colors);
        right.measure(&colors);
        buckets.push(left);
        buckets.push(right);
    }
    buckets
        .iter()
        .map(|b| average(&colors[b.start..b.end]))
        .collect()
}

struct Bucket {
    start: usize,
    end: usize,
    channel: usize, // widest channel, the one to split on
    range: u8,      // extent of that channel
}

impl Bucket {
    fn measure(&mut self, colors: &[(u32, u32)]) {
        let (mut lo, mut hi) = ([u8::MAX; 3], [0u8; 3]);
        for &(key, _) in &colors[self.start..self.end] {
            for c in 0..3 {
                let v = (key >> (c * 8)) as u8;
                lo[c] = lo[c].min(v);
                hi[c] = hi[c].max(v);
            }
        }
        self.channel = (0..3).max_by_key(|&c| hi[c] - lo[c]).unwrap();
        self.range = (0..3).map(|c| hi[c] - lo[c]).max().unwrap();
    }
}

/// Pixel-count weighted mean color of a bucket.
fn average(colors: &[(u32, u32)]) -> [u8; 3] {
    let mut sum = [0u64; 3];
    let mut n = 0u64;
    for &(key, count) in colors {
        for (c, s) in sum.iter_mut().enumerate() {
            *s += ((key >> (c * 8)) as u8 as u64) * count as u64;
        }
        n += count as u64;
    }
    let n = n.max(1);
    [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
}

fn nearest(palette: &[[u8; 3]], color: [u8; 3]) -> u8 {
    let mut best = (u32::MAX, 0);
    for (i, p) in palette.iter().enumerate() {
        let d: u32 = (0..3)
            .map(|c| {
                let d = p[c] as i32 - color[c] as i32;
                (d * d) as u32
            })
            .sum();
        if d < best.0 {
            best = (d, i as u8);
        }
    }
    best.1
}

/// Nearest palette index per pixel, memoized because frames repeat colors heavily.
fn index_pixels(bgra: &[u8], palette: &[[u8; 3]]) -> Vec<u8> {
    let mut seen: Map<u32, u8> = Map::default();
    bgra.as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            let k = key(p);
            *seen.entry(k).or_insert_with(|| nearest(palette, rgb(k)))
        })
        .collect()
}

/// GIF LZW: variable-width codes, a clear code at the start and when the table fills.
fn lzw(indices: &[u8], min: u8) -> Vec<u8> {
    let min = min as u32;
    let clear = 1u16 << min;
    let end = clear + 1;
    let mut lzw = Lzw {
        bits: Bits::default(),
        dict: Map::default(),
        width: min + 1,
        next: end + 1,
        clear,
        end,
        min,
    };
    lzw.emit(clear);
    let Some((&first, rest)) = indices.split_first() else {
        lzw.emit(end);
        return lzw.bits.finish();
    };
    let mut w = first as u16;
    for &k in rest {
        if let Some(&code) = lzw.dict.get(&pair(w, k)) {
            w = code;
            continue;
        }
        lzw.emit(w);
        lzw.add(w, k);
        w = k as u16;
    }
    lzw.emit(w);
    lzw.emit(end);
    lzw.bits.finish()
}

/// The table's key: a known string and the pixel after it.
fn pair(w: u16, k: u8) -> u32 {
    (w as u32) << 8 | k as u32
}

struct Lzw {
    bits: Bits,
    dict: Map<u32, u16>,
    width: u32,
    next: u16,
    clear: u16,
    end: u16,
    min: u32,
}

impl Lzw {
    /// Write one code, then widen once the table has outgrown the current code size.
    /// The check runs after the write and before the next table entry exists, which
    /// is exactly when a decoder (always one entry behind) expects the wider code.
    fn emit(&mut self, code: u16) {
        self.bits.put(code, self.width);
        if self.width < 12 && self.next as u32 >= 1 << self.width {
            self.width += 1;
        }
    }

    fn add(&mut self, w: u16, k: u8) {
        if self.next < 4096 {
            self.dict.insert(pair(w, k), self.next);
            self.next += 1;
        } else {
            // Table full: both sides drop it and start over.
            self.emit(self.clear);
            self.dict.clear();
            self.next = self.end + 1;
            self.width = self.min + 1;
        }
    }
}

/// LSB-first bit packer for variable-width codes.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn put(&mut self, code: u16, width: u32) {
        self.acc |= (code as u32) << self.n;
        self.n += width;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    struct Frame {
        width: u16,
        height: u16,
        palette: Vec<[u8; 3]>,
        min: u8,
        data: Vec<u8>,
        delay: u16,
    }

    struct Parsed {
        width: u16,
        height: u16,
        frames: Vec<Frame>,
        loops: usize,
    }

    fn encode(frames: &[&[u8]], width: u32, height: u32, delay_cs: u16) -> Vec<u8> {
        let mut out = Vec::new();
        let mut gif = Gif::new(&mut out, width, height).unwrap();
        frames.iter().for_each(|f| gif.frame(f, delay_cs).unwrap());
        gif.finish().unwrap();
        out
    }

    #[test]
    fn delays_add_up_to_real_time() {
        for fps in [10, 15, 20, 30] {
            assert_eq!((0..fps as usize * 4).map(|n| delay(n, n + 1, fps) as u32).sum::<u32>(), 400, "{fps}");
        }
    }

    /// Walk the GIF block structure, so compressed bytes are never mistaken for markers.
    fn parse(gif: &[u8]) -> Parsed {
        assert_eq!(&gif[..6], b"GIF89a");
        let width = u16::from_le_bytes([gif[6], gif[7]]);
        let height = u16::from_le_bytes([gif[8], gif[9]]);
        assert_eq!(gif[10] & 0x80, 0, "no global color table expected");
        let mut out = Parsed {
            width,
            height,
            frames: Vec::new(),
            loops: 0,
        };
        let mut i = 13;
        let mut delay = 0;
        while gif[i] != 0x3B {
            match gif[i] {
                0x21 => {
                    let label = gif[i + 1];
                    i += 2;
                    if label == 0xF9 {
                        assert_eq!(gif[i], 4);
                        delay = u16::from_le_bytes([gif[i + 2], gif[i + 3]]);
                    } else if label == 0xFF {
                        assert_eq!(&gif[i + 1..i + 12], b"NETSCAPE2.0");
                        out.loops += 1;
                    }
                    while gif[i] != 0 {
                        i += 1 + gif[i] as usize;
                    }
                    i += 1;
                }
                0x2C => {
                    let fw = u16::from_le_bytes([gif[i + 5], gif[i + 6]]);
                    let fh = u16::from_le_bytes([gif[i + 7], gif[i + 8]]);
                    let packed = gif[i + 9];
                    i += 10;
                    let mut palette = Vec::new();
                    if packed & 0x80 != 0 {
                        let entries = 2usize << (packed & 7);
                        for n in 0..entries {
                            palette.push([gif[i + n * 3], gif[i + n * 3 + 1], gif[i + n * 3 + 2]]);
                        }
                        i += entries * 3;
                    }
                    let min = gif[i];
                    i += 1;
                    let mut data = Vec::new();
                    while gif[i] != 0 {
                        let n = gif[i] as usize;
                        data.extend_from_slice(&gif[i + 1..i + 1 + n]);
                        i += 1 + n;
                    }
                    i += 1;
                    out.frames.push(Frame {
                        width: fw,
                        height: fh,
                        palette,
                        min,
                        data,
                        delay,
                    });
                }
                other => panic!("unexpected block {other:#04x}"),
            }
        }
        assert_eq!(i, gif.len() - 1, "trailer must be the last byte");
        out
    }

    /// Minimal GIF LZW decoder, mirroring what a real decoder does: the table grows
    /// one code per read, so it widens one entry earlier than the encoder.
    fn lzw_decode(min: u8, data: &[u8]) -> Vec<u8> {
        let min = min as u32;
        let clear = 1u16 << min;
        let end = clear + 1;
        let mut dict: Vec<Vec<u8>> = (0..clear).map(|i| vec![i as u8]).collect();
        dict.push(Vec::new()); // clear
        dict.push(Vec::new()); // end
        let mut width = min + 1;
        let (mut acc, mut n, mut pos) = (0u32, 0u32, 0usize);
        let mut prev: Option<u16> = None;
        let mut out = Vec::new();
        loop {
            while n < width {
                assert!(pos < data.len(), "ran out of LZW data");
                acc |= (data[pos] as u32) << n;
                pos += 1;
                n += 8;
            }
            let code = (acc & ((1 << width) - 1)) as u16;
            acc >>= width;
            n -= width;
            if code == clear {
                dict.truncate(clear as usize + 2);
                width = min + 1;
                prev = None;
                continue;
            }
            if code == end {
                break;
            }
            let entry = match prev {
                Some(p) if code as usize >= dict.len() => {
                    let mut e = dict[p as usize].clone();
                    e.push(e[0]);
                    e
                }
                _ => dict[code as usize].clone(),
            };
            out.extend_from_slice(&entry);
            if let Some(p) = prev {
                let mut e = dict[p as usize].clone();
                e.push(entry[0]);
                dict.push(e);
                if width < 12 && dict.len() as u32 == 1 << width {
                    width += 1;
                }
            }
            prev = Some(code);
        }
        out
    }

    fn solid(w: u32, h: u32, [r, g, b]: [u8; 3]) -> Vec<u8> {
        (0..w as usize * h as usize)
            .flat_map(|_| [b, g, r, 255])
            .collect()
    }

    fn gradient(w: u32, h: u32) -> Vec<u8> {
        let mut f = Vec::new();
        for y in 0..h {
            for x in 0..w {
                f.extend_from_slice(&[(x * 7) as u8, (y * 7) as u8, (x * y) as u8, 255]);
            }
        }
        f
    }

    #[test]
    fn header_and_trailer() {
        let gif = encode(&[&solid(2, 2, [255, 0, 0])], 2, 2, 5);
        assert!(gif.starts_with(b"GIF89a"));
        assert_eq!(*gif.last().unwrap(), 0x3B);
    }

    #[test]
    fn dimensions_are_encoded() {
        let gif = encode(&[&solid(7, 3, [1, 2, 3])], 7, 3, 10);
        assert_eq!(u16::from_le_bytes([gif[6], gif[7]]), 7);
        assert_eq!(u16::from_le_bytes([gif[8], gif[9]]), 3);
        let parsed = parse(&gif);
        assert_eq!((parsed.width, parsed.height), (7, 3));
        assert_eq!((parsed.frames[0].width, parsed.frames[0].height), (7, 3));
    }

    #[test]
    fn two_frames_one_loop_extension() {
        let gif = encode(
            &[&solid(4, 4, [255, 0, 0]), &solid(4, 4, [0, 0, 255])],
            4,
            4,
            25,
        );
        let parsed = parse(&gif);
        assert_eq!(parsed.frames.len(), 2);
        assert_eq!(parsed.loops, 1);
        assert_eq!(
            parsed.frames.iter().map(|f| f.delay).collect::<Vec<_>>(),
            [25, 25]
        );
    }

    #[test]
    fn solid_frame_uses_at_most_two_colors() {
        let gif = encode(&[&solid(8, 8, [255, 0, 0])], 8, 8, 1);
        let f = &parse(&gif).frames[0];
        let pixels = lzw_decode(f.min, &f.data);
        assert_eq!(pixels.len(), 64);
        let used: HashSet<u8> = pixels.iter().copied().collect();
        assert!(used.len() <= 2);
        for &p in &pixels {
            assert_eq!(f.palette[p as usize], [255, 0, 0]);
        }
        // A one-color frame still needs a power-of-two table, so one entry is padding.
        assert_eq!(f.palette.len(), 2);
        assert_eq!(f.palette[1], [0, 0, 0]);
    }

    #[test]
    fn quantization_caps_at_256_colors() {
        let frame = gradient(48, 48);
        let gif = encode(&[&frame], 48, 48, 1);
        let f = &parse(&gif).frames[0];
        assert!(
            f.palette.len() <= 256,
            "palette has {} entries",
            f.palette.len()
        );
        let pixels = lzw_decode(f.min, &f.data);
        assert_eq!(pixels.len(), 48 * 48);
        assert!(pixels.iter().all(|&i| (i as usize) < f.palette.len()));
    }

    #[test]
    fn known_frame_round_trips() {
        let colors = [[255, 0, 0], [0, 255, 0], [0, 0, 255]];
        let (w, h) = (6u32, 6u32);
        let mut frame = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = colors[((x + y) % 3) as usize];
                frame.extend_from_slice(&[b, g, r, 255]);
            }
        }
        let f = &parse(&encode(&[&frame], w, h, 3)).frames[0];
        assert_eq!(f.palette.len(), 4); // 3 colors padded to the next power of two
        let pixels = lzw_decode(f.min, &f.data);
        assert_eq!(pixels.len(), (w * h) as usize);
        for (i, &index) in pixels.iter().enumerate() {
            let want = colors[((i as u32 % w) + (i as u32 / w)) as usize % 3];
            assert_eq!(f.palette[index as usize], want, "pixel {i}");
        }
    }

    #[test]
    fn one_pixel_frame() {
        let gif = encode(&[&[10, 20, 30, 255]], 1, 1, 0);
        let parsed = parse(&gif);
        assert_eq!((parsed.width, parsed.height), (1, 1));
        let f = &parsed.frames[0];
        assert_eq!(lzw_decode(f.min, &f.data), [0]);
        assert_eq!(f.palette[0], [30, 20, 10]);
    }

    #[test]
    fn bad_frames_are_skipped() {
        let good = solid(2, 2, [1, 2, 3]);
        let short = vec![0u8; 7];
        assert_eq!(parse(&encode(&[&short, &good], 2, 2, 1)).frames.len(), 1);
        assert!(parse(&encode(&[&good], 0, 2, 1)).frames.is_empty());
    }

    #[test]
    fn same_input_same_output() {
        let frame = gradient(40, 40);
        assert_eq!(encode(&[&frame], 40, 40, 4), encode(&[&frame], 40, 40, 4));
    }
}
