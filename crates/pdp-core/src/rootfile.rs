//! A small reader for ROOT files: just enough to read the columns of a
//! `TNtuple` (one `Float_t` per entry and branch), which is how a proton CT
//! reconstruction stores its volume and how the list of measured particles
//! of a radiograph is stored.
//!
//! It follows the file format as ROOT 6 writes it - `TFile` header, key
//! list, the streamed `TNtuple` / `TTree` (class version 20) with plain
//! `TBranch` (version 13) and `TLeafF`, baskets on disk or embedded in the
//! tree, uncompressed or zlib - and refuses everything else by name rather
//! than guessing. A ROOT file is untrusted binary input: every length and
//! offset in it is checked against the data that is really there before it
//! is used, so a damaged or truncated file is an error message, not a panic
//! and not an allocation of whatever size the file claims.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Set in a byte count, to tell it from a class tag.
const BYTE_COUNT_MASK: u32 = 0x4000_0000;
/// Set in a class tag that refers to a class named earlier in the buffer.
const CLASS_MASK: u32 = 0x8000_0000;
/// Class tag that is followed by the class name.
const NEW_CLASS_TAG: u32 = 0xFFFF_FFFF;
/// ROOT counts references from 2: 0 is the null pointer, 1 the object itself.
const MAP_OFFSET: u64 = 2;
/// Keys and directories with a version above this use 64-bit file offsets.
const BIG_KEY_VERSION: i16 = 1000;
/// The same for the file header, where the version is that of ROOT itself.
const BIG_FILE_VERSION: i32 = 1_000_000;
/// ROOT itself never writes a single object larger than this (1 GiB).
const MAX_OBJECT_BYTES: u64 = 1 << 30;
/// Deflate cannot expand data by more than a factor of about 1030.
const MAX_DEFLATE_RATIO: u64 = 1100;

const TTREE_VERSION: i16 = 20;
const TBRANCH_VERSION: i16 = 13;

/// Big-endian reader over bytes that are already in memory.
struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Cursor { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|end| *end <= self.buf.len())
            .ok_or("the data ends before the object is complete")?;
        let bytes = &self.buf[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        Ok(self.take(N)?.try_into().expect("take returned N bytes"))
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(i16::from_be_bytes(self.array()?))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_be_bytes(self.array()?))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.array()?))
    }
    fn i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_be_bytes(self.array()?))
    }

    /// A file offset or length: never negative.
    fn offset(&mut self, big: bool) -> Result<u64, String> {
        let v = if big {
            self.i64()?
        } else {
            i64::from(self.i32()?)
        };
        u64::try_from(v).map_err(|_| format!("negative file offset {v}"))
    }

    /// A count that sizes something: never negative.
    fn count(&mut self, what: &str) -> Result<usize, String> {
        let v = self.i32()?;
        usize::try_from(v).map_err(|_| format!("{what} is negative ({v})"))
    }

    /// `TString`: one length byte, or 255 and a 32-bit length.
    fn string(&mut self) -> Result<String, String> {
        let n = match self.u8()? {
            255 => self.count("a string length")?,
            n => usize::from(n),
        };
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }

    /// Zero-terminated class name.
    fn c_string(&mut self) -> Result<String, String> {
        let rest = &self.buf[self.pos..];
        let n = rest
            .iter()
            .position(|b| *b == 0)
            .ok_or("a class name is not terminated")?;
        let s = String::from_utf8_lossy(&rest[..n]).into_owned();
        self.pos += n + 1;
        Ok(s)
    }

    /// Byte count and class version of a streamed object; returns where the
    /// object ends, and the version.
    fn object_header(&mut self, what: &str) -> Result<(usize, i16), String> {
        let end = self.byte_count(what)?;
        Ok((end, self.i16()?))
    }

    /// A byte count; returns the position it counts up to.
    fn byte_count(&mut self, what: &str) -> Result<usize, String> {
        let bc = self.u32()?;
        if bc & BYTE_COUNT_MASK == 0 {
            return Err(format!("{what}: expected a byte count, found {bc:#010x}"));
        }
        let end = self.pos + (bc & !BYTE_COUNT_MASK) as usize;
        if end > self.buf.len() {
            return Err(format!("{what} is longer than the data that holds it"));
        }
        Ok(end)
    }

    fn skip_object(&mut self, what: &str) -> Result<(), String> {
        self.pos = self.byte_count(what)?;
        Ok(())
    }

    fn t_object(&mut self) -> Result<(), String> {
        const IS_REFERENCED: u32 = 1 << 4;
        let _version = self.i16()?;
        let _unique_id = self.u32()?;
        let bits = self.u32()?;
        if bits & IS_REFERENCED != 0 {
            self.take(2)?; // process id
        }
        Ok(())
    }

    /// `TNamed`: returns the name.
    fn t_named(&mut self, what: &str) -> Result<String, String> {
        let (end, _version) = self.object_header(what)?;
        self.t_object()?;
        let name = self.string()?;
        let _title = self.string()?;
        self.finish(end, what)?;
        Ok(name)
    }

    /// Header of a `TObjArray`; returns where it ends and how many slots it has.
    fn obj_array(&mut self, what: &str) -> Result<(usize, usize), String> {
        let (end, _version) = self.object_header(what)?;
        self.t_object()?;
        let _name = self.string()?;
        let n = self.count(what)?;
        let _lower_bound = self.i32()?;
        Ok((end, n))
    }

    /// An array member (`//[fN]`): a flag byte, then - unless the pointer
    /// was null - the elements.
    fn i64_array(&mut self, n: usize, what: &str) -> Result<Vec<i64>, String> {
        if self.u8()? == 0 {
            return Ok(Vec::new());
        }
        let bytes = self.take(
            n.checked_mul(8)
                .ok_or_else(|| format!("{what} is too long"))?,
        )?;
        Ok(bytes
            .chunks_exact(8)
            .map(|b| i64::from_be_bytes(b.try_into().expect("8 bytes")))
            .collect())
    }

    fn i32_array(&mut self, n: usize, what: &str) -> Result<Vec<i32>, String> {
        if self.u8()? == 0 {
            return Ok(Vec::new());
        }
        let bytes = self.take(
            n.checked_mul(4)
                .ok_or_else(|| format!("{what} is too long"))?,
        )?;
        Ok(bytes
            .chunks_exact(4)
            .map(|b| i32::from_be_bytes(b.try_into().expect("4 bytes")))
            .collect())
    }

    /// The object must end exactly where its byte count says. Anything else
    /// means the layout is not the one this reader knows.
    fn finish(&mut self, end: usize, what: &str) -> Result<(), String> {
        if self.pos != end {
            return Err(format!(
                "{what} has an unexpected layout (it ends at byte {end}, read up to {})",
                self.pos
            ));
        }
        Ok(())
    }
}

