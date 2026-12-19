//! Recovery data ("Protect"): a separate `<archive>.rrec` file that can rebuild
//! damaged parts of any archive (or any file), similar in spirit to WinRAR's
//! recovery record or PAR2, but for every format.
//!
//! The archive is cut into equal blocks. Blocks are spread over "stripes"
//! round-robin (block `i` goes to stripe `i % S`), so a damaged run of bytes
//! touches many stripes a little instead of one stripe a lot. Each stripe of up
//! to `D` data blocks gets `P` Reed-Solomon parity blocks, and can rebuild up
//! to `P` damaged blocks. Every block and parity block has a hash, so damage is
//! found exactly.
//!
//! File layout (little endian):
//! ```text
//! header (128 bytes)  magic, version, block size, D, P, stripes, file size,
//!                     block count, file SHA-256, metadata SHA-256
//! block hashes        16 bytes per data block (truncated SHA-256)
//! parity hashes       16 bytes per parity block
//! parity blocks       stripe by stripe, P blocks each
//! ```

use super::model::*;
use reed_solomon_erasure::galois_8::ReedSolomon;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"RIDDLERR";
const VERSION: u32 = 1;
const HEADER_LEN: u64 = 128;
const HASH_LEN: usize = 16;
/// Data blocks per stripe. Data + parity must stay within 256 for GF(2^8).
const MAX_DATA: usize = 200;
/// Parity memory held at once while creating; larger records take several passes.
const PASS_BUDGET: u64 = 256 * 1024 * 1024;

pub fn record_path(archive: &Path) -> PathBuf {
    let mut s = archive.as_os_str().to_owned();
    s.push(".rrec");
    PathBuf::from(s)
}

#[derive(Debug, Clone, PartialEq)]
struct Header {
    block_size: usize,
    data: usize,
    parity: usize,
    stripes: u64,
    file_size: u64,
    blocks: u64,
    file_hash: [u8; 32],
    meta_hash: [u8; 32],
}

impl Header {
    fn to_bytes(&self) -> [u8; HEADER_LEN as usize] {
        let mut b = [0u8; HEADER_LEN as usize];
        b[0..8].copy_from_slice(MAGIC);
        b[8..12].copy_from_slice(&VERSION.to_le_bytes());
        b[12..16].copy_from_slice(&(self.block_size as u32).to_le_bytes());
        b[16..20].copy_from_slice(&(self.data as u32).to_le_bytes());
        b[20..24].copy_from_slice(&(self.parity as u32).to_le_bytes());
        b[24..32].copy_from_slice(&self.stripes.to_le_bytes());
        b[32..40].copy_from_slice(&self.file_size.to_le_bytes());
        b[40..48].copy_from_slice(&self.blocks.to_le_bytes());
        b[48..80].copy_from_slice(&self.file_hash);
        b[80..112].copy_from_slice(&self.meta_hash);
        b
    }

    fn from_bytes(b: &[u8]) -> EngineResult<Header> {
        let bad = || EngineError::Failed("The recovery file is damaged or not a Riddle RAR recovery file.".into());
        if b.len() < HEADER_LEN as usize || &b[0..8] != MAGIC {
            return Err(bad());
        }
        let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        if u32_at(8) != VERSION {
            return Err(EngineError::Unsupported("This recovery file was made by a newer Riddle RAR.".into()));
        }
        let h = Header {
            block_size: u32_at(12) as usize,
            data: u32_at(16) as usize,
            parity: u32_at(20) as usize,
            stripes: u64_at(24),
            file_size: u64_at(32),
            blocks: u64_at(40),
            file_hash: b[48..80].try_into().unwrap(),
            meta_hash: b[80..112].try_into().unwrap(),
        };
        if h.block_size == 0 || h.data == 0 || h.parity == 0 || h.data + h.parity > 256 || h.stripes == 0 {
            return Err(bad());
        }
        Ok(h)
    }

    fn parity_blocks(&self) -> u64 {
        self.stripes * self.parity as u64
    }

    fn parity_offset(&self) -> u64 {
        HEADER_LEN + (self.blocks + self.parity_blocks()) * HASH_LEN as u64
    }
}

