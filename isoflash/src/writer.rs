//! Streams an image onto a block device, then reads it back to verify.
//!
//! Supported inputs: raw `.iso`/`.img`, and compressed `.gz`, `.xz` and `.zst`.
//! An optional expected SHA-256 of the downloaded file is checked before anything is written.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use sha2::{Digest, Sha256};

/// Block size used for copying and verification.
pub const BLOCK_SIZE: usize = 4 * 1024 * 1024;
/// Minimum gap between progress messages, so the UI is not flooded.
const PROGRESS_STEP: u64 = 1024 * 1024;
/// Files smaller than this are almost certainly not disk images.
const MIN_IMAGE_SIZE: u64 = 1024 * 1024;

/// Messages sent from the writer thread to the interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Checking { done: u64, total: u64 },
    Writing { done: u64, total: u64 },
    Verifying { done: u64, total: u64 },
    Finished,
    Cancelled,
    Failed(String),
}

/// Result of a single streaming pass.
#[derive(Debug, PartialEq, Eq)]
pub enum Pass {
    Completed { bytes: u64, sha256: String },
    Cancelled,
}

/// Outcome of a whole write.
#[derive(Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    Written,
    Cancelled,
}

/// How the image file is stored on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    None,
    Gzip,
    Xz,
    Zstd,
}

impl Compression {
    pub fn label(self) -> &'static str {
        match self {
            Compression::None => "Disk image",
            Compression::Gzip => "Compressed (gzip)",
            Compression::Xz => "Compressed (xz)",
            Compression::Zstd => "Compressed (zstd)",
        }
    }
}

/// Basic facts about the chosen image file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageInfo {
    pub file_size: u64,
    pub compression: Compression,
}

/// Checks the file and works out how it is compressed.
pub fn inspect_image(path: &Path) -> Result<ImageInfo, String> {
    let meta = fs::metadata(path).map_err(|_| "That file does not exist.".to_string())?;
    if !meta.is_file() {
        return Err("Choose an image file, not a folder.".into());
    }
    if meta.len() < MIN_IMAGE_SIZE {
        return Err("That file is too small to be a disk image.".into());
    }
    Ok(ImageInfo {
        file_size: meta.len(),
        compression: detect_compression(path),
    })
}

/// Chooses the decoder from the file extension.
pub fn detect_compression(path: &Path) -> Compression {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "gz" | "gzip" => Compression::Gzip,
        "xz" => Compression::Xz,
        "zst" | "zstd" => Compression::Zstd,
        _ => Compression::None,
    }
}

/// Accepts an expected checksum typed by the user. Empty input means "no checksum".
pub fn normalize_sha256(input: &str) -> Result<Option<String>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() == 64 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(Some(trimmed.to_ascii_lowercase()))
    } else {
        Err("A SHA-256 checksum is 64 letters and digits (0-9, a-f).".into())
    }
}

/// Looks for a checksum published next to the image (`<image>.sha256`, `<image>.sha256sum`
/// or a `SHA256SUMS` file in the same folder). Returns the checksum if one is found.
pub fn find_sidecar_checksum(image: &Path) -> Option<String> {
    let name = image.file_name()?.to_string_lossy().into_owned();
    let dir = image.parent()?;
    let candidates: [PathBuf; 3] = [
        dir.join(format!("{name}.sha256")),
        dir.join(format!("{name}.sha256sum")),
        dir.join("SHA256SUMS"),
    ];
    candidates.iter().find_map(|path| {
        let text = fs::read_to_string(path).ok()?;
        parse_checksum_file(&text, &name)
    })
}

/// Parses `sha256sum` style text: either a bare checksum, or lines of `<hash>  <file>`.
/// When several lines are present, the one naming `file_name` is used.
pub fn parse_checksum_file(text: &str, file_name: &str) -> Option<String> {
    let mut bare = None;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        if normalize_sha256(hash).ok()?.is_none() {
            continue;
        }
        let named = parts.next().map(|f| f.trim_start_matches('*'));
        match named {
            Some(f) if f == file_name => return Some(hash.to_ascii_lowercase()),
            Some(_) => {}
            None => bare = bare.or(Some(hash.to_ascii_lowercase())),
        }
    }
    bare
}