/// The classes named so far in one streamed object. A class is named once,
/// later objects refer to the position of that name.
struct Classes {
    /// Length of the key header in front of the object: references count
    /// from the start of the key.
    key_len: u64,
    by_reference: HashMap<u64, String>,
}

impl Classes {
    /// Read a class tag and return the class name.
    fn read(&mut self, c: &mut Cursor) -> Result<String, String> {
        let tag_pos = c.pos as u64;
        let tag = c.u32()?;
        if tag == NEW_CLASS_TAG {
            let name = c.c_string()?;
            self.by_reference
                .insert(tag_pos + self.key_len + MAP_OFFSET, name.clone());
            Ok(name)
        } else if tag & CLASS_MASK != 0 {
            self.by_reference
                .get(&u64::from(tag & !CLASS_MASK))
                .cloned()
                .ok_or_else(|| format!("class reference {tag:#010x} points nowhere"))
        } else {
            Err(format!("expected a class tag, found {tag:#010x}"))
        }
    }
}

/// Header of a `TKey`: where an object is and how long.
#[derive(Debug, Clone)]
struct Key {
    /// Key header plus (compressed) object.
    n_bytes: u64,
    /// Object length after decompression.
    obj_len: u64,
    key_len: u64,
    cycle: i16,
    seek: u64,
    class: String,
    name: String,
}

impl Key {
    fn read(c: &mut Cursor) -> Result<Key, String> {
        let n_bytes = c.i32()?;
        let version = c.i16()?;
        let obj_len = c.i32()?;
        let _datime = c.u32()?;
        let key_len = c.i16()?;
        let cycle = c.i16()?;
        let big = version > BIG_KEY_VERSION;
        let seek = c.offset(big)?;
        let _seek_parent = c.offset(big)?;
        let class = c.string()?;
        let name = c.string()?;
        let _title = c.string()?;
        let positive = |v: i64, what: &str| {
            u64::try_from(v).map_err(|_| format!("key '{name}': {what} is negative ({v})"))
        };
        Ok(Key {
            n_bytes: positive(n_bytes.into(), "its size")?,
            obj_len: positive(obj_len.into(), "its object length")?,
            key_len: positive(key_len.into(), "its header length")?,
            cycle,
            seek,
            class,
            name,
        })
    }
}

