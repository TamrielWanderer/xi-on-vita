//! RAR5 archives, read and unpacked in-process: no unrar program, so nothing for the OS to stop
//! or ask about. Square Enix ships the game as a RAR5 set (FFXIFullSetup_US.part1.exe, a
//! self-extractor, then part2.rar to part5.rar), and this is what unpacks it.
//!
//! Supported: multi-volume sets (an SFX first volume included), stored files (method 0) and the
//! RAR5 LZ coder (methods 1 to 5) with its four filters (delta, x86 E8 and E8E9, ARM), solid
//! archives, CRC32 checks. Not supported (an error says so): encryption, RAR 7's larger
//! dictionaries (compression version 1), and RAR4 and older.
//!
//! The format is RARLAB's published RAR 5.0 technical note; the decoder follows its structure:
//! blocks with optional Huffman tables, then literals, matches, repeated distances and filters.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

const SIGNATURE: &[u8] = b"Rar!\x1a\x07\x01\x00";
/// how far into the first volume the signature may be (an SFX module comes first)
const SFX_LIMIT: usize = 1 << 20;

const HEAD_MAIN: u64 = 1;
const HEAD_FILE: u64 = 2;
const HEAD_SERVICE: u64 = 3;
const HEAD_CRYPT: u64 = 4;
const HEAD_END: u64 = 5;

const HFL_EXTRA: u64 = 0x01;
const HFL_DATA: u64 = 0x02;
const HFL_SPLIT_BEFORE: u64 = 0x08;
const HFL_SPLIT_AFTER: u64 = 0x10;

const FHFL_DIRECTORY: u64 = 0x01;
const FHFL_UTIME: u64 = 0x02;
const FHFL_CRC32: u64 = 0x04;

const MHFL_SOLID: u64 = 0x04;
const EXTRA_CRYPT: u64 = 0x01;

/// One file or folder in the set, with where its packed data is (one piece per volume it spans).
#[derive(Clone, Debug)]
pub struct Entry {
    /// its path in the archive, '/'-separated
    pub name: String,
    pub dir: bool,
    pub size: u64,
    pub crc32: Option<u32>,
    /// compression version (0: RAR 5.0), method (0: stored) and dictionary size in bytes
    version: u32,
    method: u32,
    solid: bool,
    dict: u64,
    encrypted: bool,
    pieces: Vec<Piece>,
}

#[derive(Clone, Debug)]
struct Piece {
    volume: usize,
    offset: u64,
    len: u64,
}

pub struct Archive {
    volumes: Vec<PathBuf>,
    entries: Vec<Entry>,
}

/// The volumes of the set `first` starts: "name.part1.exe" (or .rar) then "name.part2.rar" and on,
/// with the same number of digits, while they exist. A single archive is a set of one.
pub fn volumes(first: &Path) -> Vec<PathBuf> {
    let mut out = vec![first.to_path_buf()];
    let Some(name) = first.file_name().and_then(|n| n.to_str()) else { return out };
    let lower = name.to_ascii_lowercase();
    let Some(at) = lower.rfind(".part") else { return out };
    let digits: String = lower[at + 5..].chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.parse::<u32>().ok() != Some(1) {
        return out;
    }
    let stem = &name[..at];
    for n in 2.. {
        let next = first.with_file_name(format!("{stem}.part{n:0width$}.rar", width = digits.len()));
        if !next.is_file() {
            break;
        }
        out.push(next);
    }
    out
}