/// Counts how many bytes have been pulled from the underlying file.
struct Counting<R> {
    inner: R,
    count: Arc<AtomicU64>,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.count.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// Opens the image as a stream of raw disk bytes, decompressing if needed.
fn open_source(path: &Path, compression: Compression, count: Arc<AtomicU64>) -> Result<Box<dyn Read + Send>, String> {
    let file = File::open(path).map_err(|e| format!("Could not open the image: {e}"))?;
    let counted = Counting { inner: BufReader::with_capacity(BLOCK_SIZE, file), count };
    let reader: Box<dyn Read + Send> = match compression {
        Compression::None => Box::new(counted),
        Compression::Gzip => Box::new(flate2::read::MultiGzDecoder::new(counted)),
        Compression::Xz => Box::new(xz2::read::XzDecoder::new(counted)),
        Compression::Zstd => Box::new(
            zstd::stream::read::Decoder::new(counted).map_err(|e| format!("Could not read the zstd image: {e}"))?,
        ),
    };
    Ok(reader)
}

/// Copies `src` into `dst` in blocks, hashing the data as it goes.
pub fn copy_and_hash<R, W>(
    src: &mut R,
    dst: &mut W,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64),
) -> io::Result<Pass>
where
    R: Read,
    W: Write,
{
    let mut buf = vec![0u8; BLOCK_SIZE];
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Pass::Cancelled);
        }
        let n = match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
        dst.write_all(&buf[..n])?;
        done += n as u64;
        on_progress(done);
    }
    Ok(Pass::Completed {
        bytes: done,
        sha256: to_hex(&hasher.finalize()),
    })
}

/// Hashes the file as downloaded (before decompression), reporting `Checking` progress.
fn check_download(
    image: &Path,
    expected: &str,
    file_size: u64,
    cancel: &AtomicBool,
    tx: &Sender<Event>,
) -> Result<WriteOutcome, String> {
    let mut file = File::open(image).map_err(|e| format!("Could not open the image: {e}"))?;
    let mut last_sent = 0u64;
    let pass = copy_and_hash(&mut file, &mut io::sink(), cancel, |done| {
        if done - last_sent >= PROGRESS_STEP * 8 || done == file_size {
            last_sent = done;
            let _ = tx.send(Event::Checking { done, total: file_size });
        }
    })
    .map_err(|e| format!("Could not read the image: {e}"))?;
    match pass {
        Pass::Cancelled => Ok(WriteOutcome::Cancelled),
        Pass::Completed { sha256, .. } if sha256 == expected => Ok(WriteOutcome::Written),
        Pass::Completed { .. } => Err(
            "The checksum does not match. The download is damaged or is not the file the publisher released. Download it again.".into(),
        ),
    }
}