fn short_hash(data: &[u8]) -> [u8; HASH_LEN] {
    let full = Sha256::digest(data);
    full[..HASH_LEN].try_into().unwrap()
}

/// Reads block `i` of `f`, zero-padded; returns false when it lies past the end.
fn read_block(f: &mut File, i: u64, bs: usize, buf: &mut [u8]) -> std::io::Result<bool> {
    buf.fill(0);
    f.seek(SeekFrom::Start(i * bs as u64))?;
    let mut got = 0;
    while got < bs {
        let n = f.read(&mut buf[got..])?;
        if n == 0 {
            break;
        }
        got += n;
    }
    Ok(got > 0)
}

fn choose_layout(file_size: u64, percent: u32) -> (usize, usize, usize, u64, u64) {
    // About 2000 blocks gives fine-grained repair without huge hash tables.
    let target = (file_size / 2000).max(1);
    let block_size = target.next_power_of_two().clamp(512, 4 * 1024 * 1024) as usize;
    let blocks = file_size.div_ceil(block_size as u64).max(1);
    let data = (blocks as usize).min(MAX_DATA);
    let parity = ((data as u64 * percent as u64).div_ceil(100) as usize).clamp(1, 256 - data);
    let stripes = blocks.div_ceil(data as u64);
    (block_size, data, parity, stripes, blocks)
}

/// After an archive changes (files added, deleted or renamed) its recovery
/// file no longer matches. Rebuilds it with the same amount of recovery data,
/// so a later repair can never bring back the old contents. Does nothing when
/// the archive has no recovery file.
pub fn refresh(archive: &Path, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    let path = record_path(archive);
    let Ok(mut file) = File::open(&path) else {
        return Ok(());
    };
    let mut hb = vec![0u8; HEADER_LEN as usize];
    let percent = match file.read_exact(&mut hb).ok().and_then(|_| Header::from_bytes(&hb).ok()) {
        Some(h) => ((h.parity * 100).div_ceil(h.data.max(1)) as u32).clamp(1, 25),
        None => 5,
    };
    drop(file);
    std::fs::remove_file(&path)?;
    create(archive, percent, cancel, on_progress).map(|_| ())
}

/// Removes a recovery file left over from an older archive with the same name.
pub fn discard(archive: &Path) {
    let _ = std::fs::remove_file(record_path(archive));
}

