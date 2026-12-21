//! Discovery of USB drives and the safety rules that decide whether a drive may be written.

use std::process::Command;

use serde_json::Value;

/// A block device as reported by `lsblk`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    /// Kernel name, e.g. `sdb`.
    pub name: String,
    /// Device node, e.g. `/dev/sdb`.
    pub path: String,
    pub vendor: String,
    pub model: String,
    /// Size in bytes.
    pub size: u64,
    /// Transport reported by the kernel, e.g. `usb`, `sata`, `nvme`.
    pub transport: String,
    pub removable: bool,
    pub hotplug: bool,
    pub read_only: bool,
    /// Every current mount point on the disk, including its partitions.
    pub mountpoints: Vec<String>,
}

/// Drives larger than this are hidden by default (a safety guard against picking a big disk by mistake).
pub const LARGE_DRIVE_BYTES: u64 = 128_000_000_000;

/// Mount points that mean "this disk holds the running system".
const SYSTEM_PREFIXES: &[&str] = &["/boot", "/efi", "/usr", "/var", "/etc", "/home", "/opt", "/root"];

/// Returns true when a mount point belongs to the running operating system.
pub fn is_system_mount(mountpoint: &str) -> bool {
    mountpoint == "/"
        || mountpoint == "[SWAP]"
        || SYSTEM_PREFIXES
            .iter()
            .any(|p| mountpoint == *p || mountpoint.starts_with(&format!("{p}/")))
}

impl Drive {
    /// True if the drive hosts the running system and must never be written.
    pub fn is_system(&self) -> bool {
        self.mountpoints.iter().any(|m| is_system_mount(m))
    }

    /// True if the kernel reports the drive as USB or removable media.
    pub fn is_removable_media(&self) -> bool {
        self.transport == "usb" || self.removable || self.hotplug
    }

    /// Human-friendly name such as "SanDisk Ultra" or a fallback to the device name.
    pub fn display_name(&self) -> String {
        let joined = format!("{} {}", self.vendor.trim(), self.model.trim());
        let joined = joined.trim();
        if joined.is_empty() {
            format!("Drive {}", self.name)
        } else {
            joined.to_string()
        }
    }
}

/// Keeps only drives that the user may pick as an install target by default.
pub fn candidates(all: Vec<Drive>) -> Vec<Drive> {
    all.into_iter()
        .filter(|d| d.size > 0 && !d.read_only && d.is_removable_media() && !d.is_system())
        .collect()
}

/// Final safety check run right before a write starts.
pub fn check_target(drive: &Drive, image_size: u64) -> Result<(), String> {
    if drive.is_system() {
        return Err(format!(
            "{} holds the running system and cannot be used.",
            drive.path
        ));
    }
    if drive.read_only {
        return Err(format!("{} is read-only.", drive.path));
    }
    if drive.size < image_size {
        return Err(format!(
            "{} is {} but the image needs {}.",
            drive.path,
            human_size(drive.size),
            human_size(image_size)
        ));
    }
    Ok(())
}

/// Parses the JSON printed by `lsblk --json --bytes -o NAME,PATH,TYPE,SIZE,RM,HOTPLUG,RO,MODEL,VENDOR,TRAN,MOUNTPOINTS`.
pub fn parse_lsblk(json: &str) -> Result<Vec<Drive>, String> {
    let value: Value =
        serde_json::from_str(json).map_err(|e| format!("Could not read the device list: {e}"))?;
    let devices = value
        .get("blockdevices")
        .and_then(Value::as_array)
        .ok_or_else(|| "The device list had no block devices.".to_string())?;

    let mut drives = Vec::new();
    for dev in devices {
        if str_field(dev, "type") != "disk" {
            continue;
        }
        let mut mountpoints = mounts_of(dev);
        if let Some(children) = dev.get("children").and_then(Value::as_array) {
            for child in children {
                mountpoints.extend(mounts_of(child));
            }
        }
        let name = str_field(dev, "name");
        let path = match str_field(dev, "path") {
            p if p.is_empty() => format!("/dev/{name}"),
            p => p,
        };
        drives.push(Drive {
            name,
            path,
            vendor: str_field(dev, "vendor"),
            model: str_field(dev, "model"),
            size: u64_field(dev, "size"),
            transport: str_field(dev, "tran"),
            removable: bool_field(dev, "rm"),
            hotplug: bool_field(dev, "hotplug"),
            read_only: bool_field(dev, "ro"),
            mountpoints,
        });
    }
    Ok(drives)
}