/// Writes `image` to `device` and verifies the result.
///
/// If `expected_sha256` is given, the downloaded file is checked first and nothing is written
/// on a mismatch. `mountpoints` are unmounted before writing (best effort).
pub fn write_image(
    image: &Path,
    device: &Path,
    mountpoints: &[String],
    expected_sha256: Option<&str>,
    cancel: &AtomicBool,
    tx: &Sender<Event>,
) -> Result<WriteOutcome, String> {
    let info = inspect_image(image)?;

    if let Some(expected) = expected_sha256 {
        if let WriteOutcome::Cancelled = check_download(image, expected, info.file_size, cancel, tx)? {
            return Ok(WriteOutcome::Cancelled);
        }
    }

    for mp in mountpoints {
        // Best effort: if the mount is busy the write below reports the real problem.
        let _ = Command::new("umount").arg(mp).stderr(Stdio::null()).status();
    }

    let mut target = OpenOptions::new()
        .read(true)
        .write(true)
        .open(device)
        .map_err(|e| open_error(device, e))?;

    let count = Arc::new(AtomicU64::new(0));
    let mut source = open_source(image, info.compression, Arc::clone(&count))?;

    // Progress is reported against the file on disk, so compressed images show true progress.
    let mut last_sent = 0u64;
    let pass = copy_and_hash(&mut source, &mut target, cancel, |_| {
        let read = count.load(Ordering::Relaxed).min(info.file_size);
        if read - last_sent >= PROGRESS_STEP || read == info.file_size {
            last_sent = read;
            let _ = tx.send(Event::Writing { done: read, total: info.file_size });
        }
    })
    .map_err(|e| format!("Writing to {} failed: {e}", device.display()))?;

    let (bytes, source_hash) = match pass {
        Pass::Cancelled => return Ok(WriteOutcome::Cancelled),
        Pass::Completed { bytes, sha256 } => (bytes, sha256),
    };
    if bytes == 0 {
        return Err("The image is empty.".into());
    }

    target
        .sync_all()
        .map_err(|e| format!("Could not flush data to {}: {e}", device.display()))?;
    flush_buffers(device);

    target
        .seek(SeekFrom::Start(0))
        .map_err(|e| format!("Could not rewind {}: {e}", device.display()))?;
    let mut limited = (&mut target).take(bytes);
    let mut last_sent = 0u64;
    let check = copy_and_hash(&mut limited, &mut io::sink(), cancel, |done| {
        if done - last_sent >= PROGRESS_STEP || done == bytes {
            last_sent = done;
            let _ = tx.send(Event::Verifying { done, total: bytes });
        }
    })
    .map_err(|e| format!("Reading back {} failed: {e}", device.display()))?;

    let (read_back, device_hash) = match check {
        Pass::Cancelled => return Ok(WriteOutcome::Cancelled),
        Pass::Completed { bytes, sha256 } => (bytes, sha256),
    };
    drop(target);
    if read_back != bytes || device_hash != source_hash {
        return Err(
            "Verification failed: the drive does not match the image. Try a different drive.".into(),
        );
    }

    // Eject so the drive can be unplugged safely. Best effort.
    let _ = Command::new("eject").arg(device).stderr(Stdio::null()).status();
    Ok(WriteOutcome::Written)
}

/// Checks that a drive already holds the image, without writing anything.
///
/// The image is decoded and hashed, then the same number of bytes are read from the drive
/// and hashed. The drive is opened read-only, so nothing on it can change.
pub fn verify_image(
    image: &Path,
    device: &Path,
    cancel: &AtomicBool,
    tx: &Sender<Event>,
) -> Result<WriteOutcome, String> {
    let info = inspect_image(image)?;

    let count = Arc::new(AtomicU64::new(0));
    let mut source = open_source(image, info.compression, Arc::clone(&count))?;
    let mut last_sent = 0u64;
    let pass = copy_and_hash(&mut source, &mut io::sink(), cancel, |_| {
        let read = count.load(Ordering::Relaxed).min(info.file_size);
        if read - last_sent >= PROGRESS_STEP || read == info.file_size {
            last_sent = read;
            let _ = tx.send(Event::Checking { done: read, total: info.file_size });
        }
    })
    .map_err(|e| format!("Reading the image failed: {e}"))?;
    let (bytes, expected) = match pass {
        Pass::Cancelled => return Ok(WriteOutcome::Cancelled),
        Pass::Completed { bytes, sha256 } => (bytes, sha256),
    };

    let mut drive = File::open(device).map_err(|e| open_error(device, e))?;
    let mut limited = (&mut drive).take(bytes);
    let mut last_sent = 0u64;
    let check = copy_and_hash(&mut limited, &mut io::sink(), cancel, |done| {
        if done - last_sent >= PROGRESS_STEP || done == bytes {
            last_sent = done;
            let _ = tx.send(Event::Verifying { done, total: bytes });
        }
    })
    .map_err(|e| format!("Reading {} failed: {e}", device.display()))?;

    match check {
        Pass::Cancelled => Ok(WriteOutcome::Cancelled),
        Pass::Completed { bytes: read_back, sha256 } => {
            if read_back == bytes && sha256 == expected {
                Ok(WriteOutcome::Written)
            } else {
                Err("The drive does not match the image. Write the image to this drive again.".into())
            }
        }
    }
}

