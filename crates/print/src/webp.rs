// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What decoding a WebP takes beside the finished picture, worked out before its decoder starts.
//!
//! A lossless stream (RFC 9649 §3) says in its headers how many groups of prefix codes it has, and
//! the decoder builds the tables of all of them before the first pixel: a few bytes can ask for
//! thousands of times their size. So the headers are read here first, as far as the last code, and each
//! table is charged. A stream that can't be read, or that asks for more than there is, is refused.
//!
//! The streams looked at are those `image-webp` decodes for one picture: the still one, or the first
//! frame of a moving one (the others are never decoded: [`super::decode::open`] hands out a decoder of
//! one picture). Where that decoder and the specification part ways it is followed, as it is its memory
//! that is counted, but for a few streams that no program writes: it takes them, and they are refused
//! here. A new version of `image-webp` has to be held against this file before it is taken.

/// Longest side of a WebP's picture data.
const MAX_SIDE: u32 = 1 << 14;
/// Most pixels of the small pictures in its headers that are gone through for one picture. (An honest
/// one of 48 million pixels has some 400,000, in blocks of 16 x 16.)
const MAX_ROUNDS: u64 = 1 << 20;
/// The same for all the pictures looked at together, which a window does without decoding them.
pub const ALL_ROUNDS: u64 = 4 * MAX_ROUNDS;
/// What an allocation takes beside its bytes, at most.
const ALLOCATION: u64 = 32;
/// The five codes of a group, without their tables.
const GROUP: u64 = 5 * 56;
/// The colour caches and the lengths a code is built from, or what a lossy frame's rows begin with.
const SMALL_THINGS: u64 = 64 * 1024;
/// How many symbols each code of a group has (§3.7.1): green with the lengths, red, blue, alpha,
/// distances.
const ALPHABETS: [usize; 5] = [256 + 24, 256, 256, 256, 40];
/// The order the lengths of the code for code lengths come in (§3.7.2.1.2).
const LENGTHS_ORDER: [usize; 19] = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// The most the decoder of the WebP `bytes`, `size` pixels with or without `alpha`, takes beside the
/// finished picture. `None` when that is more than `room`, or can't be told. What reading it takes goes
/// off `rounds`, and when they don't suffice it is `None` too.
pub(crate) fn beside(bytes: &[u8], size: [u32; 2], alpha: bool, room: u64, rounds: &mut u64) -> Option<u64> {
    let given = (*rounds).min(MAX_ROUNDS);
    let mut left = given;
    let taken = beside_within(bytes, size, alpha, room, &mut left);
    *rounds -= given - left;
    taken
}

fn beside_within(bytes: &[u8], size: [u32; 2], alpha: bool, room: u64, rounds: &mut u64) -> Option<u64> {
    if size.iter().any(|side| *side == 0 || *side > MAX_SIDE) {
        return None;
    }
    let (moving, size_of_data, data) = picture_data(bytes, size)?;
    let lossy = data.iter().any(|d| matches!(d, Data::Lossy(_)));
    let pixels = size.iter().map(|side| u64::from(*side).next_multiple_of(16)).product::<u64>();
    // By pixel: a still picture's samples again with an alpha it hasn't, or its brightness and colour
    // planes and an alpha read as a picture of its own; a moving one's canvas, and the frame beside it.
    let each = match (moving, alpha, lossy) {
        (true, ..) => 11,
        (false, true, true) => 8,
        (false, false, false) => 5,
        _ => 2,
    };
    let len = bytes.len() as u64;
    // (A lossy stream's parts are copied, the last one twice.)
    let taken = pixels * each + if lossy { len.checked_mul(3)?.checked_add(SMALL_THINGS)? } else { len };
    let left = room.checked_sub(taken)?;
    // (One stream after the other, and each lets go of its tables.)
    let mut tables = 0;
    for data in data {
        tables = tables.max(match data {
            Data::Lossy(frame) => (whole_lossy(frame)? == size_of_data).then_some(0)?,
            Data::Lossless(stream) => tables_of(Bits { bytes: stream, at: 0 }, size_of_data, true, left, rounds)?,
            // (How it is filtered and kept, and then the stream without its size.)
            Data::Alpha([how, stream @ ..]) if how & 3 == 1 => tables_of(Bits { bytes: stream, at: 0 }, size_of_data, false, left, rounds)?,
            Data::Alpha(_) => 0,
        });
    }
    Some(taken + tables)
}