/// Inflate the compressed part of a key into `obj_len` bytes. ROOT stores
/// it as blocks of at most 16 MiB, each with a 9-byte header: two letters
/// for the algorithm, the method, and the compressed and uncompressed size
/// as 3-byte little-endian numbers.
fn decompress(src: &[u8], obj_len: usize) -> Result<Vec<u8>, String> {
    if obj_len as u64 > (src.len() as u64).saturating_mul(MAX_DEFLATE_RATIO) {
        return Err(format!(
            "{} compressed bytes cannot hold an object of {obj_len} bytes",
            src.len()
        ));
    }
    let mut out = Vec::new();
    let mut pos = 0;
    while out.len() < obj_len {
        let header = src
            .get(pos..pos + 9)
            .ok_or("compressed data ends before the object is complete")?;
        let size = |b: &[u8]| usize::from(b[0]) | usize::from(b[1]) << 8 | usize::from(b[2]) << 16;
        let (packed, unpacked) = (size(&header[3..6]), size(&header[6..9]));
        match &header[..2] {
            b"ZL" => {}
            other => {
                let name = match other {
                    b"ZS" => "ZSTD",
                    b"L4" => "LZ4",
                    b"XZ" => "LZMA",
                    b"CS" => "the old ROOT zlib variant",
                    _ => "an unknown algorithm",
                };
                return Err(format!(
                    "the file is compressed with {name} ('{}'); only zlib, ROOT's default, \
                     is supported - rewrite it with e.g. `hadd -f101 new.root old.root`",
                    String::from_utf8_lossy(other)
                ));
            }
        }
        let block = src
            .get(pos + 9..pos + 9 + packed)
            .ok_or("a compressed block is longer than the data that holds it")?;
        let start = out.len();
        if unpacked > obj_len - start {
            return Err("compressed data unpacks to more than the object length".into());
        }
        out.resize(start + unpacked, 0);
        let written = miniz_oxide::inflate::decompress_slice_iter_to_slice(
            &mut out[start..],
            std::iter::once(block),
            true,
            false,
        )
        .map_err(|e| format!("zlib: corrupt compressed data ({e:?})"))?;
        if written != unpacked || unpacked == 0 {
            return Err("a compressed block does not unpack to its announced size".into());
        }
        pos += 9 + packed;
    }
    Ok(out)
}

/// Where the entries of one basket are.
#[derive(Debug)]
enum Source {
    /// A `TBasket` key in the file: its offset and total size.
    Disk { seek: u64, n_bytes: u64 },
    /// A basket that was stored inside the tree object.
    Embedded(Vec<f32>),
}

#[derive(Debug)]
struct Basket {
    first_entry: u64,
    entries: u64,
    source: Source,
}

/// One column of the ntuple.
#[derive(Debug)]
pub struct Branch {
    pub name: String,
    baskets: Vec<Basket>,
}

/// A `TNtuple` as far as it is needed to read its columns.
#[derive(Debug)]
pub struct Tree {
    pub entries: u64,
    pub branches: Vec<Branch>,
}

impl Tree {
    pub fn branch(&self, name: &str) -> Result<&Branch, String> {
        self.branches
            .iter()
            .find(|b| b.name == name)
            .ok_or_else(|| {
                let names: Vec<&str> = self.branches.iter().map(|b| b.name.as_str()).collect();
                format!(
                    "the ntuple has no column '{name}' (it has: {})",
                    names.join(", ")
                )
            })
    }
}

pub struct RootFile<R> {
    reader: R,
    len: u64,
    keys: Vec<Key>,
}

impl RootFile<File> {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("cannot open file: {e}"))?;
        let len = file
            .metadata()
            .map_err(|e| format!("cannot read file size: {e}"))?
            .len();
        RootFile::new(file, len)
    }
}

impl<R: Read + Seek> RootFile<R> {
    pub fn new(reader: R, len: u64) -> Result<Self, String> {
        let mut f = RootFile {
            reader,
            len,
            keys: Vec::new(),
        };
        f.read_directory()?;
        Ok(f)
    }

    /// `n` bytes at `offset`, after checking that the file has them.
    fn bytes_at(&mut self, offset: u64, n: u64) -> Result<Vec<u8>, String> {
        let end = offset
            .checked_add(n)
            .filter(|end| *end <= self.len)
            .ok_or_else(|| {
                format!(
                    "the file ends at byte {}, but {n} bytes at {offset} are needed - \
                     is it complete?",
                    self.len
                )
            })?;
        if n > MAX_OBJECT_BYTES {
            return Err(format!(
                "an object of {n} bytes is too large (to byte {end})"
            ));
        }
        let mut buf = vec![0; n as usize];
        self.reader
            .seek(SeekFrom::Start(offset))
            .and_then(|_| self.reader.read_exact(&mut buf))
            .map_err(|e| format!("reading {n} bytes at {offset}: {e}"))?;
        Ok(buf)
    }