/// Creates `<archive>.rrec` holding about `percent`% of the archive's size as
/// repair data. Returns the recovery file path.
pub fn create(archive: &Path, percent: u32, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<PathBuf> {
    let percent = percent.clamp(1, 25);
    let file_size = std::fs::metadata(archive)?.len();
    if file_size == 0 {
        return Err(EngineError::Failed("The archive is empty.".into()));
    }
    let (bs, d, p, stripes, blocks) = choose_layout(file_size, percent);
    let rs = ReedSolomon::new(d, p).map_err(|e| EngineError::Failed(format!("{e:?}")))?;

    // Pass 0: hash every block and the whole file.
    let mut block_hashes: Vec<u8> = Vec::with_capacity(blocks as usize * HASH_LEN);
    let mut file_hasher = Sha256::new();
    {
        let mut r = BufReader::with_capacity(1 << 20, File::open(archive)?);
        let mut buf = vec![0u8; bs];
        for i in 0..blocks {
            cancel.check()?;
            buf.fill(0);
            let mut got = 0;
            while got < bs {
                let n = r.read(&mut buf[got..])?;
                if n == 0 {
                    break;
                }
                got += n;
            }
            file_hasher.update(&buf[..got]);
            block_hashes.extend_from_slice(&short_hash(&buf));
            if i % 64 == 0 {
                on_progress(Progress { percent: i as f32 / blocks as f32 * 20.0, current: None, bytes: None });
            }
        }
    }
    let file_hash: [u8; 32] = file_hasher.finalize().into();

    // Parity passes, a batch of stripes at a time to bound memory.
    let per_stripe = (p * bs) as u64;
    let batch = (PASS_BUDGET / per_stripe).max(1).min(stripes);
    let out_path = record_path(archive);
    let tmp_path = out_path.with_extension("rrec.partial");
    let header_stub = Header { block_size: bs, data: d, parity: p, stripes, file_size, blocks, file_hash, meta_hash: [0; 32] };
    let result = (|| -> EngineResult<()> {
        let mut out = BufWriter::new(File::create(&tmp_path)?);
        out.write_all(&header_stub.to_bytes())?;
        out.write_all(&block_hashes)?;
        out.write_all(&vec![0u8; (stripes * p as u64) as usize * HASH_LEN])?;
        let mut out = out.into_inner().map_err(|e| e.into_error())?;
        let parity_base = header_stub.parity_offset();
        let mut parity_hashes = vec![0u8; (stripes * p as u64) as usize * HASH_LEN];
        let mut src = File::open(archive)?;
        let mut buf = vec![0u8; bs];
        let mut s0 = 0u64;
        while s0 < stripes {
            let s1 = (s0 + batch).min(stripes);
            let n = (s1 - s0) as usize;
            let mut parity: Vec<Vec<u8>> = vec![vec![0u8; bs]; n * p];
            // Blocks of these stripes, in file order: each stripe sees its data
            // blocks in increasing index order, as the encoder requires.
            for i in 0..blocks {
                let s = i % stripes;
                if s < s0 || s >= s1 {
                    continue;
                }
                cancel.check()?;
                read_block(&mut src, i, bs, &mut buf)?;
                let k = (s - s0) as usize;
                let idx = (i / stripes) as usize;
                rs.encode_single_sep(idx, &buf, &mut parity[k * p..(k + 1) * p])
                    .map_err(|e| EngineError::Failed(format!("{e:?}")))?;
                if i % 64 == 0 {
                    let done = s0 as f32 / stripes as f32 + (i as f32 / blocks as f32) * (n as f32 / stripes as f32);
                    on_progress(Progress { percent: 20.0 + done * 80.0, current: None, bytes: None });
                }
            }
            out.seek(SeekFrom::Start(parity_base + s0 * per_stripe))?;
            for (j, block) in parity.iter().enumerate() {
                out.write_all(block)?;
                let g = s0 as usize * p + j;
                parity_hashes[g * HASH_LEN..(g + 1) * HASH_LEN].copy_from_slice(&short_hash(block));
            }
            s0 = s1;
        }
        let mut meta = Sha256::new();
        meta.update(&block_hashes);
        meta.update(&parity_hashes);
        let header = Header { meta_hash: meta.finalize().into(), ..header_stub.clone() };
        out.seek(SeekFrom::Start(0))?;
        out.write_all(&header.to_bytes())?;
        out.seek(SeekFrom::Start(HEADER_LEN + blocks * HASH_LEN as u64))?;
        out.write_all(&parity_hashes)?;
        out.sync_all()?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            std::fs::rename(&tmp_path, &out_path)?;
            on_progress(Progress { percent: 100.0, current: None, bytes: None });
            Ok(out_path)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_path);
            Err(e)
        }
    }
}

struct Record {
    header: Header,
    block_hashes: Vec<u8>,
    parity_hashes: Vec<u8>,
    file: File,
}