enum Data<'a> {
    Lossy(&'a [u8]),
    Lossless(&'a [u8]),
    Alpha(&'a [u8]),
}

/// Whether the picture moves, and the size and the streams of what is decoded of it.
fn picture_data(bytes: &[u8], size: [u32; 2]) -> Option<(bool, [u32; 2], Vec<Data<'_>>)> {
    let mut chunks = Chunks(bytes.get(12..)?);
    let (first, data) = chunks.next()?;
    match &first {
        b"VP8 " => return Some((false, size, vec![Data::Lossy(data)])),
        b"VP8L" => return Some((false, size, vec![Data::Lossless(data)])),
        b"VP8X" => {}
        _ => return None,
    }
    let moving = data.first()? & 2 != 0;
    let frame = chunks.clone().find(|(name, _)| name == b"ANMF");
    if !moving {
        // (A frame in a picture that says it doesn't move: nobody writes that.)
        let found = |name: &[u8; 4]| chunks.clone().find(|(n, _)| n == name).map(|(_, data)| data);
        let all = [found(b"VP8 ").map(Data::Lossy), found(b"VP8L").map(Data::Lossless), found(b"ALPH").map(Data::Alpha)];
        return frame.is_none().then(|| (false, size, all.into_iter().flatten().collect()));
    }
    let (place, mut chunks) = frame.and_then(|(_, data)| data.split_at_checked(16)).map(|(place, rest)| (place, Chunks(rest)))?;
    let number = |at: usize| Some(u32::from_le_bytes([*place.get(at)?, *place.get(at + 1)?, *place.get(at + 2)?, 0]));
    let (x, y, w, h) = (number(0)? * 2, number(3)? * 2, number(6)? + 1, number(9)? + 1);
    if x + w > size[0] || y + h > size[1] {
        return None;
    }
    let data = match chunks.next()? {
        (name, data) if &name == b"VP8 " => vec![Data::Lossy(data)],
        (name, data) if &name == b"VP8L" => vec![Data::Lossless(data)],
        // (What comes after the alpha is taken for the picture, whatever it is called.)
        (name, data) if &name == b"ALPH" => vec![Data::Alpha(data), Data::Lossy(chunks.next()?.1)],
        _ => return None,
    };
    Some((true, [w, h], data))
}

/// The chunks of a RIFF file: the name of each, and its data as far as it is there.
#[derive(Clone)]
struct Chunks<'a>(&'a [u8]);

impl<'a> Iterator for Chunks<'a> {
    type Item = ([u8; 4], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let (name, rest) = self.0.split_first_chunk::<4>()?;
        let (size, rest) = rest.split_first_chunk::<4>()?;
        let size = usize::try_from(u32::from_le_bytes(*size)).ok()?;
        self.0 = rest.get(size.saturating_add(size & 1)..).unwrap_or_default();
        Some((*name, rest.get(..size).unwrap_or(rest)))
    }
}

/// The size a lossy frame says it has (RFC 6386 §9.1): its decoder makes room for that, whatever the
/// size of the picture it is in. `None` when a part of the frame says it is longer than what there is:
/// the decoder makes room for that too, and then refuses the frame.
fn whole_lossy(frame: &[u8]) -> Option<[u32; 2]> {
    let (&[t0, t1, t2, 0x9D, 0x01, 0x2A, w0, w1, h0, h1], rest) = frame.split_first_chunk::<10>()? else { return None };
    let tag = u32::from_le_bytes([t0, t1, t2, 0]);
    if tag & 1 != 0 {
        return None;
    }
    let (first, rest) = rest.split_at_checked((tag >> 5) as usize)?;
    // (The last part has no size: it is what is left.)
    let (sizes, rest) = rest.split_at_checked(3 * (parts(first)? - 1))?;
    let all: u64 = sizes.chunks(3).map(|size| size.iter().rev().fold(0, |sum, byte| sum << 8 | u64::from(*byte))).sum();
    (all <= rest.len() as u64).then(|| [[w0, w1], [h0, h1]].map(|side| u32::from(u16::from_le_bytes(side) & 0x3FFF)))
}

/// How many parts come after the first, `first`, which says so after what is said of segments and the
/// loop filter (RFC 6386 §9.2 to §9.5, §19.2).
fn parts(first: &[u8]) -> Option<usize> {
    let mut flags = Flags { bytes: first.iter(), ended: false, value: 0, range: 255, bits: -8 };
    // (The colours, and whether they are kept within bounds.)
    flags.skip(2)?;
    if flags.next()? {
        let (map, data) = (flags.next()?, flags.next()?);
        if data {
            flags.skip(1)?;
            flags.skip_optional(4, 7 + 1)?;
            flags.skip_optional(4, 6 + 1)?;
        }
        if map {
            flags.skip_optional(3, 8)?;
        }
    }
    // (The filter's kind, its level and its sharpness.)
    flags.skip(1 + 6 + 3)?;
    if flags.next()? && flags.next()? {
        flags.skip_optional(4 + 4, 6 + 1)?;
    }
    Some(1 << (usize::from(flags.next()?) * 2 + usize::from(flags.next()?)))
}

/// The flags of a lossy frame's header: a boolean decoder (RFC 6386 §7.3) for even chances alone.
struct Flags<'a> {
    bytes: std::slice::Iter<'a, u8>,
    /// The one byte that may be missing at the end, a zero, was read.
    ended: bool,
    value: u32,
    range: u32,
    bits: i32,
}

