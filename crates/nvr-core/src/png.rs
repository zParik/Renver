//! Screenshots as PNG files, without a library for it: the format is small,
//! and a frame of a game needs only one kind of picture, red, green and blue
//! with 8 bits each.

use std::io::Write;
use std::path::Path;

/// How far back a repeat may lie.
const WINDOW: usize = 32 * 1024;
/// The shortest repeat that is written as one, and the longest.
const SHORTEST: usize = 3;
const LONGEST: usize = 258;
/// How many earlier places with the same start are compared. More take longer
/// and save little on pictures of games.
const TRIES: usize = 24;
/// A repeat this long is taken without a look at more places.
const LONG_ENOUGH: usize = 64;
/// Letters and repeats that share a table of codes.
const BLOCK: usize = 64 * 1024;

/// The shortest length, and the extra bits, of the codes from 257 on.
const LENGTHS: [(usize, u8); 29] = [
    (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), (10, 0), (11, 1), (13, 1), (15, 1), (17, 1), (19, 2), (23, 2), (27, 2),
    (31, 2), (35, 3), (43, 3), (51, 3), (59, 3), (67, 4), (83, 4), (99, 4), (115, 4), (131, 5), (163, 5), (195, 5), (227, 5), (258, 0),
];
/// The same for how far back a repeat lies.
const DISTANCES: [(usize, u8); 30] = [
    (1, 0), (2, 0), (3, 0), (4, 0), (5, 1), (7, 1), (9, 2), (13, 2), (17, 3), (25, 3), (33, 4), (49, 4), (65, 5), (97, 5), (129, 6),
    (193, 6), (257, 7), (385, 7), (513, 8), (769, 8), (1025, 9), (1537, 9), (2049, 10), (3073, 10), (4097, 11), (6145, 11), (8193, 12), (12289, 12), (16385, 13), (24577, 13),
];
/// The order in which a block lists how long the codes of its lengths are.
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
/// Ends a block.
const END: usize = 256;

/// In which order a pixel of four bytes holds its colours. The fourth byte
/// means nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Rgba,
    Bgra,
}

/// A picture as the graphics card gave it: rows of `stride` bytes from the top
/// down, four bytes for each pixel.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub order: Order,
    pub pixels: Vec<u8>,
}

/// Writes `picture` to `path`. The file appears under its name only once it is
/// complete.
pub fn write(picture: &Picture, path: &Path) -> Result<(), String> {
    let data = encode(picture)?;
    let partial = path.with_extension("png.part");
    let written = std::fs::File::create(&partial).and_then(|mut file| file.write_all(&data)).and_then(|()| std::fs::rename(&partial, path));
    written.map_err(|error| {
        let _ = std::fs::remove_file(&partial);
        format!("cannot write {}: {error}", path.display())
    })
}

/// `picture` as a PNG file.
pub fn encode(picture: &Picture) -> Result<Vec<u8>, String> {
    let Picture { width, height, stride, .. } = *picture;
    let size = |length: usize| u32::try_from(length).ok().filter(|length| (1..1 << 31).contains(length)).map(u32::to_be_bytes);
    let (Some(wide), Some(high)) = (size(width), size(height)) else { return Err("the picture has no size".to_string()) };
    if stride < width * 4 || picture.pixels.len() < stride * (height - 1) + width * 4 {
        return Err("the picture is not complete".to_string());
    }
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    // 8 bits, red, green and blue, and the only ways to pack, to filter and
    // to order the rows that there are.
    chunk(&mut file, b"IHDR", &[&wide[..], &high[..], &[8, 2, 0, 0, 0]].concat());
    // The colours are those of a usual screen.
    chunk(&mut file, b"sRGB", &[0]);
    chunk(&mut file, b"IDAT", &pack(&filtered(picture)));
    chunk(&mut file, b"IEND", &[]);
    Ok(file)
}

fn chunk(file: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    file.extend((data.len() as u32).to_be_bytes());
    let start = file.len();
    file.extend(name);
    file.extend(data);
    let sum = crc(&file[start..]);
    file.extend(sum.to_be_bytes());
}

