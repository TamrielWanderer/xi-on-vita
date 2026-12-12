//! Microsoft cabinets (.cab), read front to back without seeking, so one can be unpacked as it
//! comes out of the RAR decoder. The game's installer keeps its files in seven of them (data1.cab
//! to data7.cab, beside FINAL_FANTASY_XI.msi) and the PlayOnline Viewer's in one inside its .msi.
//!
//! Each cabinet holds folders, each a stream of data blocks that its files are slices of. Supported:
//! stored and MSZIP folders (MSZIP: each block a deflate stream, "CK" first, whose matches may reach
//! back into the blocks before it). LZX and Quantum folders are an error, as are files that go on
//! into another cabinet; the game's cabinets have neither.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::PathBuf;

use md5::{Digest, Md5};
use miniz_oxide::inflate::core::{decompress, DecompressorOxide};
use miniz_oxide::inflate::TINFLStatus;

const TYPE_STORED: u16 = 0;
const TYPE_MSZIP: u16 = 1;
const FLAG_PREV: u16 = 0x1;
const FLAG_NEXT: u16 = 0x2;
const FLAG_RESERVE: u16 = 0x4;
/// MSZIP blocks hold at most 32 KB, and their matches reach back at most 32 KB
const WINDOW: usize = 1 << 16;

/// A file in a cabinet: its name (for an installer's cabinet, the File table's key), size, and
/// where it is in its folder.
#[derive(Clone, Debug)]
pub struct CabFile {
    pub name: String,
    pub size: u32,
    offset: u32,
    folder: u16,
}

struct Folder {
    start: u32,
    blocks: u16,
    kind: u16,
}

/// A reader that knows how far into the cabinet it is.
struct Counting<R> {
    r: R,
    at: u64,
}

impl<R: Read> Counting<R> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut b = [0u8; N];
        self.exact(&mut b)?;
        Ok(b)
    }
    fn exact(&mut self, b: &mut [u8]) -> Result<(), String> {
        self.r.read_exact(b).map_err(|e| format!("the cabinet ends early ({e})"))?;
        self.at += b.len() as u64;
        Ok(())
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.bytes::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.bytes()?))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn skip(&mut self, n: u64) -> Result<(), String> {
        let got = std::io::copy(&mut (&mut self.r).take(n), &mut std::io::sink()).map_err(|e| e.to_string())?;
        self.at += got;
        if got != n {
            return Err("the cabinet ends early".into());
        }
        Ok(())
    }
    fn skip_to(&mut self, at: u64) -> Result<(), String> {
        if at < self.at {
            return Err(format!("the cabinet's parts are out of order ({at} after {})", self.at));
        }
        self.skip(at - self.at)
    }
    fn cstring(&mut self) -> Result<String, String> {
        let mut s = Vec::new();
        loop {
            match self.u8()? {
                0 => break,
                c => s.push(c),
            }
            if s.len() > 1024 {
                return Err("a name in the cabinet is too long".into());
            }
        }
        // names are ASCII here; the flag for UTF-8 names is honoured by lossy decoding either way
        Ok(String::from_utf8_lossy(&s).into_owned())
    }
}