impl Flags<'_> {
    fn next(&mut self) -> Option<bool> {
        if self.bits < 0 {
            let byte = match self.bytes.next() {
                Some(byte) => *byte,
                None if !std::mem::replace(&mut self.ended, true) => 0,
                None => return None,
            };
            self.value = self.value << 8 | u32::from(byte);
            self.bits += 8;
        }
        let split = 1 + ((self.range - 1) >> 1);
        let flag = self.value >= split << self.bits;
        if flag {
            self.value -= split << self.bits;
            self.range -= split;
        } else {
            self.range = split;
        }
        let shift = self.range.leading_zeros().saturating_sub(24);
        self.range <<= shift;
        self.bits -= shift as i32;
        Some(flag)
    }

    fn skip(&mut self, flags: usize) -> Option<()> {
        (0..flags).try_for_each(|_| self.next().map(drop))
    }

    /// `values` values of `flags` flags each, which are only there when a flag before them says so.
    fn skip_optional(&mut self, values: usize, flags: usize) -> Option<()> {
        (0..values).try_for_each(|_| if self.next()? { self.skip(flags) } else { Some(()) })
    }
}

/// The most the code tables of a lossless stream take at once, `None` when that is more than `most`.
/// `headed`: it says its size itself, which is `size`.
fn tables_of(mut bits: Bits<'_>, [w, h]: [u32; 2], headed: bool, most: u64, rounds: &mut u64) -> Option<u64> {
    if headed {
        let (mark, size) = (bits.take(8)?, [bits.take(14)? + 1, bits.take(14)? + 1]);
        // (Whether it has an alpha is a hint; then the version, which is none.)
        if mark != 0x2F || size != [w, h] || bits.take(4)? >> 1 != 0 {
            return None;
        }
    }
    let most = most.checked_sub(SMALL_THINGS)?;
    let (mut wide, mut taken, mut seen) = (w, 0, [false; 4]);
    while bits.take(1)? == 1 {
        let kind = bits.take(2)?;
        if std::mem::replace(seen.get_mut(kind as usize)?, true) {
            return None;
        }
        match kind {
            0 | 1 => {
                let block = bits.take(3)? + 2;
                small_picture(&mut bits, wide.div_ceil(1 << block), h.div_ceil(1 << block), most, &mut taken, rounds)?;
            }
            2 => {}
            _ => {
                let colours = bits.take(8)? + 1;
                small_picture(&mut bits, colours, 1, most, &mut taken, rounds)?;
                wide = wide.div_ceil(match colours {
                    0..=2 => 8,
                    3..=4 => 4,
                    5..=16 => 2,
                    _ => 1,
                });
            }
        }
    }
    let cache = colour_cache(&mut bits)?;
    let mut groups = 1;
    if bits.take(1)? == 1 {
        let block = bits.take(3)? + 2;
        // (The number of a group is in the red and the green of a pixel; all up to the last are there.)
        groups = small_picture(&mut bits, wide.div_ceil(1 << block), h.div_ceil(1 << block), most, &mut taken, rounds)? + 1;
    }
    // (The list of them doubles as it grows, with the old one still there.)
    let mut all = u64::from(groups.next_power_of_two().max(4)) * GROUP / 2 * 3;
    for _ in 0..groups {
        for code in group(&mut bits, cache, false)? {
            all += code.takes;
        }
        if all > most {
            return None;
        }
    }
    Some(taken.max(all) + SMALL_THINGS)
}

