//! Streams an ISO image onto a block device, then reads it back to verify.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use sha2::{Digest, Sha256};

/// Block size used for copying and verification.
pub const BLOCK_SIZE: usize = 4 * 1024 * 1024;
/// Minimum gap between progress messages, so the UI is not flooded.
const PROGRESS_STEP: u64 = 1024 * 1024;
/// Images smaller than this are almost certainly not disk images.
const MIN_IMAGE_SIZE: u64 = 1024 * 1024;

/// Messages sent from the writer thread to the interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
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

/// Outcome of a whole write (before verification has been reported).
#[derive(Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    Written,
    Cancelled,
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

/// Writes `image` to `device` and verifies the result.
///
/// `mountpoints` are unmounted first (best effort). Progress and phase changes are
/// reported on `tx`. The caller turns the return value into a final event.
pub fn write_image(
    image: &Path,
    device: &Path,
    mountpoints: &[String],
    cancel: &AtomicBool,
    tx: &Sender<Event>,
) -> Result<WriteOutcome, String> {
    let image_len = validate_image(image)?;

    for mp in mountpoints {
        // Best effort: if the mount is busy the write below reports the real problem.
        let _ = Command::new("umount").arg(mp).stderr(Stdio::null()).status();
    }

    let mut source = File::open(image).map_err(|e| format!("Could not open the image: {e}"))?;
    let mut target = OpenOptions::new()
        .read(true)
        .write(true)
        .open(device)
        .map_err(|e| open_error(device, e))?;

    let mut last_sent = 0u64;
    let pass = copy_and_hash(&mut source, &mut target, cancel, |done| {
        if done - last_sent >= PROGRESS_STEP || done == image_len {
            last_sent = done;
            let _ = tx.send(Event::Writing {
                done,
                total: image_len,
            });
        }
    })
    .map_err(|e| format!("Writing to {} failed: {e}", device.display()))?;

    let (bytes, source_hash) = match pass {
        Pass::Cancelled => return Ok(WriteOutcome::Cancelled),
        Pass::Completed { bytes, sha256 } => (bytes, sha256),
    };
    if bytes != image_len {
        return Err("The image changed while it was being written.".into());
    }

    target
        .sync_all()
        .map_err(|e| format!("Could not flush data to {}: {e}", device.display()))?;
    flush_buffers(device);

    let _ = tx.send(Event::Verifying {
        done: 0,
        total: image_len,
    });
    target
        .seek(SeekFrom::Start(0))
        .map_err(|e| format!("Could not rewind {}: {e}", device.display()))?;
    let mut limited = (&mut target).take(image_len);
    let mut last_sent = 0u64;
    let check = copy_and_hash(&mut limited, &mut io::sink(), cancel, |done| {
        if done - last_sent >= PROGRESS_STEP || done == image_len {
            last_sent = done;
            let _ = tx.send(Event::Verifying {
                done,
                total: image_len,
            });
        }
    })
    .map_err(|e| format!("Reading back {} failed: {e}", device.display()))?;

    let (read_back, device_hash) = match check {
        Pass::Cancelled => return Ok(WriteOutcome::Cancelled),
        Pass::Completed { bytes, sha256 } => (bytes, sha256),
    };
    drop(target);
    if read_back != image_len || device_hash != source_hash {
        return Err(
            "Verification failed: the drive does not match the image. Try a different drive."
                .into(),
        );
    }

    // Eject so the drive can be unplugged safely. Best effort.
    let _ = Command::new("eject").arg(device).stderr(Stdio::null()).status();
    Ok(WriteOutcome::Written)
}

/// Checks that the path is a plausible disk image and returns its size.
pub fn validate_image(path: &Path) -> Result<u64, String> {
    let meta = fs::metadata(path).map_err(|_| "That file does not exist.".to_string())?;
    if !meta.is_file() {
        return Err("Choose an image file, not a folder.".into());
    }
    if meta.len() < MIN_IMAGE_SIZE {
        return Err("That file is too small to be a disk image.".into());
    }
    Ok(meta.len())
}

/// Runs `write_image` and sends the closing event. Intended to be the thread body.
pub fn run_job(image: &Path, device: &Path, mountpoints: &[String], cancel: &AtomicBool, tx: Sender<Event>) {
    let event = match write_image(image, device, mountpoints, cancel, &tx) {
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
    let _ = Command::new("blockdev").arg("--flushbufs").arg(device).stderr(Stdio::null()).status();
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn hashes_known_input() {
        let cancel = AtomicBool::new(false);
        let mut src = io::Cursor::new(b"abc".to_vec());
        let mut dst = Vec::new();
        let pass = copy_and_hash(&mut src, &mut dst, &cancel, |_| {}).unwrap();
        assert_eq!(dst, b"abc");
        assert_eq!(
            pass,
            Pass::Completed {
                bytes: 3,
                sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into()
            }
        );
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
    fn writes_and_verifies_against_a_file_standing_in_for_a_drive() {
        let dir = std::env::temp_dir().join(format!("isoflash-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let image = dir.join("test.iso");
        let device = dir.join("fake-device");
        let data: Vec<u8> = (0..3 * 1024 * 1024 + 17).map(|i| (i % 251) as u8).collect();
        fs::write(&image, &data).unwrap();
        fs::write(&device, vec![0u8; data.len() + 4096]).unwrap();

        let (tx, rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let outcome = write_image(&image, &device, &[], &cancel, &tx).unwrap();
        assert_eq!(outcome, WriteOutcome::Written);

        let written = fs::read(&device).unwrap();
        assert_eq!(&written[..data.len()], &data[..]);
        assert!(rx.try_iter().any(|e| matches!(e, Event::Verifying { .. })));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_tiny_and_missing_images() {
        assert!(validate_image(Path::new("/definitely/not/here.iso")).is_err());
        let dir = std::env::temp_dir().join(format!("isoflash-small-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.iso");
        fs::write(&small, b"tiny").unwrap();
        assert!(validate_image(&small).unwrap_err().contains("too small"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