    /// File header, top directory and its list of keys.
    fn read_directory(&mut self) -> Result<(), String> {
        let header = self.bytes_at(0, self.len.min(64))?;
        let mut c = Cursor::new(&header);
        if c.take(4).ok() != Some(b"root") {
            return Err("not a ROOT file (it does not start with 'root')".into());
        }
        let truncated = |_| "the ROOT file header is incomplete".to_string();
        let version = c.i32().map_err(truncated)?;
        let begin = c.offset(false).map_err(truncated)?;
        let big = version >= BIG_FILE_VERSION;
        let end = c.offset(big).map_err(truncated)?;
        let _seek_free = c.offset(big).map_err(truncated)?;
        let _n_bytes_free = c.i32().map_err(truncated)?;
        let _n_free = c.i32().map_err(truncated)?;
        let n_bytes_name = c.offset(false).map_err(truncated)?;
        if end > self.len {
            return Err(format!(
                "the file is incomplete: it should have {end} bytes and has {}",
                self.len
            ));
        }

        // The directory record follows the name of the file.
        let dir = self.bytes_at(begin.saturating_add(n_bytes_name), 42)?;
        let mut c = Cursor::new(&dir);
        let dir_version = c.i16()?;
        let _created = c.u32()?;
        let _modified = c.u32()?;
        let n_bytes_keys = c.offset(false)?;
        let _n_bytes_name = c.i32()?;
        let big = dir_version > BIG_KEY_VERSION;
        let _seek_dir = c.offset(big)?;
        let _seek_parent = c.offset(big)?;
        let seek_keys = c.offset(big)?;

        let list = self.bytes_at(seek_keys, n_bytes_keys)?;
        let mut c = Cursor::new(&list);
        let own = Key::read(&mut c).map_err(|e| format!("list of keys: {e}"))?;
        c.pos = usize::try_from(own.key_len)
            .ok()
            .filter(|p| *p <= list.len())
            .ok_or("the list of keys is damaged")?;
        let n = c.count("the number of keys")?;
        for _ in 0..n {
            self.keys
                .push(Key::read(&mut c).map_err(|e| format!("list of keys: {e}"))?);
        }
        Ok(())
    }

    /// The object of a key, decompressed.
    fn object(&mut self, key: &Key) -> Result<Vec<u8>, String> {
        if key.key_len > key.n_bytes || key.obj_len > MAX_OBJECT_BYTES {
            return Err(format!("key '{}' is damaged", key.name));
        }
        let packed = self.bytes_at(key.seek + key.key_len, key.n_bytes - key.key_len)?;
        if packed.len() as u64 == key.obj_len {
            Ok(packed)
        } else {
            decompress(&packed, key.obj_len as usize)
        }
    }

    /// Read the description of the `TNtuple` called `name`. Of several
    /// cycles (`ntuple;4`, `ntuple;5`) the highest is the current one.
    pub fn tree(&mut self, name: &str) -> Result<Tree, String> {
        let key = self
            .keys
            .iter()
            .filter(|k| k.name == name)
            .max_by_key(|k| k.cycle)
            .cloned()
            .ok_or_else(|| {
                let mut have: Vec<String> = self
                    .keys
                    .iter()
                    .map(|k| format!("{} ({})", k.name, k.class))
                    .collect();
                have.dedup();
                format!(
                    "the file has no object '{name}' (it has: {})",
                    if have.is_empty() {
                        "nothing".into()
                    } else {
                        have.join(", ")
                    }
                )
            })?;
        if key.class != "TNtuple" {
            return Err(format!(
                "'{name}' is a {}, not a TNtuple",
                if key.class.is_empty() {
                    "nameless class"
                } else {
                    &key.class
                }
            ));
        }
        let data = self.object(&key)?;
        parse_tree(&data, key.key_len).map_err(|e| format!("ntuple '{name}': {e}"))
    }

    /// The values of one basket that is in the file.
    fn basket(
        &mut self,
        branch: &Branch,
        b: &Basket,
        seek: u64,
        n_bytes: u64,
    ) -> Result<Vec<f32>, String> {
        let raw = self.bytes_at(seek, n_bytes)?;
        let mut c = Cursor::new(&raw);
        let damaged = |why: &str| {
            format!(
                "column '{}': the basket at byte {seek} is damaged ({why})",
                branch.name
            )
        };
        let key = Key::read(&mut c).map_err(|e| damaged(&e))?;
        if key.class != "TBasket" || key.name != branch.name {
            return Err(damaged("it is not a basket of this column"));
        }
        if key.n_bytes != n_bytes || key.key_len > n_bytes || key.obj_len > MAX_OBJECT_BYTES {
            return Err(damaged("its sizes do not agree"));
        }
        let _version = c.i16().map_err(|e| damaged(&e))?;
        let _buffer_size = c.i32().map_err(|e| damaged(&e))?;
        let _entry_size = c.i32().map_err(|e| damaged(&e))?;
        let entries = c.i32().map_err(|e| damaged(&e))?;
        let last = c.i32().map_err(|e| damaged(&e))?;

        // One Float_t per entry and nothing else: the data ends (`last`,
        // counted from the start of the key) 4 bytes per entry after the
        // key header.
        let data_len = b
            .entries
            .checked_mul(4)
            .ok_or_else(|| damaged("too many entries"))?;
        if i64::from(entries) != b.entries as i64
            || i64::from(last) != (key.key_len + data_len) as i64
            || key.obj_len < data_len
        {
            return Err(damaged(&format!(
                "{entries} entries ending at byte {last}, {} entries of 4 bytes expected",
                b.entries
            )));
        }
        let packed = &raw[key.key_len as usize..];
        let data = if packed.len() as u64 == key.obj_len {
            packed.to_vec()
        } else {
            decompress(packed, key.obj_len as usize).map_err(|e| damaged(&e))?
        };
        Ok(floats(&data[..data_len as usize]))
    }
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|b| f32::from_be_bytes(b.try_into().expect("4 bytes")))
        .collect()
}