fn open_record(archive: &Path) -> EngineResult<Record> {
    let path = record_path(archive);
    let mut file = File::open(&path).map_err(|_| {
        EngineError::Failed(format!(
            "No recovery data found. Riddle RAR looks for {} next to the archive.",
            path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
        ))
    })?;
    let mut hb = vec![0u8; HEADER_LEN as usize];
    file.read_exact(&mut hb)?;
    let header = Header::from_bytes(&hb)?;
    let mut block_hashes = vec![0u8; header.blocks as usize * HASH_LEN];
    file.read_exact(&mut block_hashes)?;
    let mut parity_hashes = vec![0u8; header.parity_blocks() as usize * HASH_LEN];
    file.read_exact(&mut parity_hashes)?;
    let mut meta = Sha256::new();
    meta.update(&block_hashes);
    meta.update(&parity_hashes);
    let got: [u8; 32] = meta.finalize().into();
    if got != header.meta_hash {
        return Err(EngineError::Failed("The recovery file's index is damaged, so it can't be used.".into()));
    }
    Ok(Record { header, block_hashes, parity_hashes, file })
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Health {
    pub has_record: bool,
    pub damaged_blocks: u64,
    pub total_blocks: u64,
    pub repairable: bool,
    pub size_changed: bool,
}

fn find_damage(archive: &Path, rec: &Record, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<(Vec<u64>, bool)> {
    let h = &rec.header;
    let mut f = File::open(archive)?;
    let actual = f.metadata()?.len();
    let mut bad = Vec::new();
    let mut buf = vec![0u8; h.block_size];
    for i in 0..h.blocks {
        cancel.check()?;
        let start = i * h.block_size as u64;
        let end = (start + h.block_size as u64).min(h.file_size);
        // Bytes past the original size are ignored; only the original span counts.
        let present = read_block(&mut f, i, h.block_size, &mut buf)?;
        if end > start {
            buf[(end - start) as usize..].fill(0);
        }
        let expected = &rec.block_hashes[i as usize * HASH_LEN..(i as usize + 1) * HASH_LEN];
        if !present || short_hash(&buf) != expected {
            bad.push(i);
        }
        if i % 64 == 0 {
            on_progress(Progress { percent: i as f32 / h.blocks as f32 * 50.0, current: None, bytes: None });
        }
    }
    Ok((bad, actual != h.file_size))
}

fn repairable(h: &Header, bad: &[u64], parity_ok: impl Fn(u64, usize) -> bool) -> bool {
    use std::collections::HashMap;
    let mut per_stripe: HashMap<u64, usize> = HashMap::new();
    for &i in bad {
        *per_stripe.entry(i % h.stripes).or_default() += 1;
    }
    per_stripe
        .iter()
        .all(|(&s, &n)| (0..h.parity).filter(|&j| parity_ok(s, j)).count() >= n)
}

/// Checks the archive against its recovery data without changing anything.
pub fn check(archive: &Path, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<Health> {
    if !record_path(archive).exists() {
        return Ok(Health { has_record: false, damaged_blocks: 0, total_blocks: 0, repairable: false, size_changed: false });
    }
    let mut rec = open_record(archive)?;
    let (bad, size_changed) = find_damage(archive, &rec, cancel, on_progress)?;
    let h = rec.header.clone();
    let mut parity_good = std::collections::HashSet::new();
    if !bad.is_empty() {
        let stripes: std::collections::BTreeSet<u64> = bad.iter().map(|i| i % h.stripes).collect();
        let mut buf = vec![0u8; h.block_size];
        for s in stripes {
            for j in 0..h.parity {
                let g = s * h.parity as u64 + j as u64;
                rec.file.seek(SeekFrom::Start(h.parity_offset() + g * h.block_size as u64))?;
                if rec.file.read_exact(&mut buf).is_ok()
                    && short_hash(&buf) == rec.parity_hashes[g as usize * HASH_LEN..(g as usize + 1) * HASH_LEN]
                {
                    parity_good.insert(g);
                }
            }
        }
    }
    let ok = repairable(&h, &bad, |s, j| parity_good.contains(&(s * h.parity as u64 + j as u64)));
    on_progress(Progress { percent: 100.0, current: None, bytes: None });
    Ok(Health { has_record: true, damaged_blocks: bad.len() as u64, total_blocks: h.blocks, repairable: ok, size_changed })
}

/// Rebuilds damaged blocks and writes a repaired copy next to the archive,
/// named `<name> (repaired).<ext>`. The original is left untouched.
pub fn repair(archive: &Path, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<PathBuf> {
    let mut rec = open_record(archive)?;
    let h = rec.header.clone();
    let rs = ReedSolomon::new(h.data, h.parity).map_err(|e| EngineError::Failed(format!("{e:?}")))?;
    let (bad, size_changed) = find_damage(archive, &rec, cancel, on_progress)?;
    if bad.is_empty() && !size_changed {
        return Err(EngineError::Failed("No damage found. The archive matches its recovery data.".into()));
    }
    let out_path = repaired_path(archive);
    let tmp = out_path.with_extension("partial");
    let result = (|| -> EngineResult<()> {
        std::fs::copy(archive, &tmp)?;
        let mut out = OpenOptions::new().write(true).read(true).open(&tmp)?;
        out.set_len(h.file_size)?;
        let mut src = File::open(archive)?;
        let stripes: std::collections::BTreeSet<u64> = bad.iter().map(|i| i % h.stripes).collect();
        let total = stripes.len().max(1);
        for (k, s) in stripes.into_iter().enumerate() {
            cancel.check()?;
            let mut shards: Vec<Option<Vec<u8>>> = Vec::with_capacity(h.data + h.parity);
            let mut wanted = Vec::new();
            for idx in 0..h.data as u64 {
                let i = idx * h.stripes + s;
                if i >= h.blocks {
                    shards.push(Some(vec![0u8; h.block_size])); // padding block
                } else if bad.binary_search(&i).is_ok() {
                    shards.push(None);
                    wanted.push((idx as usize, i));
                } else {
                    let mut b = vec![0u8; h.block_size];
                    read_block(&mut src, i, h.block_size, &mut b)?;
                    let end = ((i + 1) * h.block_size as u64).min(h.file_size);
                    let valid = (end - i * h.block_size as u64) as usize;
                    b[valid..].fill(0);
                    shards.push(Some(b));
                }
            }
            for j in 0..h.parity {
                let g = s * h.parity as u64 + j as u64;
                let mut b = vec![0u8; h.block_size];
                rec.file.seek(SeekFrom::Start(h.parity_offset() + g * h.block_size as u64))?;
                let good = rec.file.read_exact(&mut b).is_ok()
                    && short_hash(&b) == rec.parity_hashes[g as usize * HASH_LEN..(g as usize + 1) * HASH_LEN];
                shards.push(if good { Some(b) } else { None });
            }
            rs.reconstruct_data(&mut shards).map_err(|_| {
                EngineError::Failed("The archive is too damaged to repair with this recovery data.".into())
            })?;
            for (idx, i) in wanted {
                let block = shards[idx].as_ref().expect("reconstructed");
                let start = i * h.block_size as u64;
                let len = ((start + h.block_size as u64).min(h.file_size) - start) as usize;
                out.seek(SeekFrom::Start(start))?;
                out.write_all(&block[..len])?;
            }
            on_progress(Progress { percent: 50.0 + (k + 1) as f32 / total as f32 * 45.0, current: None, bytes: None });
        }
        out.sync_all()?;
        drop(out);
        // Final proof: the repaired file must match the original byte for byte.
        let mut hasher = Sha256::new();
        std::io::copy(&mut File::open(&tmp)?, &mut hasher)?;
        let got: [u8; 32] = hasher.finalize().into();
        if got != h.file_hash {
            return Err(EngineError::Failed("Repair finished but the result doesn't match the original. Nothing was saved.".into()));
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            std::fs::rename(&tmp, &out_path)?;
            on_progress(Progress { percent: 100.0, current: None, bytes: None });
            Ok(out_path)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

pub fn repaired_path(archive: &Path) -> PathBuf {
    let parent = archive.parent().unwrap_or(Path::new(""));
    let name = archive.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let stem = super::archive_stem(archive);
    let ext = name.strip_prefix(&stem).unwrap_or("");
    let mut p = parent.join(format!("{stem} (repaired){ext}"));
    let mut n = 2;
    while p.exists() {
        p = parent.join(format!("{stem} (repaired {n}){ext}"));
        n += 1;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(dir: &Path, size: usize) -> PathBuf {
        let p = dir.join("data.7z");
        let mut x: u32 = 12345;
        let bytes: Vec<u8> = (0..size)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn header_round_trip() {
        let h = Header { block_size: 4096, data: 200, parity: 10, stripes: 3, file_size: 99, blocks: 7, file_hash: [1; 32], meta_hash: [2; 32] };
        assert_eq!(Header::from_bytes(&h.to_bytes()).unwrap(), h);
    }

    #[test]
    fn repairs_burst_damage_and_scattered_damage() {
        let dir = tempfile::tempdir().unwrap();
        let arc = make(dir.path(), 3_000_000);
        let c = CancelToken::default();
        let rec = create(&arc, 5, &c, &mut |_| {}).unwrap();
        let rec_size = std::fs::metadata(&rec).unwrap().len();
        assert!(rec_size < 3_000_000 / 10, "record too big: {rec_size}");
        assert!(check(&arc, &c, &mut |_| {}).unwrap().damaged_blocks == 0);

        let original = std::fs::read(&arc).unwrap();
        let mut broken = original.clone();
        for b in &mut broken[1_000_000..1_060_000] {
            *b = 0xAA; // a 60 KB run of garbage
        }
        broken[5] ^= 0xFF;
        broken[2_999_000] ^= 0x01;
        std::fs::write(&arc, &broken).unwrap();

        let health = check(&arc, &c, &mut |_| {}).unwrap();
        assert!(health.damaged_blocks > 0 && health.repairable, "{health:?}");
        let fixed = repair(&arc, &c, &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(&fixed).unwrap(), original);
        assert!(fixed.file_name().unwrap().to_string_lossy().contains("(repaired)"));
    }

    #[test]
    fn refresh_follows_a_changed_archive() {
        let dir = tempfile::tempdir().unwrap();
        let arc = make(dir.path(), 800_000);
        let c = CancelToken::default();
        // No record: nothing happens.
        refresh(&arc, &c, &mut |_| {}).unwrap();
        assert!(!record_path(&arc).exists());

        create(&arc, 10, &c, &mut |_| {}).unwrap();
        let before = std::fs::metadata(record_path(&arc)).unwrap().len();
        // The archive changes (as after add, delete or rename) and grows.
        let mut bytes = std::fs::read(&arc).unwrap();
        bytes.extend_from_slice(&[7u8; 50_000]);
        bytes[10] ^= 0xFF;
        std::fs::write(&arc, &bytes).unwrap();
        assert!(check(&arc, &c, &mut |_| {}).unwrap().damaged_blocks > 0);

        refresh(&arc, &c, &mut |_| {}).unwrap();
        let health = check(&arc, &c, &mut |_| {}).unwrap();
        assert_eq!((health.damaged_blocks, health.size_changed), (0, false));
        // Same amount of recovery data (10%), so about the same size.
        let after = std::fs::metadata(record_path(&arc)).unwrap().len();
        assert!(after > before * 9 / 10 && after < before * 13 / 10, "{before} -> {after}");
    }

    #[test]
    fn repairs_truncated_file() {
        let dir = tempfile::tempdir().unwrap();
        let arc = make(dir.path(), 500_000);
        let c = CancelToken::default();
        create(&arc, 10, &c, &mut |_| {}).unwrap();
        let original = std::fs::read(&arc).unwrap();
        std::fs::write(&arc, &original[..original.len() - 20_000]).unwrap();
        let fixed = repair(&arc, &c, &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(&fixed).unwrap(), original);
    }

    #[test]
    fn refuses_when_damage_exceeds_parity() {
        let dir = tempfile::tempdir().unwrap();
        let arc = make(dir.path(), 400_000);
        let c = CancelToken::default();
        create(&arc, 1, &c, &mut |_| {}).unwrap();
        let mut broken = std::fs::read(&arc).unwrap();
        for b in &mut broken[0..200_000] {
            *b = 0;
        }
        std::fs::write(&arc, &broken).unwrap();
        assert!(!check(&arc, &c, &mut |_| {}).unwrap().repairable);
        assert!(repair(&arc, &c, &mut |_| {}).is_err());
        assert!(!repaired_path(&arc).exists());
    }

    #[test]
    fn tiny_files_work() {
        let dir = tempfile::tempdir().unwrap();
        let arc = make(dir.path(), 700);
        let c = CancelToken::default();
        create(&arc, 5, &c, &mut |_| {}).unwrap();
        let original = std::fs::read(&arc).unwrap();
        let mut broken = original.clone();
        broken[100] ^= 1;
        std::fs::write(&arc, &broken).unwrap();
        let fixed = repair(&arc, &c, &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(&fixed).unwrap(), original);
    }
}