/// How many colours the cache holds: none, or a power of two (§3.6.2.3).
fn colour_cache(bits: &mut Bits<'_>) -> Option<usize> {
    if bits.take(1)? == 0 {
        return Some(0);
    }
    let size = bits.take(4)?;
    (1..=11).contains(&size).then(|| 1 << size)
}

/// A group of codes ([`Code::read`]).
fn group(bits: &mut Bits<'_>, cache: usize, kept: bool) -> Option<[Code; 5]> {
    let [green, red, blue, alpha, distance] = ALPHABETS;
    let mut code = |symbols| Code::read(bits, symbols, kept);
    Some([code(green + cache)?, code(red)?, code(blue)?, code(alpha)?, code(distance)?])
}

/// Reads one of the small pictures in the headers, a pixel for a block of the real one (§3.5.2): the
/// highest number the red and the green of its pixels make. What its codes take, `most` at most, goes
/// into `taken` when that is more; its pixels go off `rounds`, unless they are all the same.
fn small_picture(bits: &mut Bits<'_>, w: u32, h: u32, most: u64, taken: &mut u64, rounds: &mut u64) -> Option<u32> {
    let size = colour_cache(bits)?;
    let codes = group(bits, size, true)?;
    *taken = (*taken).max(codes.iter().map(|code| code.takes).sum());
    if *taken > most {
        return None;
    }
    let [green, red, blue, alpha, distance] = codes;
    // (One colour takes no bits.)
    if let ([g @ 0..256], [r], [_], [_]) = (&green.symbols[..], &red.symbols[..], &blue.symbols[..], &alpha.symbols[..]) {
        return Some(u32::from(*r) << 8 | u32::from(*g));
    }
    *rounds = rounds.checked_sub(u64::from(w) * u64::from(h))?;
    let mut cache = vec![0u32; size];
    let keep = |cache: &mut [u32], argb: u32| {
        if let Some(at) = cache.len().checked_ilog2()
            && let Some(kept) = cache.get_mut((argb.wrapping_mul(0x1E35_A7BD) >> (32 - at)) as usize)
        {
            *kept = argb;
        }
    };
    let near = nearest();
    let all = w as usize * h as usize;
    let mut pixels: Vec<u32> = Vec::with_capacity(all);
    while pixels.len() < all {
        match usize::from(green.next(bits)?) {
            g @ 0..256 => {
                let [r, b, a] = [red.next(bits)?, blue.next(bits)?, alpha.next(bits)?].map(u32::from);
                let argb = a << 24 | r << 16 | (g as u32) << 8 | b;
                keep(&mut cache, argb);
                pixels.push(argb);
            }
            g @ 256..280 => {
                let length = number(bits, g as u32 - 256)?;
                let back = distance.next(bits)?;
                let back = number(bits, back.into())?;
                let back = match near.get(back - 1) {
                    Some((x, y)) => usize::try_from(i64::from(*x) + i64::from(*y) * i64::from(w)).unwrap_or(0).max(1),
                    None => back - near.len(),
                };
                let from = pixels.len().checked_sub(back)?;
                if length > all - pixels.len() {
                    return None;
                }
                for at in from..from + length {
                    let argb = *pixels.get(at)?;
                    // (The decoder keeps neither a run of one colour nor what came from the cache: it
                    // is there already, but for the black that stands for a place never used.)
                    if back != 1 {
                        keep(&mut cache, argb);
                    }
                    pixels.push(argb);
                }
            }
            g => pixels.push(*cache.get(g - 280)?),
        }
    }
    pixels.iter().map(|argb| (argb >> 8) & 0xFFFF).max()
}