/// `TNtuple` -> `TTree` -> its branches. Everything after the branches
/// (leaves, aliases, indices, friends) is not needed.
fn parse_tree(data: &[u8], key_len: u64) -> Result<Tree, String> {
    let mut c = Cursor::new(data);
    let mut classes = Classes {
        key_len,
        by_reference: HashMap::new(),
    };

    c.object_header("TNtuple")?;
    let (_, version) = c.object_header("TTree")?;
    if version != TTREE_VERSION {
        return Err(format!(
            "TTree class version {version} is not supported (only {TTREE_VERSION}, \
             which current ROOT 6 releases write)"
        ));
    }
    c.t_named("TNamed")?;
    c.skip_object("TAttLine")?;
    c.skip_object("TAttFill")?;
    c.skip_object("TAttMarker")?;
    let entries = c.i64()?;
    // fTotBytes, fZipBytes, fSavedBytes, fFlushedBytes, fWeight
    c.take(5 * 8)?;
    // fTimerInterval, fScanField, fUpdate, fDefaultEntryOffsetLen
    c.take(4 * 4)?;
    let n_cluster_ranges = c.count("the number of cluster ranges")?;
    // fMaxEntries, fMaxEntryLoop, fMaxVirtualSize, fAutoSave, fAutoFlush, fEstimate
    c.take(6 * 8)?;
    c.i64_array(n_cluster_ranges, "fClusterRangeEnd")?;
    c.i64_array(n_cluster_ranges, "fClusterSize")?;
    c.skip_object("TIOFeatures")?;

    let entries = u64::try_from(entries).map_err(|_| format!("{entries} entries"))?;
    let (_, n) = c.obj_array("the list of branches")?;
    let mut branches = Vec::new();
    for _ in 0..n {
        branches.push(parse_branch(&mut c, &mut classes, entries)?);
    }
    Ok(Tree { entries, branches })
}