/// Asks the system for block devices and returns the drives the user may pick.
pub fn list_candidates() -> Result<Vec<Drive>, String> {
    let output = Command::new("lsblk")
        .args([
            "--json",
            "--bytes",
            "-o",
            "NAME,PATH,TYPE,SIZE,RM,HOTPLUG,RO,MODEL,VENDOR,TRAN,MOUNTPOINTS",
        ])
        .output()
        .map_err(|e| format!("Could not run lsblk: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(candidates(parse_lsblk(&text)?))
}

/// Sample drives used by `--demo` so the interface can be shown without hardware.
pub fn demo_drives() -> Vec<Drive> {
    vec![
        Drive {
            name: "sdd".into(),
            path: "/dev/sdd".into(),
            vendor: "Samsung".into(),
            model: "Portable SSD T7".into(),
            size: 1_000_204_886_016,
            transport: "usb".into(),
            removable: false,
            hotplug: true,
            read_only: false,
            mountpoints: vec![],
        },
        Drive {
            name: "sdb".into(),
            path: "/dev/sdb".into(),
            vendor: "SanDisk".into(),
            model: "Ultra USB 3.0".into(),
            size: 31_914_983_424,
            transport: "usb".into(),
            removable: true,
            hotplug: true,
            read_only: false,
            mountpoints: vec![],
        },
        Drive {
            name: "sdc".into(),
            path: "/dev/sdc".into(),
            vendor: "Kingston".into(),
            model: "DataTraveler 3.0".into(),
            size: 15_502_147_584,
            transport: "usb".into(),
            removable: true,
            hotplug: true,
            read_only: false,
            mountpoints: vec![],
        },
    ]
}

/// Formats a byte count the way drive manufacturers do (decimal units).
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if unit == 3 && value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn str_field(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn u64_field(v: &Value, key: &str) -> u64 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn bool_field(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "1" || s.eq_ignore_ascii_case("true"),
        Some(Value::Number(n)) => n.as_u64() == Some(1),
        _ => false,
    }
}

fn mounts_of(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(list) = v.get("mountpoints").and_then(Value::as_array) {
        out.extend(list.iter().filter_map(Value::as_str).map(str::to_string));
    }
    if let Some(single) = v.get("mountpoint").and_then(Value::as_str) {
        out.push(single.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "blockdevices": [
        {"name":"nvme0n1","path":"/dev/nvme0n1","type":"disk","size":512110190592,"rm":false,"hotplug":false,"ro":false,"model":"SSD","vendor":null,"tran":"nvme",
         "mountpoints":[null],
         "children":[
            {"name":"nvme0n1p2","path":"/dev/nvme0n1p2","type":"part","size":511000000000,"mountpoints":["/"]}
         ]},
        {"name":"sdb","path":"/dev/sdb","type":"disk","size":31914983424,"rm":"1","hotplug":"1","ro":"0","model":"Ultra USB 3.0 ","vendor":"SanDisk ","tran":"usb",
         "mountpoints":[null],
         "children":[{"name":"sdb1","path":"/dev/sdb1","type":"part","size":31900000000,"mountpoints":["/media/user/USB"]}]},
        {"name":"sdc","path":"/dev/sdc","type":"disk","size":16000000000,"rm":false,"hotplug":false,"ro":false,"tran":"sata","mountpoints":[null]},
        {"name":"sr0","path":"/dev/sr0","type":"rom","size":0,"rm":true,"ro":true,"tran":"sata"},
        {"name":"sdd","path":"/dev/sdd","type":"disk","size":8000000000,"rm":false,"hotplug":true,"ro":false,"tran":"usb","mountpoints":[null],
         "children":[{"name":"sdd1","path":"/dev/sdd1","type":"part","size":7000000000,"mountpoints":["/boot/efi"]}]}
      ]
    }"#;

    #[test]
    fn parses_disks_and_skips_other_types() {
        let drives = parse_lsblk(SAMPLE).unwrap();
        let names: Vec<_> = drives.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["nvme0n1", "sdb", "sdc", "sdd"]);
    }

    #[test]
    fn accepts_string_and_boolean_flags() {
        let drives = parse_lsblk(SAMPLE).unwrap();
        let sdb = drives.iter().find(|d| d.name == "sdb").unwrap();
        assert!(sdb.removable && sdb.hotplug && !sdb.read_only);
        assert_eq!(sdb.size, 31_914_983_424);
        assert_eq!(sdb.display_name(), "SanDisk Ultra USB 3.0");
    }

    #[test]
    fn candidates_exclude_system_disks_and_internal_drives() {
        let drives = candidates(parse_lsblk(SAMPLE).unwrap());
        let names: Vec<_> = drives.iter().map(|d| d.name.as_str()).collect();
        // nvme0n1 holds "/", sdd holds /boot/efi, sdc is internal SATA.
        assert_eq!(names, ["sdb"]);
    }

    #[test]
    fn system_mount_detection() {
        assert!(is_system_mount("/"));
        assert!(is_system_mount("/boot/efi"));
        assert!(is_system_mount("[SWAP]"));
        assert!(!is_system_mount("/media/user/USB"));
        assert!(!is_system_mount("/bootstrap-data"));
    }

    #[test]
    fn check_target_rejects_small_and_system_drives() {
        let drives = parse_lsblk(SAMPLE).unwrap();
        let sdb = drives.iter().find(|d| d.name == "sdb").unwrap();
        assert!(check_target(sdb, 6_000_000_000).is_ok());
        assert!(check_target(sdb, 40_000_000_000).is_err());
        let root = drives.iter().find(|d| d.name == "nvme0n1").unwrap();
        assert!(check_target(root, 1).unwrap_err().contains("running system"));
    }

    #[test]
    fn human_size_uses_decimal_units() {
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1_000_000_000), "1.0 GB");
        assert_eq!(human_size(31_914_983_424), "31.9 GB");
        assert_eq!(human_size(5_800_000_000), "5.8 GB");
    }
}