/// A length or a distance: its prefix code says how many more bits it has (§3.6.2.2).
fn number(bits: &mut Bits<'_>, prefix: u32) -> Option<usize> {
    if prefix < 4 {
        return Some(prefix as usize + 1);
    }
    let more = (prefix - 2) >> 1;
    Some((((2 + (prefix & 1)) << more) + bits.take(more)? + 1) as usize)
}

/// The 120 pixels nearest to one, among those before it: the short distances stand for these, left
/// and up (§3.6.2.2). In the order of the specification: the nearest first, then the one least to the
/// side, then the left one.
fn nearest() -> Vec<(i32, i32)> {
    let mut near: Vec<(i32, i32)> = (0..8).flat_map(|y| (-7..=8).map(move |x| (x, y))).filter(|(x, y)| *y > 0 || *x > 0).collect();
    near.sort_by_key(|(x, y)| (x * x + y * y, x.abs(), *x < 0));
    near
}

/// A prefix code (§3.7.2): its symbols in the order of their codes, and how many have each length. And
/// what the decoder's tables of it take.
struct Code {
    symbols: Vec<u16>,
    of_length: [u32; 16],
    takes: u64,
}

impl Code {
    /// The next code there is, for `alphabet` symbols; `kept` when something is read with it.
    fn read(bits: &mut Bits<'_>, alphabet: usize, kept: bool) -> Option<Code> {
        if bits.take(1)? == 1 {
            let two = bits.take(1)? == 1;
            let wide = bits.take(1)? * 7 + 1;
            let mut symbols = vec![bits.take(wide)? as u16];
            if two {
                symbols.push(bits.take(8)? as u16);
            }
            if symbols.iter().any(|symbol| usize::from(*symbol) >= alphabet) {
                return None;
            }
            let mut of_length = [0; 16];
            of_length[1] = 2;
            // (Two places in the table and three in the tree.)
            return Some(Code { symbols, of_length, takes: if two { 8 + 48 + 2 * ALLOCATION } else { 0 } });
        }
        let mut lengths = [0u8; 19];
        let given = bits.take(4)? as usize + 4;
        for at in LENGTHS_ORDER.iter().take(given) {
            *lengths.get_mut(*at)? = bits.take(3)? as u8;
        }
        let code = Code::of(&lengths)?;
        let mut left = alphabet;
        if bits.take(1)? == 1 {
            let wide = bits.take(3)? * 2 + 2;
            left = bits.take(wide)? as usize + 2;
            if left > alphabet {
                return None;
            }
        }
        // (Runs are counted, not gone through: there may be thousands of these codes.)
        let mut lengths = vec![0u8; if kept { alphabet } else { 0 }];
        let (mut of_length, mut at, mut last) = ([0u32; 16], 0, 8);
        while at < alphabet && left > 0 {
            left -= 1;
            let (length, times) = match code.next(bits)? {
                // (One that takes no bits comes for all that are left.)
                length @ 0..16 if code.symbols.len() == 1 => (length as u8, std::mem::take(&mut left).saturating_add(1).min(alphabet - at)),
                length @ 0..16 => (length as u8, 1),
                16 => (last, bits.take(2)? as usize + 3),
                17 => (0, bits.take(3)? as usize + 3),
                _ => (0, bits.take(7)? as usize + 11),
            };
            let end = at + times;
            if end > alphabet {
                return None;
            }
            if kept {
                lengths.get_mut(at..end)?.fill(length);
            }
            *of_length.get_mut(usize::from(length))? += times as u32;
            at = end;
            if length != 0 {
                last = length;
            }
        }
        Code::whole(of_length, &lengths)
    }