fn parse_branch(
    c: &mut Cursor,
    classes: &mut Classes,
    tree_entries: u64,
) -> Result<Branch, String> {
    let object_end = c.byte_count("a branch")?;
    let class = classes.read(c)?;
    if class != "TBranch" {
        return Err(format!(
            "a branch of class {class} is not supported (only the plain TBranch of a TNtuple)"
        ));
    }
    let (_, version) = c.object_header("TBranch")?;
    if version != TBRANCH_VERSION {
        return Err(format!(
            "TBranch class version {version} is not supported (only {TBRANCH_VERSION}, \
             which current ROOT 6 releases write)"
        ));
    }
    let name = c.t_named("TNamed")?;
    let in_branch = |e: String| format!("column '{name}': {e}");
    c.skip_object("TAttFill").map_err(in_branch)?;
    let _compress = c.i32()?;
    let _basket_size = c.i32()?;
    let _entry_offset_len = c.i32()?;
    let write_basket = c.count("fWriteBasket").map_err(in_branch)?;
    let _entry_number = c.i64()?;
    c.skip_object("TIOFeatures").map_err(in_branch)?;
    let _offset = c.i32()?;
    let max_baskets = c.count("fMaxBaskets").map_err(in_branch)?;
    let _split_level = c.i32()?;
    let entries = c.i64()?;
    let _first_entry = c.i64()?;
    let _tot_bytes = c.i64()?;
    let _zip_bytes = c.i64()?;
    if u64::try_from(entries) != Ok(tree_entries) {
        return Err(in_branch(format!(
            "it has {entries} entries, the ntuple {tree_entries}"
        )));
    }

    let (end, n) = c.obj_array("its sub-branches").map_err(in_branch)?;
    if n != 0 {
        return Err(in_branch("it has sub-branches".into()));
    }
    c.finish(end, "the list of sub-branches")
        .map_err(in_branch)?;

    let (end, n) = c.obj_array("its leaves").map_err(in_branch)?;
    if n != 1 {
        return Err(in_branch(format!("it has {n} leaves instead of one")));
    }
    parse_leaf(c, classes).map_err(in_branch)?;
    c.finish(end, "the list of leaves").map_err(in_branch)?;

    // Baskets that were still in memory when the tree was written are
    // stored here, inside the tree; the others are null pointers.
    let (end, n) = c.obj_array("its baskets").map_err(in_branch)?;
    let mut embedded = Vec::new();
    for _ in 0..n {
        if c.buf.get(c.pos..c.pos + 4) == Some(&[0; 4]) {
            c.pos += 4;
            continue;
        }
        let basket_end = c.byte_count("an embedded basket").map_err(in_branch)?;
        let class = classes.read(c).map_err(in_branch)?;
        if class != "TBasket" {
            return Err(in_branch(format!("a {class} among its baskets")));
        }
        let values = parse_embedded_basket(c).map_err(in_branch)?;
        c.finish(basket_end, "an embedded basket")
            .map_err(in_branch)?;
        if !values.is_empty() {
            embedded.push(values);
        }
    }
    c.finish(end, "the list of baskets").map_err(in_branch)?;

    let basket_bytes = c
        .i32_array(max_baskets, "fBasketBytes")
        .map_err(in_branch)?;
    let basket_entry = c
        .i64_array(max_baskets, "fBasketEntry")
        .map_err(in_branch)?;
    let basket_seek = c.i64_array(max_baskets, "fBasketSeek").map_err(in_branch)?;
    let _file_name = c.string()?;
    c.finish(object_end, "the branch").map_err(in_branch)?;

    // The baskets in the file come first, in order, up to the one that was
    // being filled (`write_basket`); an offset of 0 means "not written".
    let on_disk = basket_seek
        .iter()
        .take(write_basket)
        .take_while(|seek| **seek != 0)
        .count();
    let damaged = || in_branch("its table of baskets is damaged".into());
    let mut baskets = Vec::with_capacity(on_disk + embedded.len());
    let mut next = 0u64;
    for (i, seek) in basket_seek.iter().enumerate().take(on_disk) {
        let first = *basket_entry.get(i).ok_or_else(damaged)?;
        // The entry after the last one of this basket: the start of the
        // next basket, or - where the table ends - the end of the ntuple.
        let end = match basket_entry.get(i + 1) {
            Some(e) => u64::try_from(*e).map_err(|_| damaged())?,
            None => tree_entries,
        };
        let n_bytes = *basket_bytes.get(i).ok_or_else(damaged)?;
        if u64::try_from(first) != Ok(next) || end < next || n_bytes <= 0 || end > tree_entries {
            return Err(damaged());
        }
        if end > next {
            baskets.push(Basket {
                first_entry: next,
                entries: end - next,
                source: Source::Disk {
                    seek: *seek as u64,
                    n_bytes: n_bytes as u64,
                },
            });
        }
        next = end;
    }
    for values in embedded {
        let entries = values.len() as u64;
        baskets.push(Basket {
            first_entry: next,
            entries,
            source: Source::Embedded(values),
        });
        next += entries;
    }
    // Every entry has to be in exactly one basket. An ntuple whose baskets
    // do not add up would otherwise be read with a silent gap.
    if next != tree_entries {
        return Err(in_branch(format!(
            "its baskets hold {next} entries, the ntuple has {tree_entries}"
        )));
    }
    Ok(Branch { name, baskets })
}

/// The leaf says what one entry is. Only one `Float_t` per entry is read.
fn parse_leaf(c: &mut Cursor, classes: &mut Classes) -> Result<(), String> {
    let object_end = c.byte_count("the leaf")?;
    let class = classes.read(c)?;
    if class != "TLeafF" {
        return Err(format!(
            "its values are a {class}; only Float_t (TLeafF), as in a TNtuple, is supported"
        ));
    }
    c.object_header("TLeafF")?;
    let (leaf_end, _) = c.object_header("TLeaf")?;
    c.t_named("TNamed")?;
    let len = c.i32()?;
    let len_type = c.i32()?;
    let _offset = c.i32()?;
    let _is_range = c.u8()?;
    let _is_unsigned = c.u8()?;
    let leaf_count = c.u32()?;
    c.finish(leaf_end, "the leaf")?;
    if len != 1 || len_type != 4 || leaf_count != 0 {
        return Err("it does not hold exactly one Float_t per entry".into());
    }
    let _minimum = c.take(4)?;
    let _maximum = c.take(4)?;
    c.finish(object_end, "the leaf")
}

