# isoflash

Write a Linux `.iso` image to a USB drive, with a clean four-step graphical interface.
Written in Rust with [egui](https://github.com/emilk/egui) (no GTK or other system UI libraries).

![Choose an image](screenshots/01-choose-image.png)
![Choose a drive](screenshots/02-choose-drive.png)
![Confirm](screenshots/03-confirm.png)
![Writing](screenshots/04-writing.png)
![Done](screenshots/05-done.png)
![Failed](screenshots/06-failed.png)

## Flow

1. **Image**: choose a `.iso` or `.img` file, or a compressed `.gz`, `.xz` or `.zst` file. Optionally paste the expected SHA-256; a `<image>.sha256` or `SHA256SUMS` file next to the image fills it in automatically.
2. **Drive**: pick a removable USB drive. The system disk is never listed. Drives over 128 GB are hidden until you tick the box.
3. **Confirm**: review the summary and type the drive name (for example `sdb`) to confirm.
4. **Write**: the download is checked against the expected SHA-256 (if given) before anything is written. The image is then streamed to the drive and read back to verify it.

## Interface

- **Light and dark themes**: switch with the button in the header, or start with `--dark`.
- **Live drive list**: the drive step rescans every 2 seconds, so a stick appears as soon as it is plugged in.
- **Drag and drop**: drop an image onto the window from any step before writing starts.
- **Clickable steps**: click a finished step in the tracker to go back to it.
- **Write progress**: a stage tracker (checksum, write, verify), a progress ring, live speed, time left, and a throughput chart.
- **Finished screen**: a summary of the image, drive, time taken and checks, or the full error with a Copy error button.

### Keyboard

| Key | Action |
|---|---|
| Enter | Continue to the next step (never starts a write) |
| Esc | Go back one step |
| Ctrl+O | Browse for an image |

Erasing a drive always needs the drive name typed and the red button pressed.

## Safety

- Only USB/removable disks are offered. Any disk that hosts `/`, `/boot`, `/home`, `/usr`, `/var` or swap is refused.
- The drive must be at least as large as the image.
- Erasing requires typing the drive name.
- With an expected checksum, a damaged or substituted download is rejected before the drive is touched.
- Partitions are unmounted before writing, and the drive is ejected at the end.

## Build and run

```sh
cargo run --release                 # needs administrator rights to write to a drive
sudo ./target/release/isoflash      # typical use
```

Linux only. On Debian/Ubuntu the runtime may need `libxkbcommon-x11-0 libegl1 libgl1`.

## Demo mode and screenshots

`--demo` uses sample drives so the interface can be explored without hardware:

```sh
cargo run -- --demo --screen writing --progress 0.62
```

`scripts/screenshots.sh` regenerates every PNG in `screenshots/` on a virtual X display (needs `Xvfb` and ImageMagick's `import`).

## Design notes

- Design: `../docs/superpowers/specs/2026-12-21-isoflash-design.md`
- Competitive analysis: `../docs/research/usb-writer-competitive-analysis.md`
- Visual language is Material-style (Google Blue, red, yellow, green accents, Roboto). The app carries no Google logo or trademarks.
- Roboto is bundled from `assets/` under the Apache License 2.0 (`assets/ROBOTO-LICENSE.txt`).

## Tests

```sh
cargo test
```

Unit tests cover lsblk parsing, the system-disk filter, size checks, hashing, cancellation and a write-and-verify round trip against a regular file.