fn vint(b: &[u8], p: &mut usize) -> Result<u64, String> {
    let mut v = 0u64;
    for shift in (0..70).step_by(7) {
        let c = *b.get(*p).ok_or("truncated header")?;
        *p += 1;
        v |= ((c & 0x7f) as u64) << shift.min(63);
        if c & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err("bad number in header".into())
}

fn u32le(b: &[u8], p: &mut usize) -> Result<u32, String> {
    let s = b.get(*p..*p + 4).ok_or("truncated header")?;
    *p += 4;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// The archive path as a relative path under the destination: no root, no "..".
fn safe_path(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(name.replace('\\', "/"));
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

impl Archive {
    /// Reads the headers of every volume of the set `first` starts.
    pub fn open(first: &Path) -> Result<Archive, String> {
        let volumes = volumes(first);
        let mut entries: Vec<Entry> = Vec::new();
        let mut solid_archive = false;
        for (vi, path) in volumes.iter().enumerate() {
            let show = || path.display().to_string();
            let mut f = File::open(path).map_err(|e| format!("{}: {e}", show()))?;
            let len = f.metadata().map_err(|e| e.to_string())?.len();
            let mut head = vec![0u8; SFX_LIMIT.min(len as usize)];
            f.read_exact(&mut head).map_err(|e| format!("{}: {e}", show()))?;
            let start = head
                .windows(SIGNATURE.len())
                .position(|w| w == SIGNATURE)
                .ok_or_else(|| {
                    if head.starts_with(b"Rar!\x1a\x07\x00") {
                        format!("{}: a RAR4 archive (only RAR5 is supported)", show())
                    } else {
                        format!("{}: not a RAR5 archive", show())
                    }
                })?;
            let mut off = (start + SIGNATURE.len()) as u64;
            loop {
                if off + 7 > len {
                    break; // no end-of-archive header: the volume ends here
                }
                f.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
                let mut pre = [0u8; 7];
                f.read_exact(&mut pre).map_err(|e| e.to_string())?;
                let mut p = 4;
                let size = vint(&pre, &mut p)? as usize;
                let size_len = p - 4;
                if size == 0 || size > 2 << 20 {
                    return Err(format!("{}: bad header at {off}", show()));
                }
                let mut hb = vec![0u8; size_len + size];
                f.seek(SeekFrom::Start(off + 4)).map_err(|e| e.to_string())?;
                f.read_exact(&mut hb).map_err(|e| format!("{}: {e}", show()))?;
                let want = u32::from_le_bytes([pre[0], pre[1], pre[2], pre[3]]);
                if crc32fast::hash(&hb) != want {
                    return Err(format!("{}: damaged header at {off}", show()));
                }
                let mut p = size_len;
                let kind = vint(&hb, &mut p)?;
                let flags = vint(&hb, &mut p)?;
                let extra = if flags & HFL_EXTRA != 0 { vint(&hb, &mut p)? as usize } else { 0 };
                let data = if flags & HFL_DATA != 0 { vint(&hb, &mut p)? } else { 0 };
                let data_at = off + 4 + hb.len() as u64;
                match kind {
                    HEAD_MAIN => {
                        solid_archive = vint(&hb, &mut p)? & MHFL_SOLID != 0;
                    }
                    HEAD_CRYPT => return Err("the archive is encrypted (not supported)".into()),
                    HEAD_FILE => {
                        let fflags = vint(&hb, &mut p)?;
                        let size = vint(&hb, &mut p)?;
                        let _attrs = vint(&hb, &mut p)?;
                        if fflags & FHFL_UTIME != 0 {
                            u32le(&hb, &mut p)?;
                        }
                        let crc = if fflags & FHFL_CRC32 != 0 { Some(u32le(&hb, &mut p)?) } else { None };
                        let comp = vint(&hb, &mut p)? as u32;
                        let _host = vint(&hb, &mut p)?;
                        let nlen = vint(&hb, &mut p)? as usize;
                        let name = String::from_utf8_lossy(hb.get(p..p + nlen).ok_or("truncated name")?).into_owned();
                        // the extra area is the header's last `extra` bytes: records of size, type, data
                        let mut encrypted = false;
                        let mut q = hb.len().saturating_sub(extra);
                        while q < hb.len() {
                            let rsize = vint(&hb, &mut q)? as usize;
                            let r = q;
                            if vint(&hb, &mut q)? == EXTRA_CRYPT {
                                encrypted = true;
                            }
                            q = r + rsize;
                        }
                        let piece = Piece { volume: vi, offset: data_at, len: data };
                        let continued = flags & HFL_SPLIT_BEFORE != 0;
                        match entries.last_mut() {
                            Some(last) if continued && last.name == name => {
                                last.pieces.push(piece);
                                // the whole file's CRC is in its last piece's header
                                if flags & HFL_SPLIT_AFTER == 0 {
                                    last.crc32 = crc;
                                    last.size = size;
                                }
                            }
                            _ if continued => return Err(format!("{}: {name} continues a file that is not there (a volume missing?)", show())),
                            _ => entries.push(Entry {
                                name,
                                dir: fflags & FHFL_DIRECTORY != 0,
                                size,
                                crc32: if flags & HFL_SPLIT_AFTER == 0 { crc } else { None },
                                version: comp & 0x3f,
                                method: (comp >> 7) & 7,
                                solid: comp & 0x40 != 0 || solid_archive,
                                dict: (128u64 << 10) << ((comp >> 10) & 0xf),
                                encrypted,
                                pieces: vec![piece],
                            }),
                        }
                    }
                    HEAD_SERVICE => {} // comments, quick open data: skipped with their data
                    HEAD_END => break,
                    _ => {}
                }
                off = data_at + data;
            }
        }
        if let Some(last) = entries.last() {
            let ends = last.pieces.last().map(|p| p.volume);
            if !last.dir && last.crc32.is_none() && ends == Some(volumes.len() - 1) && last.pieces.len() > 1 {
                return Err("the last file goes on into a volume that is not there".into());
            }
        }
        Ok(Archive { volumes, entries })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The volumes that hold some of `e`'s packed data.
    pub fn volumes_of(&self, e: &Entry) -> impl Iterator<Item = usize> + '_ {
        e.pieces.iter().map(|p| p.volume).collect::<Vec<_>>().into_iter()
    }

    pub fn volumes(&self) -> &[PathBuf] {
        &self.volumes
    }

    /// Unpacks the entries `want` picks into `dest` (the archive's folders kept), checking each
    /// file's CRC32. `progress` gets the bytes unpacked so far, the total of what is unpacked, and
    /// the file being unpacked. Returns the files written.
    pub fn extract(
        &self,
        dest: &Path,
        want: &dyn Fn(&Entry) -> bool,
        progress: &mut dyn FnMut(u64, u64, &str),
    ) -> Result<Vec<PathBuf>, String> {
        let total: u64 = self.entries.iter().filter(|e| want(e) && !e.dir).map(|e| e.size).sum();
        let mut done = 0u64;
        let mut written = Vec::new();
        let mut unpack: Option<Unpack> = None;
        // in a solid archive each file's window carries on from the one before: every file from
        // the first wanted one is decoded, those not wanted into nothing
        let any_solid = self.entries.iter().any(|e| e.solid && e.method != 0);
        let first_wanted = self.entries.iter().position(|e| want(e));
        for (i, e) in self.entries.iter().enumerate() {
            let wanted = want(e);
            let needed = wanted || (any_solid && first_wanted.is_some_and(|f| i > f) && e.method != 0 && !e.dir);
            if !needed {
                continue;
            }
            if e.encrypted {
                return Err(format!("{}: encrypted (not supported)", e.name));
            }
            let rel = safe_path(&e.name).ok_or_else(|| format!("{}: not a safe path", e.name))?;
            let path = dest.join(&rel);
            if e.dir {
                if wanted {
                    std::fs::create_dir_all(&path).map_err(|err| format!("{}: {err}", path.display()))?;
                }
                continue;
            }
            let mut sink: Box<dyn Write> = if wanted {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
                }
                let f = File::create(&path).map_err(|err| format!("{}: {err}", path.display()))?;
                Box::new(std::io::BufWriter::with_capacity(1 << 20, f))
            } else {
                Box::new(std::io::sink())
            };
            let base = done;
            self.decode(e, &mut sink, &mut unpack, &mut |n| progress(base + n, total, &e.name))?;
            sink.flush().map_err(|err| format!("{}: {err}", path.display()))?;
            drop(sink);
            if wanted {
                done += e.size;
                written.push(path);
            }
        }
        Ok(written)
    }
}

impl Archive {
    /// Unpacks one entry into `out`, checking its CRC32; `progress` gets the bytes unpacked so far.
    /// Only for archives that are not solid (a solid one's files need the ones before them).
    pub fn unpack(&self, e: &Entry, out: &mut dyn Write, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
        if e.solid && e.method != 0 {
            return Err(format!("{}: in a solid archive (unpack the whole archive instead)", e.name));
        }
        if e.dir || e.encrypted {
            return Err(format!("{}: not a file that can be unpacked", e.name));
        }
        self.decode(e, out, &mut None, progress)
    }

    fn decode(&self, e: &Entry, sink: &mut dyn Write, unpack: &mut Option<Unpack>, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
        let mut out = Counted { inner: sink, crc: crc32fast::Hasher::new(), n: 0, on: progress };
        let input = Pieces::new(&self.volumes, &e.pieces);
        if e.method == 0 {
            copy_stored(input, &mut out, e.size)?;
        } else {
            if e.version != 0 {
                return Err(format!("{}: RAR 7 compression (not supported)", e.name));
            }
            let keep = e.solid && unpack.as_ref().is_some_and(|u| u.win.len() as u64 >= e.dict);
            if !keep {
                *unpack = Some(Unpack::new(e.dict));
            }
            unpack.as_mut().unwrap().file(input, &mut out, e.size, keep).map_err(|err| format!("{}: {err}", e.name))?;
        }
        let (crc, n) = (out.crc.clone().finalize(), out.n);
        if n != e.size {
            return Err(format!("{}: unpacked {n} bytes of {}", e.name, e.size));
        }
        if let Some(want) = e.crc32 {
            if crc != want {
                return Err(format!("{}: damaged (CRC32 {crc:08x}, should be {want:08x})", e.name));
            }
        }
        Ok(())
    }
}

/// The packed data of one entry, its pieces read one after the other.
struct Pieces<'a> {
    volumes: &'a [PathBuf],
    pieces: &'a [Piece],
    next: usize,
    cur: Option<std::io::Take<BufReader<File>>>,
}

impl<'a> Pieces<'a> {
    fn new(volumes: &'a [PathBuf], pieces: &'a [Piece]) -> Self {
        Pieces { volumes, pieces, next: 0, cur: None }
    }
}

impl Read for Pieces<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if let Some(cur) = self.cur.as_mut() {
                let n = cur.read(buf)?;
                if n > 0 || buf.is_empty() {
                    return Ok(n);
                }
                self.cur = None;
            }
            let Some(p) = self.pieces.get(self.next) else { return Ok(0) };
            self.next += 1;
            let mut f = File::open(&self.volumes[p.volume])?;
            f.seek(SeekFrom::Start(p.offset))?;
            self.cur = Some(BufReader::with_capacity(1 << 20, f).take(p.len));
        }
    }
}