/// A basket stored in the tree: its key header, the basket header, and the
/// buffer - which starts with a copy of the key header - uncompressed.
fn parse_embedded_basket(c: &mut Cursor) -> Result<Vec<f32>, String> {
    let key = Key::read(c)?;
    let _version = c.i16()?;
    let _buffer_size = c.i32()?;
    let _entry_size = c.i32()?;
    let entries = c.count("the number of entries of an embedded basket")?;
    let last = c.count("the length of an embedded basket")?;
    let flag = c.u8()?;
    if flag == 0 {
        // Header only: the buffer is not stored.
        return if entries == 0 {
            Ok(Vec::new())
        } else {
            Err("an embedded basket has entries but no data".into())
        };
    }
    // 2 and 12 are buffers without a table of entry offsets, which is all
    // that fixed-size entries need.
    if flag % 10 != 2 {
        return Err(format!(
            "an embedded basket with entry offsets (flag {flag}) is not supported"
        ));
    }
    let buffer = c.take(last)?;
    let key_len = key.key_len as usize;
    if entries.checked_mul(4).and_then(|n| n.checked_add(key_len)) != Some(last) {
        return Err(format!(
            "an embedded basket has {entries} entries in {last} bytes"
        ));
    }
    Ok(floats(&buffer[key_len..]))
}

/// Reads one column in pieces, keeping the basket it is in.
pub struct Column<'t> {
    branch: &'t Branch,
    /// Index of the basket in `values`, and its values.
    current: Option<(usize, Vec<f32>)>,
}

impl<'t> Column<'t> {
    pub fn new(branch: &'t Branch) -> Self {
        Column {
            branch,
            current: None,
        }
    }