/// Runs `write_image` and sends the closing event. Intended to be the thread body.
pub fn run_job(
    image: &Path,
    device: &Path,
    mountpoints: &[String],
    expected_sha256: Option<String>,
    cancel: &AtomicBool,
    tx: Sender<Event>,
) {
    let event = match write_image(image, device, mountpoints, expected_sha256.as_deref(), cancel, &tx) {
        Ok(WriteOutcome::Written) => Event::Finished,
        Ok(WriteOutcome::Cancelled) => Event::Cancelled,
        Err(message) => Event::Failed(message),
    };
    let _ = tx.send(event);
}

fn open_error(device: &Path, e: io::Error) -> String {
    if e.kind() == io::ErrorKind::PermissionDenied {
        format!(
            "Permission denied opening {}. Start isoflash with administrator rights (for example: sudo isoflash).",
            device.display()
        )
    } else {
        format!("Could not open {}: {e}", device.display())
    }
}

/// Drops the kernel's cached copy of the device so verification reads the real media.
fn flush_buffers(device: &Path) {
    let _ = Command::new("blockdev")
        .arg("--flushbufs")
        .arg(device)
        .stderr(Stdio::null())
        .status();
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("isoflash-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_data() -> Vec<u8> {
        (0..3 * 1024 * 1024 + 17).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn hashes_known_input() {
        let cancel = AtomicBool::new(false);
        let mut src = io::Cursor::new(b"abc".to_vec());
        let mut dst = Vec::new();
        let pass = copy_and_hash(&mut src, &mut dst, &cancel, |_| {}).unwrap();
        assert_eq!(dst, b"abc");
        assert_eq!(pass, Pass::Completed { bytes: 3, sha256: ABC_SHA256.into() });
    }

    #[test]
    fn cancel_stops_copy() {
        let cancel = AtomicBool::new(true);
        let mut src = io::Cursor::new(vec![1u8; 10]);
        let mut dst = Vec::new();
        assert_eq!(copy_and_hash(&mut src, &mut dst, &cancel, |_| {}).unwrap(), Pass::Cancelled);
        assert!(dst.is_empty());
    }

    #[test]
    fn writes_and_verifies_raw_image() {
        let dir = scratch("raw");
        let image = dir.join("test.iso");
        let device = dir.join("fake-device");
        let data = sample_data();
        fs::write(&image, &data).unwrap();
        fs::write(&device, vec![0u8; data.len() + 4096]).unwrap();

        let (tx, rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let outcome = write_image(&image, &device, &[], None, &cancel, &tx).unwrap();
        assert_eq!(outcome, WriteOutcome::Written);
        assert_eq!(&fs::read(&device).unwrap()[..data.len()], &data[..]);
        assert!(rx.try_iter().any(|e| matches!(e, Event::Verifying { .. })));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writes_compressed_images_in_every_format() {
        // Random bytes do not compress, so the compressed files stay above the minimum size.
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let data: Vec<u8> = (0..3 * 1024 * 1024)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect();
        let dir = scratch("compressed");

        let gz = dir.join("disk.img.gz");
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&data).unwrap();
        fs::write(&gz, enc.finish().unwrap()).unwrap();

        let xz = dir.join("disk.img.xz");
        let mut enc = xz2::write::XzEncoder::new(Vec::new(), 1);
        enc.write_all(&data).unwrap();
        fs::write(&xz, enc.finish().unwrap()).unwrap();

        let zst = dir.join("disk.img.zst");
        fs::write(&zst, zstd::encode_all(&data[..], 1).unwrap()).unwrap();

        for image in [&gz, &xz, &zst] {
            assert!(fs::metadata(image).unwrap().len() >= MIN_IMAGE_SIZE, "{image:?} too small to test");
            let device = dir.join(format!("dev-{}", image.extension().unwrap().to_string_lossy()));
            fs::write(&device, vec![0u8; data.len() + 4096]).unwrap();
            let (tx, _rx) = mpsc::channel();
            let cancel = AtomicBool::new(false);
            let outcome = write_image(image, &device, &[], None, &cancel, &tx).unwrap();
            assert_eq!(outcome, WriteOutcome::Written, "{image:?}");
            assert_eq!(&fs::read(&device).unwrap()[..data.len()], &data[..], "{image:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn verify_detects_a_damaged_drive() {
        let dir = scratch("verify");
        let image = dir.join("test.iso");
        let device = dir.join("fake-device");
        let data = sample_data();
        fs::write(&image, &data).unwrap();
        fs::write(&device, vec![0u8; data.len()]).unwrap();
        let (tx, _rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        write_image(&image, &device, &[], None, &cancel, &tx).unwrap();

        assert_eq!(verify_image(&image, &device, &cancel, &tx).unwrap(), WriteOutcome::Written);

        let mut bytes = fs::read(&device).unwrap();
        bytes[1000] ^= 0xFF;
        fs::write(&device, &bytes).unwrap();
        assert!(verify_image(&image, &device, &cancel, &tx).unwrap_err().contains("does not match"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn detects_compression_from_extension() {
        assert_eq!(detect_compression(Path::new("a.ISO")), Compression::None);
        assert_eq!(detect_compression(Path::new("a.iso.gz")), Compression::Gzip);
        assert_eq!(detect_compression(Path::new("a.img.xz")), Compression::Xz);
        assert_eq!(detect_compression(Path::new("a.img.zst")), Compression::Zstd);
    }

    #[test]
    fn checksum_mismatch_writes_nothing() {
        let dir = scratch("checksum");
        let image = dir.join("test.iso");
        let device = dir.join("fake-device");
        let data = sample_data();
        fs::write(&image, &data).unwrap();
        fs::write(&device, vec![7u8; data.len()]).unwrap();

        let (tx, _rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let err = write_image(&image, &device, &[], Some(ABC_SHA256), &cancel, &tx).unwrap_err();
        assert!(err.contains("checksum does not match"));
        assert!(fs::read(&device).unwrap().iter().all(|&b| b == 7), "device must be untouched");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn checksum_match_allows_write() {
        let dir = scratch("checksum-ok");
        let image = dir.join("test.iso");
        let device = dir.join("fake-device");
        let data = sample_data();
        fs::write(&image, &data).unwrap();
        fs::write(&device, vec![0u8; data.len()]).unwrap();
        let expected = to_hex(&Sha256::digest(&data));

        let (tx, _rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let outcome = write_image(&image, &device, &[], Some(&expected), &cancel, &tx).unwrap();
        assert_eq!(outcome, WriteOutcome::Written);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parses_checksum_files_and_inputs() {
        let hash = ABC_SHA256;
        assert_eq!(normalize_sha256(&format!("  {}\n", hash.to_uppercase())).unwrap().as_deref(), Some(hash));
        assert_eq!(normalize_sha256("").unwrap(), None);
        assert!(normalize_sha256("not-a-hash").is_err());

        assert_eq!(parse_checksum_file(hash, "x.iso").as_deref(), Some(hash));
        let multi = format!("{}  other.iso\n{hash} *x.iso\n", "0".repeat(64));
        assert_eq!(parse_checksum_file(&multi, "x.iso").as_deref(), Some(hash));
        assert_eq!(parse_checksum_file(&multi, "missing.iso"), None);
    }

    #[test]
    fn rejects_tiny_and_missing_images() {
        assert!(inspect_image(Path::new("/definitely/not/here.iso")).is_err());
        let dir = scratch("small");
        let small = dir.join("small.iso");
        fs::write(&small, b"tiny").unwrap();
        assert!(inspect_image(&small).unwrap_err().contains("too small"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
