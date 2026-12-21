# isoflash

Write a Linux `.iso` image to a USB drive, with a Windows 11-style graphical interface.
Written in Rust with [egui](https://github.com/emilk/egui) (no GTK or other system UI libraries).

![Ready](screenshots/02-ready.png)
![Confirm](screenshots/03-confirm.png)
![Writing](screenshots/04-writing.png)
![Verifying](screenshots/05-verify.png)
![Done](screenshots/06-done.png)
![Failed](screenshots/07-failed.png)
![Light theme](screenshots/08-light-ready.png)
![Light theme, writing](screenshots/09-light-writing.png)
![Select target](screenshots/10-targets.png)
![Settings](screenshots/11-settings.png)
![Keyboard shortcuts](screenshots/12-shortcuts.png)

## Flow

Three steps across the window: **Image**, **Drive** (picked in a "Select target" dialog) and **Flash**. The connector lines light up as each step is completed.

1. **Image**: choose a `.iso` or `.img` file, or a compressed `.gz`, `.xz` or `.zst` file. Optionally paste the expected SHA-256; a `<image>.sha256` or `SHA256SUMS` file next to the image fills it in automatically. Recently used images are remembered (up to five).
2. **Drive**: pick a removable USB drive. The system disk is never listed. Drives over 128 GB are hidden until you tick "Show large drives".
3. **Flash**: review the summary, then press **Flash!** and type the drive name (for example `sdb`) to confirm. The download is checked against the expected SHA-256 (if given) before anything is written, then the image is streamed to the drive and read back to verify it.

**Verify drive only** reads the drive back and compares it with the image, without writing anything. Use it to check a stick you already flashed.

## Interface

- **Windows 11 styling**: Fluent-style palette, 8 px card corners, animated hover and press states, and a borderless title bar with minimise, maximise and close buttons.
- **Settings and help**: the gear icon opens Settings, in sections: Appearance (theme), Drives (show drives over 128 GB), Recent images (clear the list), Privileges, and About. Choices are saved to `~/.config/isoflash/settings.txt`. The ? icon lists the keyboard shortcuts.
- **Footer**: shows whether isoflash can write to drives and the version. Dark is the default; start in light mode with `--light`.
- **Live drive list**: the drive card rescans every 2 seconds, so a stick appears as soon as it is plugged in.
- **Drag and drop**: drop an image onto the window from any step before writing starts.
- **Flashing pill**: an orange progress pill shows the percentage, with speed and time left under it, and stage chips (Checksum, Write, Verify).
- **Toasts**: short messages slide in and fade out.
- **Finished screen**: a summary of time taken, checksum and read-back status. On failure, the full error can be copied.
- **Admin chip**: the title bar shows whether isoflash has the rights to write, or a reminder to run with `sudo`.

### Keyboard

| Key | Action |
|---|---|
| Enter | Continue to the next step (never starts a write) |
| Esc | Cancel the confirmation, or go back one step |
| Ctrl+O | Browse for an image |

Erasing a drive always needs the drive name typed and the red button pressed.

## Safety

- Only USB/removable disks are offered. Any disk that hosts `/`, `/boot`, `/efi`, `/home`, `/usr`, `/var`, `/etc`, `/opt`, `/root` or swap is refused.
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

Available `--screen` values: `ready`, `targets`, `settings`, `help`, `confirm`, `writing`, `verify`, `done`, `failed`. Add `--light` for the light theme.

`scripts/screenshots.sh` regenerates every PNG in `screenshots/` on a virtual X display (needs `Xvfb` and ImageMagick's `import`). A full run takes about two minutes.

## Design notes

- Design: `../docs/superpowers/specs/2026-12-21-isoflash-design.md`
- Competitive analysis: `../docs/research/usb-writer-competitive-analysis.md`
- Visual language follows Windows 11 Fluent conventions. The app uses no Microsoft or Google logos or trademarks.
- Roboto is bundled from `assets/` under the Apache License 2.0 (`assets/ROBOTO-LICENSE.txt`). Segoe UI is proprietary, so it is not used.

## Tests

```sh
cargo test
```

17 unit tests cover lsblk parsing, the system-disk filter, size checks, hashing, cancellation, write-and-verify round trips for raw and compressed (gz, xz, zst) images, checksum mismatch handling, verify-only detection of damage, and recent-image history.

## Limits

- Not yet tested on real USB hardware or a real desktop session; the screenshots come from a virtual display.
- Window edge resizing depends on the window manager because decorations are drawn by the app.
- Dark/light follows the manual toggle, not the system setting.