    /// Fill `out` with the entries from `start` on.
    pub fn read<R: Read + Seek>(
        &mut self,
        file: &mut RootFile<R>,
        start: u64,
        out: &mut [f32],
    ) -> Result<(), String> {
        let baskets = &self.branch.baskets;
        let mut entry = start;
        let mut done = 0;
        while done < out.len() {
            let i = baskets.partition_point(|b| b.first_entry + b.entries <= entry);
            let b = baskets
                .get(i)
                .ok_or_else(|| format!("column '{}' has no entry {entry}", self.branch.name))?;
            if self.current.as_ref().map(|(k, _)| *k) != Some(i) {
                let values = match &b.source {
                    Source::Disk { seek, n_bytes } => {
                        file.basket(self.branch, b, *seek, *n_bytes)?
                    }
                    Source::Embedded(values) => values.clone(),
                };
                self.current = Some((i, values));
            }
            let values = &self.current.as_ref().expect("just set").1;
            let from = (entry - b.first_entry) as usize;
            let n = (values.len() - from).min(out.len() - done);
            out[done..done + n].copy_from_slice(&values[from..from + n]);
            done += n;
            entry += n as u64;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor as IoCursor;

    // The ROOT files of prad-rti-gen's tests, written by ROOT itself
    // (make-fixtures.C next to them): any ntuple serves to test the reader.
    const FLUSHED: &[u8] = include_bytes!("../../prad-rti-gen/tests/data/rsp-4x3x5.root");
    const EMBEDDED: &[u8] = include_bytes!("../../prad-rti-gen/tests/data/rsp-4x3x5-embedded.root");
    const COLUMNS: [&str; 6] = ["It", "X", "Y", "Z", "RSP", "dev"];

    /// Every column of the ntuple, or the first error.
    fn read_all(bytes: &[u8]) -> Result<Vec<Vec<f32>>, String> {
        let mut file = RootFile::new(IoCursor::new(bytes), bytes.len() as u64)?;
        let tree = file.tree("ntuple")?;
        let mut columns = Vec::new();
        for name in COLUMNS {
            let mut values = vec![0.0; tree.entries as usize];
            Column::new(tree.branch(name)?).read(&mut file, 0, &mut values)?;
            columns.push(values);
        }
        Ok(columns)
    }

    /// What make-fixtures.C fills in.
    fn expected() -> Vec<Vec<f32>> {
        let mut rows = vec![[2.0, 4.0, 3.0, 5.0, 0.2, -0.4]];
        for it in 0..3 {
            for x in 0..4 {
                for y in 0..3 {
                    for z in 0..5 {
                        let f = f64::from(100 * x + 10 * y + z) / 1000.0;
                        let rsp = [0.0, 2.0 + f, f - 0.2][it as usize];
                        rows.push([
                            f64::from(it),
                            x.into(),
                            y.into(),
                            z.into(),
                            rsp,
                            0.001 * f64::from(it),
                        ]);
                    }
                }
            }
        }
        (0..6)
            .map(|c| rows.iter().map(|r| r[c] as f32).collect())
            .collect()
    }

    #[test]
    fn reads_the_columns_of_an_ntuple_written_by_root() {
        let columns = read_all(FLUSHED).unwrap();
        assert_eq!(columns[0].len(), 181);
        assert_eq!(columns, expected());
    }

    #[test]
    fn the_fixture_has_several_baskets_and_some_are_compressed() {
        // Otherwise the test above would not cover what it is meant to.
        let mut file = RootFile::new(IoCursor::new(FLUSHED), FLUSHED.len() as u64).unwrap();
        let tree = file.tree("ntuple").unwrap();
        let mut compressed = 0;
        for branch in &tree.branches {
            assert!(branch.baskets.len() > 1, "{}", branch.name);
            for b in &branch.baskets {
                let Source::Disk { seek, n_bytes } = b.source else {
                    panic!("{}: a basket is not in the file", branch.name);
                };
                let raw = file.bytes_at(seek, n_bytes).unwrap();
                let key = Key::read(&mut Cursor::new(&raw)).unwrap();
                if key.n_bytes - key.key_len != key.obj_len {
                    compressed += 1;
                }
            }
        }
        assert!(compressed > 0);
    }

    #[test]
    fn reads_baskets_that_are_embedded_in_the_tree() {
        let mut file = RootFile::new(IoCursor::new(EMBEDDED), EMBEDDED.len() as u64).unwrap();
        let tree = file.tree("ntuple").unwrap();
        assert!(tree.branches.iter().all(|b| {
            b.baskets
                .iter()
                .all(|b| matches!(b.source, Source::Embedded(_)))
        }));
        assert_eq!(read_all(EMBEDDED).unwrap(), expected());
    }

    #[test]
    fn a_column_can_be_read_in_pieces_from_anywhere() {
        let mut file = RootFile::new(IoCursor::new(FLUSHED), FLUSHED.len() as u64).unwrap();
        let tree = file.tree("ntuple").unwrap();
        let all = &expected()[4];
        let mut column = Column::new(tree.branch("RSP").unwrap());
        for (start, n) in [(170, 11), (0, 1), (60, 100), (61, 3), (180, 1), (5, 0)] {
            let mut out = vec![0.0; n];
            column.read(&mut file, start, &mut out).unwrap();
            assert_eq!(out, all[start as usize..start as usize + n], "{start}+{n}");
        }
        let mut out = [0.0; 2];
        let err = column.read(&mut file, 180, &mut out).unwrap_err();
        assert!(err.contains("no entry 181"), "{err}");
    }

    #[test]
    fn a_missing_ntuple_or_column_is_named_with_what_is_there() {
        let mut file = RootFile::new(IoCursor::new(FLUSHED), FLUSHED.len() as u64).unwrap();
        let err = file.tree("tree").unwrap_err();
        assert!(err.contains("ntuple (TNtuple)"), "{err}");
        let tree = file.tree("ntuple").unwrap();
        let err = tree.branch("WEPL").unwrap_err();
        assert!(err.contains("It, X, Y, Z, RSP, dev"), "{err}");
    }

    #[test]
    fn a_file_that_is_not_root_is_refused() {
        for bytes in [&b""[..], b"roo", b"*** not a ROOT file, a text scan ***"] {
            let err = RootFile::new(IoCursor::new(bytes), bytes.len() as u64)
                .err()
                .unwrap();
            assert!(err.contains("not a ROOT file"), "{err}");
        }
    }

    #[test]
    fn a_truncated_file_is_an_error_and_never_a_panic() {
        for bytes in [FLUSHED, EMBEDDED] {
            for len in (0..bytes.len()).step_by(7) {
                assert!(read_all(&bytes[..len]).is_err(), "{len} bytes");
            }
        }
        let err = read_all(&FLUSHED[..FLUSHED.len() - 1]).unwrap_err();
        assert!(err.contains("incomplete"), "{err}");
    }

    #[test]
    fn a_damaged_file_never_panics_and_never_yields_other_values() {
        // Flip every byte in turn. Most damage is found (a length that does
        // not add up, a failed checksum); what is not found - a byte nobody
        // reads, such as a date or a title - must leave the values alone,
        // except in the uncompressed data itself, where a flipped byte is
        // simply another number.
        let expected = expected();
        for bytes in [FLUSHED, EMBEDDED] {
            let mut different = 0;
            for i in 0..bytes.len() {
                let mut damaged = bytes.to_vec();
                damaged[i] ^= 0xFF;
                if let Ok(columns) = read_all(&damaged) {
                    assert_eq!(columns.len(), 6);
                    assert!(columns.iter().all(|c| c.len() == 181), "byte {i}");
                    if columns != expected {
                        different += 1;
                    }
                }
            }
            // Six columns of 181 Float_t: at most that much raw data.
            assert!(different <= 6 * 181 * 4, "{different}");
        }
    }

    #[test]
    fn an_unsupported_compression_is_named() {
        // An LZ4 block header in front of anything.
        let mut block = b"L4\x01".to_vec();
        block.extend_from_slice(&[16, 0, 0, 100, 0, 0]);
        block.extend_from_slice(&[0; 16]);
        let err = decompress(&block, 100).unwrap_err();
        assert!(err.contains("LZ4") && err.contains("hadd -f101"), "{err}");
    }

    #[test]
    fn a_compressed_object_cannot_claim_an_absurd_size() {
        let err = decompress(&[0; 32], 1 << 29).unwrap_err();
        assert!(err.contains("cannot hold"), "{err}");
    }
}