const CRC: [u32; 256] = {
    let mut table = [0; 256];
    let mut index = 0;
    while index < 256 {
        let (mut value, mut bit) = (index as u32, 0);
        while bit < 8 {
            value = if value & 1 == 1 { 0xedb8_8320 ^ value >> 1 } else { value >> 1 };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
};

fn crc(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |sum, byte| CRC[((sum ^ u32::from(*byte)) & 0xff) as usize] ^ sum >> 8)
}

fn adler(data: &[u8]) -> u32 {
    let (mut one, mut two) = (1u32, 0u32);
    // As many as fit before the sums run over.
    for part in data.chunks(5552) {
        for byte in part {
            one += u32::from(*byte);
            two += one;
        }
        (one, two) = (one % 65521, two % 65521);
    }
    two << 16 | one
}

/// The rows with what the pixels around them foretell taken away, each in the
/// way that leaves the least, with the number of that way in front.
fn filtered(picture: &Picture) -> Vec<u8> {
    let length = picture.width * 3;
    let mut out = Vec::with_capacity((length + 1) * picture.height);
    let (mut above, mut row) = (vec![0u8; length], vec![0u8; length]);
    let mut tries: [Vec<u8>; 4] = std::array::from_fn(|_| vec![0u8; length]);
    for line in picture.pixels.chunks(picture.stride).take(picture.height) {
        for (to, from) in row.chunks_exact_mut(3).zip(line.chunks_exact(4)) {
            to.copy_from_slice(&match picture.order {
                Order::Rgba => [from[0], from[1], from[2]],
                Order::Bgra => [from[2], from[1], from[0]],
            });
        }
        let [sub, up, average, paeth] = &mut tries;
        for x in 0..length {
            let (left, corner) = if x >= 3 { (row[x - 3], above[x - 3]) } else { (0, 0) };
            let (now, over) = (row[x], above[x]);
            sub[x] = now.wrapping_sub(left);
            up[x] = now.wrapping_sub(over);
            average[x] = now.wrapping_sub(((u16::from(left) + u16::from(over)) / 2) as u8);
            paeth[x] = now.wrapping_sub(nearest(left, over, corner));
        }
        let left_over = |row: &[u8]| row.iter().map(|byte| u64::from((*byte as i8).unsigned_abs())).sum::<u64>();
        let best = (0..tries.len()).min_by_key(|index| left_over(&tries[*index])).unwrap_or(0);
        out.push(best as u8 + 1);
        out.extend_from_slice(&tries[best]);
        std::mem::swap(&mut above, &mut row);
    }
    out
}

/// The one of the three that is closest to `left + over - corner`.
fn nearest(left: u8, over: u8, corner: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(over), i16::from(corner));
    let (to_left, to_over, to_corner) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
    if to_left <= to_over && to_left <= to_corner {
        left
    } else if to_over <= to_corner {
        over
    } else {
        corner
    }
}

/// A byte as it is, or a repeat of what was there before.
#[derive(Clone, Copy)]
enum Symbol {
    Byte(u8),
    Repeat { length: u16, distance: u16 },
}

/// Bits from the lowest one of each byte on.
struct Bits {
    out: Vec<u8>,
    held: u64,
    count: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u8) {
        self.held |= u64::from(value) << self.count;
        self.count += u32::from(count);
        while self.count >= 8 {
            self.out.push(self.held as u8);
            self.held >>= 8;
            self.count -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            self.out.push(self.held as u8);
        }
        self.out
    }
}

/// `data` as a zlib stream.
fn pack(data: &[u8]) -> Vec<u8> {
    let mut bits = Bits { out: vec![0x78, 0x9c], held: 0, count: 0 };
    let mut finder = Finder { heads: vec![0; 1 << 15], before: vec![0; WINDOW] };
    let (mut at, mut symbols) = (0, Vec::with_capacity(BLOCK));
    // A repeat that the place before has found already.
    let mut found = None;
    loop {
        symbols.clear();
        while at < data.len() && symbols.len() < BLOCK {
            let (length, distance) = found.take().unwrap_or_else(|| finder.find(data, at));
            finder.add(data, at);
            // One byte later there may be a longer one.
            if (SHORTEST..LONG_ENOUGH).contains(&length) {
                let next = finder.find(data, at + 1);
                if next.0 > length {
                    found = Some(next);
                    symbols.push(Symbol::Byte(data[at]));
                    at += 1;
                    continue;
                }
            }
            if length < SHORTEST {
                symbols.push(Symbol::Byte(data[at]));
                at += 1;
                continue;
            }
            symbols.push(Symbol::Repeat { length: length as u16, distance: distance as u16 });
            (at + 1..at + length).for_each(|passed| finder.add(data, passed));
            at += length;
        }
        put_block(&mut bits, &symbols, at >= data.len());
        if at >= data.len() {
            break;
        }
    }
    let mut out = bits.finish();
    out.extend(adler(data).to_be_bytes());
    out
}