/// Unpacks the cabinet `r` reads. `place` says where each file goes (None: skip it); `progress`
/// gets the bytes unpacked so far. Returns the files written: their names in the cabinet, where
/// they went, and their MD5s.
pub fn extract(
    r: impl Read,
    place: &mut dyn FnMut(&CabFile) -> Option<PathBuf>,
    progress: &mut dyn FnMut(u64),
) -> Result<Vec<Written>, String> {
    let mut r = Counting { r, at: 0 };
    if &r.bytes::<4>()? != b"MSCF" {
        return Err("not a cabinet".into());
    }
    let _ = r.u32()?;
    let _size = r.u32()?;
    let _ = r.u32()?;
    let files_at = r.u32()?;
    let _ = r.u32()?;
    let _ = r.u16()?; // version
    let n_folders = r.u16()?;
    let n_files = r.u16()?;
    let flags = r.u16()?;
    let _ = r.u16()?; // set id
    let _ = r.u16()?; // index in the set
    let (mut folder_reserve, mut data_reserve) = (0u64, 0u64);
    if flags & FLAG_RESERVE != 0 {
        let header_reserve = r.u16()?;
        folder_reserve = r.u8()? as u64;
        data_reserve = r.u8()? as u64;
        r.skip(header_reserve as u64)?;
    }
    if flags & FLAG_PREV != 0 {
        r.cstring()?;
        r.cstring()?;
    }
    if flags & FLAG_NEXT != 0 {
        r.cstring()?;
        r.cstring()?;
    }
    let mut folders = Vec::with_capacity(n_folders as usize);
    for _ in 0..n_folders {
        let start = r.u32()?;
        let blocks = r.u16()?;
        let kind = r.u16()?;
        r.skip(folder_reserve)?;
        folders.push(Folder { start, blocks, kind });
    }
    r.skip_to(files_at as u64)?;
    let mut files = Vec::with_capacity(n_files as usize);
    for _ in 0..n_files {
        let size = r.u32()?;
        let offset = r.u32()?;
        let folder = r.u16()?;
        let _date = r.u16()?;
        let _time = r.u16()?;
        let _attrs = r.u16()?;
        let name = r.cstring()?;
        if folder >= 0xfffd {
            return Err(format!("{name} is split across cabinets (not supported)"));
        }
        if folder >= n_folders {
            return Err(format!("{name} is in a folder that is not there"));
        }
        files.push(CabFile { name, size, offset, folder });
    }

    let mut order: Vec<usize> = (0..folders.len()).collect();
    order.sort_by_key(|&i| folders[i].start);
    let mut written = Vec::new();
    let mut done = 0u64;
    let mut window = vec![0u8; WINDOW];
    let mut block = Vec::new();
    for fi in order {
        let folder = &folders[fi];
        // the folder's files, by where they start, and where each goes
        let mut mine: Vec<&CabFile> = files.iter().filter(|f| f.folder as usize == fi).collect();
        mine.sort_by_key(|f| f.offset);
        let mut out: Vec<Output> = mine
            .iter()
            .map(|f| Output { start: f.offset as u64, end: f.offset as u64 + f.size as u64, path: place(f), file: None, got: 0, md5: Md5::new() })
            .collect();
        if out.iter().all(|o| o.path.is_none()) {
            continue; // nothing wanted from it: its blocks are skipped with the next folder's
        }
        if !matches!(folder.kind & 0xf, TYPE_STORED | TYPE_MSZIP) {
            return Err(format!("a folder compressed with type {} (only stored and MSZIP are supported)", folder.kind & 0xf));
        }
        r.skip_to(folder.start as u64)?;
        let mut at = 0u64; // in the folder's unpacked stream
        let mut next = 0usize; // the first file not yet finished
        for _ in 0..folder.blocks {
            let _sum = r.u32()?;
            let packed = r.u16()? as usize;
            let unpacked = r.u16()? as usize;
            r.skip(data_reserve)?;
            block.resize(packed, 0);
            r.exact(&mut block)?;
            let wpos = (at as usize) & (WINDOW - 1);
            if folder.kind & 0xf == TYPE_STORED {
                if packed != unpacked {
                    return Err("a stored block whose sizes differ".into());
                }
                for (i, b) in block.iter().enumerate() {
                    window[(wpos + i) & (WINDOW - 1)] = *b;
                }
            } else {
                inflate_block(&block, &mut window, wpos, unpacked)?;
            }
            // what this block holds goes to the files it overlaps, each one that ends in it closed
            // at once: a block can hold hundreds of small files, more than a process started from
            // the Finder may have open (256)
            let end = at + unpacked as u64;
            for (i, o) in out.iter_mut().enumerate().skip(next) {
                if o.start >= end {
                    break;
                }
                let (from, to) = (o.start.max(at), o.end.min(end));
                if from < to {
                    o.write(&window, (from - at) as usize + wpos, (to - from) as usize)?;
                }
                if o.end <= end {
                    if let Some((path, md5)) = o.finish()? {
                        written.push(Written { name: mine[i].name.clone(), path, md5 });
                    }
                }
            }
            // (finish again is nothing: this moves past those, and files of no size where the block ends)
            while next < out.len() && out[next].end <= end {
                if let Some((path, md5)) = out[next].finish()? {
                    written.push(Written { name: mine[next].name.clone(), path, md5 });
                }
                next += 1;
            }
            at = end;
            done += unpacked as u64;
            progress(done);
        }
        for (i, o) in out.iter_mut().enumerate().skip(next) {
            if o.start == o.end {
                if let Some((path, md5)) = o.finish()? {
                    written.push(Written { name: mine[i].name.clone(), path, md5 });
                }
            } else if o.path.is_some() {
                return Err(format!("{}: the cabinet ends {} bytes short", mine[i].name, o.end - o.start - o.got));
            }
        }
    }
    Ok(written)
}

