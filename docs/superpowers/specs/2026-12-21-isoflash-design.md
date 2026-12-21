# isoflash: ISO-to-USB writer for Linux (design)

## Intent
Let a Linux user pick a `.iso` image and a USB drive and write the image to it safely,
with a clear, friendly, Material-styled graphical flow. Written in Rust.

## Goals
- Four-step guided flow: choose image -> choose drive -> confirm -> write & verify.
- Only removable drives are offered by default; the system disk can never be chosen.
- Live progress (bytes, speed, ETA) and cancel.
- Post-write verification (read back and compare SHA-256 of the written range).
- Looks like a modern Google-style app: Material 3 palette, rounded cards, pill buttons,
  Google-blue primary, four-color accent, stepper, snackbar-style status.
- Screenshots of every screen, produced reproducibly on a headless display.

## Non-goals
- Creating bootable media from non-ISO sources (Windows installer folders, etc.).
- Persistence partitions, partitioning UI, formatting.
- Using a Google logo or Google trademarks. "Styled like" means visual language only.
- Windows / macOS support.

## Anti-goals
- Silently writing to the wrong disk. Any path that could do this is a failure.
- Requiring GTK or other system libraries to build.

## Constraints
- Writing to a block device needs root. The app is run with `pkexec`/`sudo`; it does not
  bundle privilege escalation. When not root, the write step explains how to relaunch.
- Must build with a stock Rust toolchain and crates.io only.

## Approaches considered
1. **egui/eframe (chosen).** Pure Rust, immediate mode, custom theming is easy, runs on
   OpenGL via Mesa so screenshots work under Xvfb. Trade-off: not native-looking widgets,
   which suits a "styled" look.
2. GTK4 via gtk-rs. Native look, but needs system GTK dev packages and is harder to
   screenshot headlessly and to style to Material.
3. iced. Elm-style, nice theming, but heavier build and less mature for this use.

## Parts
- `devices.rs`: parse `lsblk --json --bytes`, keep disks that are removable or hotplug (USB),
  exclude any disk that backs `/`, `/boot`, swap, or is currently mounted as system storage,
  and expose size, model, vendor and mount points.
- `writer.rs`: streaming writer generic over `Read`/`Write`. Unmounts the target's partitions
  first, writes in 4 MiB blocks with `O_DIRECT`-free buffered IO, `fsync`s, reports progress
  over a channel, supports cancel, then verifies by hashing the image and reading back the
  same number of bytes from the device.
- `theme.rs`: Material 3 colours, spacing, rounded frame helpers, typography sizes.
- `app.rs`: state machine for the four steps, UI rendering, background worker thread.
- `main.rs`: CLI flags: `--demo` (fake drives, used for screenshots), `--screenshot-step N`.

## Safety rules (enforced in code and tested)
- Candidate drives must be type `disk`, not read-only, and not hosting a system mount.
- The image file must exist, be a regular file, and be at least 1 MiB.
- The drive must be at least as large as the image.
- Writing requires typing the drive name (e.g. `sdb`) in the confirm step.

## Left to the builder (my calls)
- Font: egui default sans; no Google Sans (not freely licensed).
- Screenshots: ImageMagick `import` on an Xvfb display, driven by `scripts/screenshots.sh`.
- Verification is on by default.