/// Where three bytes stood last, and where before that. Places are kept one
/// higher than they are, as 0 is for none.
struct Finder {
    heads: Vec<u32>,
    before: Vec<u32>,
}

impl Finder {
    fn slot(data: &[u8], at: usize) -> Option<usize> {
        let start = data.get(at..at + SHORTEST)?;
        let value = u32::from(start[0]) | u32::from(start[1]) << 8 | u32::from(start[2]) << 16;
        Some((value.wrapping_mul(0x9e37_79b1) >> 17) as usize)
    }

    fn add(&mut self, data: &[u8], at: usize) {
        if let Some(slot) = Self::slot(data, at) {
            self.before[at % WINDOW] = self.heads[slot];
            self.heads[slot] = at as u32 + 1;
        }
    }

    /// The longest repeat that starts at `at`, and how far back it lies.
    fn find(&self, data: &[u8], at: usize) -> (usize, usize) {
        let Some(slot) = Self::slot(data, at) else { return (0, 0) };
        let most = LONGEST.min(data.len() - at);
        let (mut best, mut place) = ((0, 0), self.heads[slot] as usize);
        for _ in 0..TRIES {
            if place == 0 || at - (place - 1) > WINDOW - 1 {
                break;
            }
            let from = place - 1;
            // Only one that goes on where the best one ends can be longer.
            if data[from + best.0] == data[at + best.0] {
                let length = (0..most).take_while(|step| data[from + step] == data[at + step]).count();
                if length > best.0 {
                    best = (length, at - from);
                    if length >= LONG_ENOUGH || length == most {
                        break;
                    }
                }
            }
            place = self.before[from % WINDOW] as usize;
        }
        best
    }
}

/// The code for `value` in one of the two tables, with the extra bits.
fn code(table: &[(usize, u8)], value: usize) -> (usize, u32, u8) {
    let index = table.partition_point(|(from, _)| *from <= value) - 1;
    (index, (value - table[index].0) as u32, table[index].1)
}

fn put_block(bits: &mut Bits, symbols: &[Symbol], last: bool) {
    let (mut letters, mut distances) = ([0u32; 286], [0u32; 30]);
    letters[END] = 1;
    for symbol in symbols {
        match symbol {
            Symbol::Byte(byte) => letters[usize::from(*byte)] += 1,
            Symbol::Repeat { length, distance } => {
                letters[257 + code(&LENGTHS, usize::from(*length)).0] += 1;
                distances[code(&DISTANCES, usize::from(*distance)).0] += 1;
            }
        }
    }
    // Some readers want two codes in each table, whether they are used or not.
    for one in distances[..2].iter_mut().chain(&mut letters[..1]) {
        *one = (*one).max(1);
    }
    let (letters, distances) = (Codes::new(&letters, 15), Codes::new(&distances, 15));
    bits.put(u32::from(last), 1);
    bits.put(2, 2);
    let used = |codes: &Codes, least: usize| codes.lengths.iter().rposition(|length| *length > 0).map_or(least, |last| (last + 1).max(least));
    let (letter_count, distance_count) = (used(&letters, 257), used(&distances, 1));
    let lengths: Vec<u8> = letters.lengths[..letter_count].iter().chain(&distances.lengths[..distance_count]).copied().collect();
    let runs = runs(&lengths);
    let mut counts = [0; 19];
    runs.iter().for_each(|(symbol, _, _)| counts[*symbol] += 1);
    let table = Codes::new(&counts, 7);
    let listed = ORDER.iter().rposition(|symbol| table.lengths[*symbol] > 0).map_or(4, |last| (last + 1).max(4));
    bits.put(letter_count as u32 - 257, 5);
    bits.put(distance_count as u32 - 1, 5);
    bits.put(listed as u32 - 4, 4);
    for symbol in &ORDER[..listed] {
        bits.put(u32::from(table.lengths[*symbol]), 3);
    }
    for (symbol, extra, count) in runs {
        table.put(bits, symbol);
        bits.put(extra, count);
    }
    for symbol in symbols {
        match symbol {
            Symbol::Byte(byte) => letters.put(bits, usize::from(*byte)),
            Symbol::Repeat { length, distance } => {
                let (index, extra, count) = code(&LENGTHS, usize::from(*length));
                letters.put(bits, 257 + index);
                bits.put(extra, count);
                let (index, extra, count) = code(&DISTANCES, usize::from(*distance));
                distances.put(bits, index);
                bits.put(extra, count);
            }
        }
    }
    letters.put(bits, END);
}