/// A writer that counts and checksums what goes through it, reporting now and then.
struct Counted<'a> {
    inner: &'a mut dyn Write,
    crc: crc32fast::Hasher,
    n: u64,
    on: &'a mut dyn FnMut(u64),
}

impl Write for Counted<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write_all(buf)?;
        self.crc.update(buf);
        let before = self.n >> 22;
        self.n += buf.len() as u64;
        if self.n >> 22 != before {
            (self.on)(self.n);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn copy_stored(mut input: Pieces, out: &mut Counted, size: u64) -> Result<(), String> {
    let n = std::io::copy(&mut (&mut input).take(size), out).map_err(|e| e.to_string())?;
    if n != size {
        return Err(format!("the archive ends early ({n} of {size} bytes)"));
    }
    Ok(())
}

/* --- the bit reader -------------------------------------------------------------------------- */

/// Big-endian bits from a byte stream, as RAR reads them: the next 16 bits are the top of a
/// window over the next three bytes. Past the end it reads zeros.
struct Bits<R: Read> {
    r: R,
    buf: Vec<u8>,
    /// the byte and bit being read; base is the stream offset of buf[0]
    pos: usize,
    bit: u32,
    base: u64,
    end: bool,
}

const AHEAD: usize = 64;

impl<R: Read> Bits<R> {
    fn new(r: R) -> Self {
        Bits { r, buf: Vec::with_capacity(1 << 18), pos: 0, bit: 0, base: 0, end: false }
    }

    /// keeps at least AHEAD bytes past pos in the buffer (zeros after the end)
    #[inline]
    fn ensure(&mut self) -> std::io::Result<()> {
        if self.pos + AHEAD <= self.buf.len() {
            return Ok(());
        }
        self.refill()
    }

    #[cold]
    fn refill(&mut self) -> std::io::Result<()> {
        self.buf.drain(..self.pos);
        self.base += self.pos as u64;
        self.pos = 0;
        let want = 1 << 18;
        while !self.end && self.buf.len() < want {
            let at = self.buf.len();
            self.buf.resize(want, 0);
            let n = self.r.read(&mut self.buf[at..])?;
            self.buf.truncate(at + n);
            if n == 0 {
                self.end = true;
            }
        }
        if self.end && self.buf.len() < self.pos + AHEAD {
            self.buf.resize(self.pos + AHEAD, 0);
        }
        Ok(())
    }

    /// stream offset of the byte being read
    #[inline]
    fn at(&self) -> u64 {
        self.base + self.pos as u64
    }

    #[inline]
    fn peek16(&self) -> u32 {
        let b = &self.buf[self.pos..];
        ((((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32) >> (8 - self.bit)) & 0xffff
    }

    #[inline]
    fn peek32(&self) -> u32 {
        let b = &self.buf[self.pos..];
        let v = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        (v << self.bit) | (((b[4] as u32) >> (8 - self.bit)) & (if self.bit == 0 { 0 } else { 0xff }))
    }

    #[inline]
    fn skip(&mut self, n: u32) {
        let t = self.bit + n;
        self.pos += (t >> 3) as usize;
        self.bit = t & 7;
    }

    #[inline]
    fn take(&mut self, n: u32) -> u32 {
        let v = self.peek16() >> (16 - n);
        self.skip(n);
        v
    }

    fn align(&mut self) {
        if self.bit != 0 {
            self.pos += 1;
            self.bit = 0;
        }
    }
}

/* --- Huffman tables -------------------------------------------------------------------------- */

const NC: usize = 306;
const DC: usize = 64;
const LDC: usize = 16;
const RC: usize = 44;
const BC: usize = 20;
const TABLES: usize = NC + DC + LDC + RC;
const QUICK: u32 = 10;

/// A canonical Huffman decoder: codes up to 15 bits, sorted by length then symbol, with a lookup
/// for the codes of QUICK bits or fewer.
struct Huff {
    /// the left-aligned 16-bit limit of the codes of each length, and where they start in num
    limit: [u32; 16],
    first: [u32; 16],
    num: Vec<u16>,
    quick_len: Vec<u8>,
    quick_num: Vec<u16>,
}

impl Huff {
    fn new(lengths: &[u8]) -> Huff {
        let mut count = [0u32; 16];
        for &l in lengths {
            count[(l & 15) as usize] += 1;
        }
        count[0] = 0;
        let (mut limit, mut first) = ([0u32; 16], [0u32; 16]);
        let mut upper = 0u32;
        for i in 1..16 {
            upper += count[i];
            limit[i] = upper << (16 - i);
            upper *= 2;
            first[i] = first[i - 1] + count[i - 1];
        }
        let mut next = first;
        let mut num = vec![0u16; lengths.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            let l = (l & 15) as usize;
            if l != 0 {
                num[next[l] as usize] = sym as u16;
                next[l] += 1;
            }
        }
        let mut h = Huff { limit, first, num, quick_len: vec![0; 1 << QUICK], quick_num: vec![0; 1 << QUICK] };
        let mut bits = 1usize;
        for code in 0..(1u32 << QUICK) {
            let field = code << (16 - QUICK);
            while bits < QUICK as usize && field >= h.limit[bits] {
                bits += 1;
            }
            h.quick_len[code as usize] = bits as u8;
            let pos = h.first[bits] + ((field - h.limit[bits - 1]) >> (16 - bits));
            h.quick_num[code as usize] = h.num.get(pos as usize).copied().unwrap_or(0);
        }
        h
    }

    #[inline]
    fn decode<R: Read>(&self, b: &mut Bits<R>) -> u16 {
        let field = b.peek16() & 0xfffe;
        if field < self.limit[QUICK as usize] {
            let code = (field >> (16 - QUICK)) as usize;
            b.skip(self.quick_len[code] as u32);
            return self.quick_num[code];
        }
        let mut bits = 15;
        for i in QUICK as usize + 1..15 {
            if field < self.limit[i] {
                bits = i;
                break;
            }
        }
        b.skip(bits as u32);
        let pos = self.first[bits] + ((field - self.limit[bits - 1]) >> (16 - bits));
        self.num.get(pos as usize).copied().unwrap_or(0)
    }
}

struct Tables {
    main: Huff,
    dist: Huff,
    low: Huff,
    rep: Huff,
}

fn read_tables<R: Read>(b: &mut Bits<R>) -> Result<Tables, String> {
    let io = |e: std::io::Error| e.to_string();
    b.ensure().map_err(io)?;
    let mut bl = [0u8; BC];
    let mut i = 0;
    while i < BC {
        let l = b.take(4) as u8;
        if l == 15 {
            let zeros = b.take(4) as usize;
            if zeros == 0 {
                bl[i] = 15;
                i += 1;
            } else {
                for _ in 0..zeros + 2 {
                    if i >= BC {
                        break;
                    }
                    bl[i] = 0;
                    i += 1;
                }
            }
        } else {
            bl[i] = l;
            i += 1;
        }
    }
    let bd = Huff::new(&bl);
    let mut t = [0u8; TABLES];
    let mut i = 0;
    while i < TABLES {
        b.ensure().map_err(io)?;
        let n = bd.decode(b);
        if n < 16 {
            t[i] = n as u8;
            i += 1;
        } else {
            let count = if n == 16 || n == 18 { b.take(3) as usize + 3 } else { b.take(7) as usize + 11 };
            let value = if n < 18 {
                if i == 0 {
                    return Err("bad table".into());
                }
                t[i - 1]
            } else {
                0
            };
            for _ in 0..count {
                if i >= TABLES {
                    break;
                }
                t[i] = value;
                i += 1;
            }
        }
    }
    Ok(Tables {
        main: Huff::new(&t[..NC]),
        dist: Huff::new(&t[NC..NC + DC]),
        low: Huff::new(&t[NC + DC..NC + DC + LDC]),
        rep: Huff::new(&t[NC + DC + LDC..]),
    })
}

/* --- the LZ decoder -------------------------------------------------------------------------- */

const MAX_FILTER: usize = 0x40_0000;
const MAX_FILTERS: usize = 8192;

#[derive(Clone, Copy, PartialEq)]
enum FilterKind {
    Delta(usize),
    E8,
    E8E9,
    Arm,
    None,
}

struct Filter {
    /// output positions (from the start of the stream), and the file's first one
    start: u64,
    len: usize,
    kind: FilterKind,
}

struct BlockHeader {
    /// stream offset of the block's last byte, and how many bits of it are used
    last_byte: u64,
    last_bits: u32,
    last_block: bool,
    tables: bool,
}

/// The decoder's state. In a solid archive it carries on from one file to the next.
struct Unpack {
    win: Vec<u8>,
    mask: u64,
    /// bytes decoded and bytes written, from the start of the (solid) stream
    pos: u64,
    written: u64,
    old: [u64; 4],
    last_len: u64,
    tables: Option<Tables>,
    filters: VecDeque<Filter>,
}

impl Unpack {
    fn new(dict: u64) -> Unpack {
        // at least 16 MB: a window must hold a filter's block (4 MB) and what is written behind it
        let size = dict.max(16 << 20).next_power_of_two();
        Unpack { win: vec![0; size as usize], mask: size - 1, pos: 0, written: 0, old: [0; 4], last_len: 0, tables: None, filters: VecDeque::new() }
    }

    /// Decodes one file's packed data, writing `size` bytes to out.
    fn file<R: Read>(&mut self, input: R, out: &mut dyn Write, size: u64, solid: bool) -> Result<(), String> {
        let io = |e: std::io::Error| e.to_string();
        if !solid {
            self.pos = 0;
            self.written = 0;
            self.old = [0; 4];
            self.last_len = 0;
            self.tables = None;
        }
        self.filters.clear();
        let file_start = self.pos;
        let file_end = file_start + size;
        let mut b = Bits::new(input);
        b.ensure().map_err(io)?;
        let mut block = read_block_header(&mut b)?;
        if block.tables {
            self.tables = Some(read_tables(&mut b)?);
        }
        if self.tables.is_none() {
            return Err("no Huffman tables".into());
        }
        let half = self.win.len() as u64 / 2;
        loop {
            b.ensure().map_err(io)?;
            let at = b.at();
            if at > block.last_byte || (at == block.last_byte && b.bit >= block.last_bits) {
                if block.last_block {
                    break;
                }
                block = read_block_header(&mut b)?;
                if block.tables {
                    self.tables = Some(read_tables(&mut b)?);
                }
                continue;
            }
            if self.pos - self.written >= half {
                self.flush(out, file_start, file_end)?;
                if self.pos - self.written >= half {
                    return Err("a filter that never ends".into());
                }
            }
            if self.pos >= file_end + MAX_FILTER as u64 {
                return Err("more data than the file holds".into());
            }
            let t = self.tables.as_ref().unwrap();
            let slot = t.main.decode(&mut b) as u64;
            if slot < 256 {
                let p = (self.pos & self.mask) as usize;
                self.win[p] = slot as u8;
                self.pos += 1;
            } else if slot >= 262 {
                let mut len = slot_to_length(&mut b, slot - 262);
                let dslot = t.dist.decode(&mut b) as u64;
                let mut dist;
                if dslot < 4 {
                    dist = 1 + dslot;
                } else {
                    let dbits = (dslot / 2 - 1) as u32;
                    dist = 1 + ((2 | (dslot & 1)) << dbits);
                    if dbits >= 4 {
                        if dbits > 4 {
                            dist += ((b.peek32() >> (36 - dbits)) as u64) << 4;
                            b.skip(dbits - 4);
                        }
                        dist += t.low.decode(&mut b) as u64;
                    } else {
                        dist += (b.peek16() >> (16 - dbits)) as u64;
                        b.skip(dbits);
                    }
                }
                if dist > 0x100 {
                    len += 1;
                    if dist > 0x2000 {
                        len += 1;
                        if dist > 0x40000 {
                            len += 1;
                        }
                    }
                }
                self.old = [dist, self.old[0], self.old[1], self.old[2]];
                self.last_len = len;
                self.copy(len, dist);
            } else if slot == 256 {
                let f = read_filter(&mut b, self.pos);
                if self.filters.len() >= MAX_FILTERS {
                    self.flush(out, file_start, file_end)?;
                    if self.filters.len() >= MAX_FILTERS {
                        self.filters.clear();
                    }
                }
                if f.len <= MAX_FILTER && f.kind != FilterKind::None {
                    self.filters.push_back(f);
                }
            } else if slot == 257 {
                if self.last_len != 0 {
                    self.copy(self.last_len, self.old[0]);
                }
            } else {
                let n = (slot - 258) as usize;
                let dist = self.old[n];
                for i in (1..=n).rev() {
                    self.old[i] = self.old[i - 1];
                }
                self.old[0] = dist;
                let lslot = t.rep.decode(&mut b) as u64;
                let len = slot_to_length(&mut b, lslot);
                self.last_len = len;
                self.copy(len, dist);
            }
        }
        // whatever filters still wait end with the file
        self.flush(out, file_start, file_end)?;
        if self.written < self.pos.min(file_end) {
            return Err("damaged data (a filter past the end)".into());
        }
        Ok(())
    }

    #[inline]
    fn copy(&mut self, len: u64, dist: u64) {
        let (mask, w) = (self.mask, &mut self.win);
        let mut src = self.pos.wrapping_sub(dist);
        let (s, d) = ((src & mask) as usize, (self.pos & mask) as usize);
        let n = len as usize;
        if dist >= len && s + n <= w.len() && d + n <= w.len() {
            w.copy_within(s..s + n, d);
        } else {
            for i in 0..len {
                w[((self.pos + i) & mask) as usize] = w[(src & mask) as usize];
                src = src.wrapping_add(1);
            }
        }
        self.pos += len;
    }

    /// Writes what is decoded, as far as the next filter that has not all come yet; a filter's
    /// block goes out filtered.
    fn flush(&mut self, out: &mut dyn Write, file_start: u64, file_end: u64) -> Result<(), String> {
        loop {
            let next = self.filters.front().map(|f| f.start);
            let upto = next.unwrap_or(self.pos).min(self.pos);
            if upto > self.written {
                self.write_window(out, self.written, upto, file_end)?;
                self.written = upto;
            }
            let Some(f) = self.filters.front() else { break };
            if f.start < self.written {
                self.filters.pop_front(); // overlaps what is out: a damaged stream, skipped as unrar does
                continue;
            }
            let end = f.start + f.len as u64;
            if self.pos < end {
                break;
            }
            let mut data: Vec<u8> = (f.start..end).map(|p| self.win[(p & self.mask) as usize]).collect();
            let data = apply_filter(&mut data, f.kind, (f.start - file_start) as u32);
            let keep = (file_end.saturating_sub(f.start) as usize).min(data.len());
            out.write_all(&data[..keep]).map_err(|e| e.to_string())?;
            self.written = end;
            self.filters.pop_front();
        }
        Ok(())
    }

    fn write_window(&self, out: &mut dyn Write, from: u64, to: u64, file_end: u64) -> Result<(), String> {
        let to = to.min(file_end);
        let mut p = from;
        while p < to {
            let i = (p & self.mask) as usize;
            let n = ((to - p) as usize).min(self.win.len() - i);
            out.write_all(&self.win[i..i + n]).map_err(|e| e.to_string())?;
            p += n as u64;
        }
        Ok(())
    }
}

fn slot_to_length<R: Read>(b: &mut Bits<R>, slot: u64) -> u64 {
    if slot < 8 {
        return 2 + slot;
    }
    let lbits = (slot / 4 - 1) as u32;
    let mut len = 2 + ((4 | (slot & 3)) << lbits);
    len += (b.peek16() >> (16 - lbits)) as u64;
    b.skip(lbits);
    len
}

fn read_block_header<R: Read>(b: &mut Bits<R>) -> Result<BlockHeader, String> {
    b.align();
    b.ensure().map_err(|e| e.to_string())?;
    let flags = b.take(8);
    let check = b.take(8);
    let count = ((flags >> 3) & 3) + 1;
    if count == 4 {
        return Err("bad block header".into());
    }
    let mut size = 0u32;
    for i in 0..count {
        size |= b.take(8) << (i * 8);
    }
    let sum = (0x5a ^ flags ^ size ^ (size >> 8) ^ (size >> 16)) & 0xff;
    if sum != check {
        return Err("damaged block header".into());
    }
    let start = b.at();
    Ok(BlockHeader {
        last_byte: (start + size as u64).saturating_sub(1),
        last_bits: (flags & 7) + 1,
        last_block: flags & 0x40 != 0,
        tables: flags & 0x80 != 0,
    })
}

fn read_filter<R: Read>(b: &mut Bits<R>, pos: u64) -> Filter {
    let number = |b: &mut Bits<R>| {
        let bytes = b.take(2) + 1;
        let mut v = 0u64;
        for i in 0..bytes {
            v |= (b.take(8) as u64) << (i * 8);
        }
        v
    };
    let start = pos + number(b);
    let len = number(b) as usize;
    let kind = match b.take(3) {
        0 => FilterKind::Delta(b.take(5) as usize + 1),
        1 => FilterKind::E8,
        2 => FilterKind::E8E9,
        3 => FilterKind::Arm,
        _ => FilterKind::None,
    };
    Filter { start, len, kind }
}

/// Undoes a filter on its block; `offset` is where the block is in the file.
fn apply_filter(data: &mut Vec<u8>, kind: FilterKind, offset: u32) -> Vec<u8> {
    match kind {
        FilterKind::E8 | FilterKind::E8E9 => {
            const FILE_SIZE: u32 = 0x100_0000;
            let second = if kind == FilterKind::E8E9 { 0xe9 } else { 0xe8 };
            let mut i = 0usize;
            while i + 4 < data.len() {
                let byte = data[i];
                i += 1;
                if byte == 0xe8 || byte == second {
                    let off = (i as u32).wrapping_add(offset) % FILE_SIZE;
                    let addr = u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
                    let new = if addr & 0x8000_0000 != 0 {
                        (addr.wrapping_add(off) & 0x8000_0000 == 0).then(|| addr.wrapping_add(FILE_SIZE))
                    } else {
                        (addr.wrapping_sub(FILE_SIZE) & 0x8000_0000 != 0).then(|| addr.wrapping_sub(off))
                    };
                    if let Some(v) = new {
                        data[i..i + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    i += 4;
                }
            }
            std::mem::take(data)
        }
        FilterKind::Arm => {
            let mut i = 0usize;
            while i + 3 < data.len() {
                if data[i + 3] == 0xeb {
                    let v = data[i] as u32 | (data[i + 1] as u32) << 8 | (data[i + 2] as u32) << 16;
                    let v = v.wrapping_sub(offset.wrapping_add(i as u32) / 4);
                    data[i] = v as u8;
                    data[i + 1] = (v >> 8) as u8;
                    data[i + 2] = (v >> 16) as u8;
                }
                i += 4;
            }
            std::mem::take(data)
        }
        FilterKind::Delta(channels) => {
            let mut out = vec![0u8; data.len()];
            let mut src = 0;
            for ch in 0..channels {
                let mut prev = 0u8;
                let mut d = ch;
                while d < out.len() {
                    prev = prev.wrapping_sub(data[src]);
                    out[d] = prev;
                    src += 1;
                    d += channels;
                }
            }
            out
        }
        FilterKind::None => std::mem::take(data),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_paths() {
        let mut p = 0;
        assert_eq!(vint(&[0x85, 0x80, 0x80, 0x80, 0x00], &mut p).unwrap(), 5);
        assert_eq!(p, 5);
        assert_eq!(safe_path("a/b/c.cab"), Some(PathBuf::from("a/b/c.cab")));
        assert_eq!(safe_path("../x"), None);
        assert_eq!(safe_path("/etc/x"), None);
        assert_eq!(safe_path("a\\..\\..\\x"), None);
    }

    #[test]
    fn huffman_decodes_canonical_codes() {
        // lengths 1, 2, 3, 3: codes 0, 10, 110, 111
        let h = Huff::new(&[1, 2, 3, 3]);
        let mut b = Bits::new(&[0b0101_1011, 0b1000_0000, 0, 0, 0, 0][..]);
        b.ensure().unwrap();
        let got: Vec<u16> = (0..5).map(|_| h.decode(&mut b)).collect();
        assert_eq!(got, [0, 1, 2, 3, 0]);
    }

    #[test]
    fn delta_filter() {
        // two channels: 1, 2, 3 and 10, 20, 30 stored as negated differences
        let mut d = vec![255, 255, 255, 246, 246, 246];
        assert_eq!(apply_filter(&mut d, FilterKind::Delta(2), 0), [1, 10, 2, 20, 3, 30]);
    }

    #[test]
    fn volumes_are_found_by_number() {
        let dir = std::env::temp_dir().join(format!("xi-rar-vol-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["Set.part1.exe", "Set.part2.rar", "Set.part3.rar", "Set.part5.rar"] {
            std::fs::write(dir.join(n), b"").unwrap();
        }
        let v = volumes(&dir.join("Set.part1.exe"));
        assert_eq!(v.len(), 3);
        assert!(v[2].ends_with("Set.part3.rar"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Lists and unpacks a real set (XI_TEST_RAR: its first volume) into XI_TEST_OUT, only the
    /// entries whose names contain XI_TEST_PICK when that is set:
    ///   XI_TEST_RAR=~/Downloads/FFXIFullSetup_US.part1.exe XI_TEST_OUT=/tmp/x cargo test real_set -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_set() {
        let first = PathBuf::from(std::env::var("XI_TEST_RAR").expect("XI_TEST_RAR"));
        let out = PathBuf::from(std::env::var("XI_TEST_OUT").expect("XI_TEST_OUT"));
        let pick = std::env::var("XI_TEST_PICK").unwrap_or_default();
        let a = Archive::open(&first).unwrap();
        println!("{} volumes, {} entries", a.volumes().len(), a.entries().len());
        let started = std::time::Instant::now();
        let files = a
            .extract(&out, &|e| e.name.contains(&pick), &mut |done, total, name| {
                eprint!("\r{:5.1}%  {name}                ", done as f64 * 100.0 / total.max(1) as f64)
            })
            .unwrap();
        let bytes: u64 = files.iter().map(|f| f.metadata().unwrap().len()).sum();
        let secs = started.elapsed().as_secs_f64();
        println!("\n{} files, {:.1} MB in {secs:.1} s ({:.0} MB/s)", files.len(), bytes as f64 / 1e6, bytes as f64 / 1e6 / secs);
    }
}