    /// The code whose symbols have these lengths (none has over 15), when it is a whole one.
    fn of(lengths: &[u8]) -> Option<Code> {
        let mut of_length = [0u32; 16];
        for length in lengths {
            *of_length.get_mut(usize::from(*length))? += 1;
        }
        Code::whole(of_length, lengths)
    }

    /// The code with so many symbols `of_length`, whose own are `lengths` (empty: it isn't read with).
    fn whole(mut of_length: [u32; 16], lengths: &[u8]) -> Option<Code> {
        of_length[0] = 0;
        let mut symbols: Vec<u16> = (0..lengths.len() as u16).filter(|s| lengths.get(usize::from(*s)).is_some_and(|l| *l != 0)).collect();
        symbols.sort_by_key(|s| lengths.get(usize::from(*s)));
        if of_length.iter().sum::<u32>() == 1 {
            return Some(Code { symbols, of_length, takes: 0 });
        }
        let filled: u32 = of_length.iter().enumerate().map(|(length, count)| count << (15 - length)).sum();
        if filled != 1 << 15 {
            return None;
        }
        // A table of up to ten bits, four bytes a place, and room for two places of 16 bytes in a tree
        // for each symbol whose code is longer.
        let longest = of_length.iter().rposition(|count| *count != 0)?;
        let longer: u32 = of_length.iter().skip(11).sum();
        let takes = (4 << longest.min(10)) + u64::from(longer) * 32 + 2 * ALLOCATION;
        Some(Code { symbols, of_length, takes })
    }

    /// The next symbol; the only one there is takes no bits.
    fn next(&self, bits: &mut Bits<'_>) -> Option<u16> {
        if let [only] = self.symbols[..] {
            return Some(only);
        }
        let (mut code, mut first, mut before) = (0u32, 0u32, 0u32);
        for count in self.of_length.iter().skip(1) {
            code |= bits.take(1)?;
            if code < first + count {
                return self.symbols.get((before + code - first) as usize).copied();
            }
            (before, first, code) = (before + count, (first + count) << 1, code << 1);
        }
        None
    }
}

/// Bits, the lowest of each byte first.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// The next `count` bits as a number, 24 at most.
    fn take(&mut self, count: u32) -> Option<u32> {
        let (byte, skip) = (self.at / 8, self.at % 8);
        let end = self.at.checked_add(count as usize)?;
        if end.div_ceil(8) > self.bytes.len() {
            return None;
        }
        let four = [0, 1, 2, 3].map(|i| self.bytes.get(byte + i).copied().unwrap_or(0));
        self.at = end;
        Some((u32::from_le_bytes(four) >> skip) & ((1 << count) - 1))
    }
}

#[cfg(test)]
#[path = "webp_tests.rs"]
mod tests;