/// The lengths of codes with repeats among them written as such: the symbol,
/// and its extra bits.
fn runs(lengths: &[u8]) -> Vec<(usize, u32, u8)> {
    let mut out = Vec::new();
    for run in lengths.chunk_by(|one, other| one == other) {
        let (value, mut left) = (run[0], run.len());
        if value != 0 {
            out.push((usize::from(value), 0, 0));
            left -= 1;
        }
        while left >= 3 {
            let (symbol, least, most, count) = match (value, left) {
                (0, 11..) => (18, 11, 138, 7),
                (0, _) => (17, 3, 10, 3),
                _ => (16, 3, 6, 2),
            };
            let taken = left.min(most);
            out.push((symbol, (taken - least) as u32, count));
            left -= taken;
        }
        out.extend(std::iter::repeat_n((usize::from(value), 0, 0), left));
    }
    out
}

/// Codes that are shorter the more often a symbol comes.
struct Codes {
    lengths: Vec<u8>,
    codes: Vec<u16>,
}

impl Codes {
    /// For symbols that come as often as `counts` says, none longer than
    /// `limit` bits.
    fn new(counts: &[u32], limit: u8) -> Self {
        let mut counts = counts.to_vec();
        let mut lengths = depths(&counts);
        // Rare symbols count for more until the longest code is short enough.
        while lengths.iter().any(|length| *length > limit) {
            counts.iter_mut().filter(|count| **count > 0).for_each(|count| *count = *count / 2 + 1);
            lengths = depths(&counts);
        }
        // Codes of the same length follow each other, and the shorter ones
        // come first.
        let mut next = [0u16; 16];
        for length in 1..next.len() {
            let shorter = lengths.iter().filter(|other| usize::from(**other) == length - 1 && length > 1).count() as u16;
            next[length] = (next[length - 1] + shorter) << 1;
        }
        let codes = lengths.iter().map(|length| match usize::from(*length) {
            0 => 0,
            length => {
                let code = next[length];
                next[length] += 1;
                // They are written from their highest bit on.
                code.reverse_bits() >> (16 - length)
            }
        });
        Self { codes: codes.collect(), lengths }
    }

    fn put(&self, bits: &mut Bits, symbol: usize) {
        bits.put(u32::from(self.codes[symbol]), self.lengths[symbol]);
    }
}