/// One MSZIP block into the window at wpos: "CK", then raw deflate whose matches may reach back
/// into what the window holds from the blocks before.
fn inflate_block(block: &[u8], window: &mut [u8], wpos: usize, unpacked: usize) -> Result<(), String> {
    if block.len() < 2 || &block[..2] != b"CK" {
        return Err("a damaged MSZIP block (no CK)".into());
    }
    let mut st = DecompressorOxide::new();
    let mut input = &block[2..];
    let mut pos = wpos;
    let mut made = 0usize;
    loop {
        let (status, used, out) = decompress(&mut st, input, window, pos, 0);
        input = &input[used..];
        made += out;
        pos = (pos + out) & (WINDOW - 1);
        match status {
            TINFLStatus::Done => break,
            // the window's end: carry on from its start
            TINFLStatus::HasMoreOutput if made <= WINDOW / 2 => continue,
            s => return Err(format!("a damaged MSZIP block ({s:?})")),
        }
    }
    if made != unpacked {
        return Err(format!("an MSZIP block made {made} bytes, not {unpacked}"));
    }
    Ok(())
}

struct Output {
    start: u64,
    end: u64,
    path: Option<PathBuf>,
    file: Option<BufWriter<File>>,
    got: u64,
    md5: Md5,
}

/// A file unpacked: its name in the cabinet, where it went, and its MD5.
pub struct Written {
    pub name: String,
    pub path: PathBuf,
    pub md5: [u8; 16],
}