/// How deep each symbol lies in the tree that joins the two rarest again and
/// again.
fn depths(counts: &[u32]) -> Vec<u8> {
    use std::cmp::Reverse;
    let mut parents = vec![usize::MAX; counts.len()];
    let mut heap: std::collections::BinaryHeap<_> = counts.iter().enumerate().filter(|(_, count)| **count > 0).map(|(symbol, count)| Reverse((u64::from(*count), symbol))).collect();
    if heap.len() == 1 {
        // A single symbol needs a bit too.
        return counts.iter().map(|count| u8::from(*count > 0)).collect();
    }
    while let (Some(Reverse((one, first))), Some(Reverse((other, second)))) = (heap.pop(), heap.pop()) {
        let joined = parents.len();
        parents.push(usize::MAX);
        (parents[first], parents[second]) = (joined, joined);
        heap.push(Reverse((one + other, joined)));
        if heap.len() == 1 {
            break;
        }
    }
    let mut deep = vec![0u8; parents.len()];
    // A parent always comes after its two.
    for node in (0..parents.len()).rev() {
        if parents[node] != usize::MAX {
            deep[node] = deep[parents[node]].saturating_add(1);
        }
    }
    deep.truncate(counts.len());
    deep
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads what `pack` wrote, by the letter of the format.
    struct Reader<'a> {
        data: &'a [u8],
        at: usize,
    }

    impl Reader<'_> {
        fn bits(&mut self, count: u8) -> usize {
            (0..count).fold(0, |value, bit| {
                let read = self.data[self.at / 8] >> (self.at % 8) & 1;
                self.at += 1;
                value | usize::from(read) << bit
            })
        }

        fn symbol(&mut self, lengths: &[usize]) -> usize {
            let (mut code, mut first, mut length) = (0, 0, 0);
            loop {
                length += 1;
                assert!(length <= 15, "no such code");
                code = code << 1 | self.bits(1);
                let same: Vec<usize> = (0..lengths.len()).filter(|symbol| lengths[*symbol] == length).collect();
                if code - first < same.len() {
                    return same[code - first];
                }
                first = (first + same.len()) << 1;
            }
        }
    }

    /// Whether the codes use up all that there are, which readers check.
    fn assert_complete(lengths: &[usize]) {
        let sum: usize = lengths.iter().filter(|length| **length > 0).map(|length| 1 << (15 - length)).sum();
        assert_eq!(sum, 1 << 15, "{lengths:?}");
    }

    fn unpack(data: &[u8]) -> Vec<u8> {
        assert_eq!((data[0], u16::from_be_bytes([data[0], data[1]]) % 31), (0x78, 0));
        let mut reader = Reader { data: &data[2..], at: 0 };
        let mut out: Vec<u8> = Vec::new();
        loop {
            let last = reader.bits(1);
            assert_eq!(reader.bits(2), 2);
            let (letters, distances, listed) = (reader.bits(5) + 257, reader.bits(5) + 1, reader.bits(4) + 4);
            let mut table = [0; 19];
            ORDER[..listed].iter().for_each(|symbol| table[*symbol] = reader.bits(3));
            assert_complete(&table);
            let mut lengths = Vec::new();
            while lengths.len() < letters + distances {
                let (value, count) = match reader.symbol(&table) {
                    16 => (lengths[lengths.len() - 1], reader.bits(2) + 3),
                    17 => (0, reader.bits(3) + 3),
                    18 => (0, reader.bits(7) + 11),
                    length => (length, 1),
                };
                lengths.extend(std::iter::repeat_n(value, count));
            }
            assert_eq!(lengths.len(), letters + distances);
            let (letters, distances) = lengths.split_at(letters);
            assert_complete(letters);
            assert_complete(distances);
            loop {
                match reader.symbol(letters) {
                    END => break,
                    byte @ 0..END => out.push(byte as u8),
                    length => {
                        let (from, extra) = LENGTHS[length - 257];
                        let length = from + reader.bits(extra);
                        let (from, extra) = DISTANCES[reader.symbol(distances)];
                        let distance = from + reader.bits(extra);
                        for _ in 0..length {
                            out.push(out[out.len() - distance]);
                        }
                    }
                }
            }
            if last == 1 {
                break;
            }
        }
        let end = reader.at.div_ceil(8);
        assert_eq!(reader.data[end..], adler(&out).to_be_bytes());
        out
    }

    /// The pixels in a file, as red, green and blue.
    fn read(file: &[u8]) -> (usize, usize, Vec<u8>) {
        let mut rest = file.strip_prefix(b"\x89PNG\r\n\x1a\n").unwrap();
        let (mut size, mut packed) = ((0, 0), Vec::new());
        while !rest.is_empty() {
            let number = |at: usize| u32::from_be_bytes(rest[at..at + 4].try_into().unwrap()) as usize;
            let length = number(0);
            assert_eq!(number(8 + length), crc(&rest[4..8 + length]) as usize);
            match &rest[4..8] {
                b"IHDR" => size = (number(8), number(12)),
                b"IDAT" => packed.extend(&rest[8..8 + length]),
                _ => {}
            }
            rest = &rest[12 + length..];
        }
        let length = size.0 * 3;
        let mut out: Vec<u8> = Vec::new();
        for (y, line) in unpack(&packed).chunks(length + 1).enumerate() {
            for x in 0..length {
                let at = y * length + x;
                let left = if x >= 3 { out[at - 3] } else { 0 };
                let over = if y > 0 { out[at - length] } else { 0 };
                let corner = if x >= 3 && y > 0 { out[at - length - 3] } else { 0 };
                let foretold = match line[0] {
                    1 => left,
                    2 => over,
                    3 => ((usize::from(left) + usize::from(over)) / 2) as u8,
                    4 => nearest(left, over, corner),
                    other => panic!("filter {other}"),
                };
                out.push(line[1 + x].wrapping_add(foretold));
            }
        }
        (size.0, size.1, out)
    }

    /// Numbers that look like chance and are the same each time.
    fn noise(seed: u32) -> impl Iterator<Item = u8> {
        std::iter::successors(Some(seed), |value| Some(value.wrapping_mul(1_664_525).wrapping_add(1_013_904_223))).map(|value| (value >> 24) as u8)
    }

    /// Something like a game: a sky, an even wall, and a noisy ground.
    fn scene(width: usize, height: usize, padding: usize) -> Picture {
        let mut grain = noise(7);
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend(match (x * 4 / width, y * 3 / height) {
                    (_, 0) => [(y / 2) as u8, 120, 200, 9],
                    (0 | 2, _) => [40, 44, 52, 0],
                    _ => [90 + grain.next().unwrap() % 24, (x + y) as u8, grain.next().unwrap(), 255],
                });
            }
            pixels.extend(std::iter::repeat_n(0xee, padding));
        }
        Picture { width, height, stride: width * 4 + padding, order: Order::Rgba, pixels }
    }

    fn colours(picture: &Picture) -> Vec<u8> {
        picture.pixels.chunks(picture.stride).flat_map(|row| row[..picture.width * 4].chunks(4).flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])).collect()
    }

    #[test]
    fn a_picture_comes_back_from_its_file_as_it_was() {
        for (width, height, padding) in [(1, 1, 0), (2, 3, 8), (321, 200, 0), (640, 360, 64)] {
            let picture = scene(width, height, padding);
            assert!(read(&encode(&picture).unwrap()) == (width, height, colours(&picture)), "{width}x{height}");
        }
    }

    #[test]
    fn blue_first_is_put_in_order() {
        let picture = Picture { width: 2, height: 1, stride: 8, order: Order::Bgra, pixels: vec![1, 2, 3, 0, 4, 5, 6, 0] };
        assert_eq!(read(&encode(&picture).unwrap()).2, [3, 2, 1, 6, 5, 4]);
    }

    #[test]
    fn any_bytes_survive_the_packing() {
        let random: Vec<u8> = noise(1).take(200_000).collect();
        // Rare letters next to very frequent ones make codes that are too long.
        let lopsided: Vec<u8> = (0..24u32).flat_map(|letter| std::iter::repeat_n(letter as u8, 1 << (letter * 3 / 4))).collect();
        // A repeat from as far back as one may lie, and from further.
        let far = |distance: usize| [&random[..300], &random[1000..1000 + distance - 300], &random[..300]].concat();
        for data in [Vec::new(), vec![5], vec![0; 100_000], lopsided, far(WINDOW - 1), far(WINDOW), far(WINDOW + 1), random.clone()] {
            assert!(unpack(&pack(&data)) == data, "{} bytes", data.len());
        }
    }

    #[test]
    fn an_even_picture_gets_small() {
        let picture = Picture { width: 640, height: 360, stride: 2560, order: Order::Rgba, pixels: vec![77; 2560 * 360] };
        let length = encode(&picture).unwrap().len();
        assert!(length < 4000, "{length}");
    }

    #[test]
    fn known_sums_come_out() {
        assert_eq!((crc(b"123456789"), adler(b"Wikipedia")), (0xcbf4_3926, 0x11e6_0398));
    }

    #[test]
    fn a_picture_that_is_not_whole_is_refused() {
        let picture = |width, height, stride, length| Picture { width, height, stride, order: Order::Rgba, pixels: vec![0; length] };
        assert!(encode(&picture(0, 1, 0, 0)).is_err());
        assert!(encode(&picture(2, 2, 8, 15)).is_err());
        assert!(encode(&picture(2, 2, 4, 64)).is_err());
        assert!(encode(&picture(2, 2, 12, 20)).is_ok(), "the last row needs no padding");
    }

    #[test]
    fn nothing_is_left_of_a_file_that_cannot_be_written() {
        let dir = std::env::temp_dir().join(format!("renver-png-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write(&scene(8, 8, 0), &dir.join("one.png")).unwrap();
        // A folder is in the way.
        std::fs::create_dir(dir.join("two.png")).unwrap();
        assert!(write(&scene(8, 8, 0), &dir.join("two.png")).unwrap_err().contains("two.png"));
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["one.png", "two.png"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Writes a large picture to `NVR_TEST_PNG`, for other programs to read,
    /// with `cargo test --release -- --ignored`.
    #[test]
    #[ignore = "measures"]
    fn a_large_picture_is_timed() {
        let picture = scene(2560, 1440, 0);
        let start = std::time::Instant::now();
        let file = encode(&picture).unwrap();
        eprintln!("{} bytes in {:?}", file.len(), start.elapsed());
        if let Some(path) = std::env::var_os("NVR_TEST_PNG") {
            std::fs::write(&path, &file).unwrap();
            std::fs::write(Path::new(&path).with_extension("rgb"), colours(&picture)).unwrap();
        }
    }
}