impl Output {
    fn open(&mut self) -> Result<(), String> {
        if self.file.is_none() {
            if let Some(path) = &self.path {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
                }
                let f = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
                self.file = Some(BufWriter::with_capacity(1 << 18, f));
                #[cfg(test)]
                tests::OPEN.with(|o| {
                    let (now, peak) = o.get();
                    o.set((now + 1, peak.max(now + 1)));
                });
            }
        }
        Ok(())
    }

    /// n bytes of the window from `from` (wrapping)
    fn write(&mut self, window: &[u8], from: usize, n: usize) -> Result<(), String> {
        self.got += n as u64;
        if self.path.is_none() {
            return Ok(());
        }
        self.open()?;
        let f = self.file.as_mut().unwrap();
        let from = from & (WINDOW - 1);
        let first = n.min(WINDOW - from);
        let io = |e: std::io::Error| e.to_string();
        let (a, b) = (&window[from..from + first], &window[..n - first]);
        self.md5.update(a);
        self.md5.update(b);
        f.write_all(a).map_err(io)?;
        f.write_all(b).map_err(io)
    }

    fn finish(&mut self) -> Result<Option<(PathBuf, [u8; 16])>, String> {
        if self.path.is_none() {
            return Ok(None);
        }
        self.open()?;
        let mut f = self.file.take().unwrap();
        f.flush().map_err(|e| e.to_string())?;
        #[cfg(test)]
        tests::OPEN.with(|o| o.set((o.get().0 - 1, o.get().1)));
        let md5 = std::mem::take(&mut self.md5).finalize().into();
        Ok(self.path.take().map(|p| (p, md5)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Files extract has open on this thread: now, and the most at once.
        pub(super) static OPEN: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    }

    fn cabinet(a: &[u8], b: &[u8]) -> Vec<u8> {
        cabinet_of(&[("first", a), ("second", b)])
    }

    /// A one-folder MSZIP cabinet of `files` in 32 KB blocks, each its own deflate stream (flate2
    /// cannot make blocks that reach back into earlier ones; the game's cabinets test that).
    fn cabinet_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let data: Vec<u8> = files.iter().flat_map(|(_, d)| d.iter().copied()).collect();
        let mut blocks = Vec::new();
        for chunk in data.chunks(32768) {
            let mut c = flate2::Compress::new(flate2::Compression::default(), false);
            let mut out = Vec::with_capacity(chunk.len() + 64);
            c.compress_vec(chunk, &mut out, flate2::FlushCompress::Finish).unwrap();
            blocks.push((chunk.len(), [b"CK".as_slice(), &out].concat()));
        }
        let files_at = 36 + 8;
        let files_len: usize = files.iter().map(|(n, _)| 16 + n.len() + 1).sum();
        let data_at = files_at + files_len;
        let mut c = Vec::new();
        c.extend_from_slice(b"MSCF");
        c.extend_from_slice(&0u32.to_le_bytes());
        c.extend_from_slice(&0u32.to_le_bytes()); // size, unchecked
        c.extend_from_slice(&0u32.to_le_bytes());
        c.extend_from_slice(&(files_at as u32).to_le_bytes());
        c.extend_from_slice(&0u32.to_le_bytes());
        c.extend_from_slice(&[3, 1]);
        c.extend_from_slice(&1u16.to_le_bytes());
        c.extend_from_slice(&(files.len() as u16).to_le_bytes());
        c.extend_from_slice(&[0; 6]);
        c.extend_from_slice(&(data_at as u32).to_le_bytes());
        c.extend_from_slice(&(blocks.len() as u16).to_le_bytes());
        c.extend_from_slice(&TYPE_MSZIP.to_le_bytes());
        let mut off = 0;
        for (name, d) in files {
            c.extend_from_slice(&(d.len() as u32).to_le_bytes());
            c.extend_from_slice(&(off as u32).to_le_bytes());
            c.extend_from_slice(&[0; 8]);
            c.extend_from_slice(name.as_bytes());
            c.push(0);
            off += d.len();
        }
        for (len, b) in blocks {
            c.extend_from_slice(&0u32.to_le_bytes());
            c.extend_from_slice(&(b.len() as u16).to_le_bytes());
            c.extend_from_slice(&(len as u16).to_le_bytes());
            c.extend_from_slice(&b);
        }
        c
    }

    #[test]
    fn mszip_files_across_blocks() {
        let a: Vec<u8> = (0..50_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let b: Vec<u8> = (0..30_000u32).map(|i| (i % 13) as u8).collect();
        let cab = cabinet(&a, &b);
        let dir = std::env::temp_dir().join(format!("xi-cab-{}", std::process::id()));
        let got = extract(&cab[..], &mut |f| Some(dir.join(&f.name)), &mut |_| {}).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(std::fs::read(dir.join("first")).unwrap(), a);
        assert_eq!(std::fs::read(dir.join("second")).unwrap(), b);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A block of many small files (the game's ROM has blocks of hundreds) has only one open at a
    /// time, not all of them: a Mac app started from the Finder may have 256 open.
    #[test]
    fn small_files_one_open_at_a_time() {
        let data: Vec<Vec<u8>> = (0..1000u32).map(|i| vec![(i % 251) as u8; 1 + (i % 7) as usize]).collect();
        let names: Vec<String> = (0..data.len()).map(|i| format!("f{i}")).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|n| n.as_str()).zip(data.iter().map(|d| d.as_slice())).collect();
        let cab = cabinet_of(&files);
        let dir = std::env::temp_dir().join(format!("xi-cab-small-{}", std::process::id()));
        OPEN.with(|o| o.set((0, 0)));
        let got = extract(&cab[..], &mut |f| Some(dir.join(&f.name)), &mut |_| {}).unwrap();
        assert_eq!(got.len(), data.len());
        assert_eq!(OPEN.with(|o| o.get()), (0, 1));
        for (n, d) in names.iter().zip(&data) {
            assert_eq!(&std::fs::read(dir.join(n)).unwrap(), d);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Unpacks a real cabinet (XI_TEST_CAB) into XI_TEST_OUT:
    ///   XI_TEST_CAB=data7.cab XI_TEST_OUT=/tmp/x cargo test real_cab -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_cab() {
        let cab = std::env::var("XI_TEST_CAB").expect("XI_TEST_CAB");
        let out = PathBuf::from(std::env::var("XI_TEST_OUT").expect("XI_TEST_OUT"));
        let started = std::time::Instant::now();
        let f = std::io::BufReader::with_capacity(1 << 20, File::open(cab).unwrap());
        let got = extract(f, &mut |c| Some(out.join(&c.name)), &mut |_| {}).unwrap();
        let bytes: u64 = got.iter().map(|w| w.path.metadata().unwrap().len()).sum();
        let secs = started.elapsed().as_secs_f64();
        println!("{} files, {:.1} MB in {secs:.1} s ({:.0} MB/s)", got.len(), bytes as f64 / 1e6, bytes as f64 / 1e6 / secs);
    }
}
