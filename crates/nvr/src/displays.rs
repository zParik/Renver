//! The displays of this computer, as the kernel lists them: which are lit, and
//! what their makers call them. Reading them needs no rights.

use std::fs;
use std::path::Path;

use nvr_core::overlay::panel::Display;

/// The lit displays, the largest first: that is the one which is recorded
/// while the config names none.
pub fn list() -> Vec<Display> {
    list_in(Path::new("/sys/class/drm"))
}

fn list_in(folder: &Path) -> Vec<Display> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<(u64, Display)> = entries
        .flatten()
        .filter_map(|entry| {
            let (folder, name) = (entry.path(), entry.file_name());
            // `card2-HDMI-A-1`, where the rest is the name of the connector.
            let name = name.to_str()?.strip_prefix("card")?.split_once('-')?.1.to_string();
            let read = |file: &str| fs::read_to_string(folder.join(file)).ok();
            if read("status")?.trim() != "connected" || read("enabled")?.trim() != "enabled" {
                return None;
            }
            let area = read("modes")?.lines().next().and_then(area).unwrap_or(0);
            let built_in = ["eDP", "LVDS", "DSI"].iter().any(|kind| name.starts_with(kind));
            let label = if built_in { Some("Built-in screen".to_string()) } else { maker_name(&fs::read(folder.join("edid")).unwrap_or_default()) };
            Some((area, Display { label: label.unwrap_or_else(|| name.clone()), name }))
        })
        .collect();
    found.sort_by(|(one, a), (other, b)| other.cmp(one).then_with(|| a.name.cmp(&b.name)));
    let mut displays: Vec<Display> = found.into_iter().map(|(_, display)| display).collect();
    // Two displays of the same model are told apart by where they are plugged in.
    let labels: Vec<String> = displays.iter().map(|display| display.label.clone()).collect();
    for display in &mut displays {
        if display.label != display.name && labels.iter().filter(|label| **label == display.label).count() > 1 {
            display.label = format!("{} ({})", display.label, display.name);
        }
    }
    displays
}

/// The pixels of a mode such as `2560x1440` or `1920x1080i`.
fn area(mode: &str) -> Option<u64> {
    let (width, height) = mode.split_once('x')?;
    Some(width.parse::<u64>().ok()? * height.trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<u64>().ok()?)
}

/// The name of the model in the data that a display sends about itself: one
/// of four blocks of 18 bytes, which starts with five bytes that mark it.
fn maker_name(edid: &[u8]) -> Option<String> {
    let block = edid.get(54..126)?.chunks(18).find(|block| block.starts_with(&[0, 0, 0, 0xfc, 0]))?;
    let name: String = block[5..].iter().take_while(|byte| **byte != b'\n').filter(|byte| (b' '..=b'~').contains(*byte)).map(|byte| *byte as char).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edid(name: &str) -> Vec<u8> {
        let mut edid = vec![0; 128];
        edid[72..77].copy_from_slice(&[0, 0, 0, 0xfc, 0]);
        edid[77..90].fill(b' ');
        edid[77..77 + name.len()].copy_from_slice(name.as_bytes());
        edid[77 + name.len()] = b'\n';
        edid
    }

    /// Lists the displays of a made-up `/sys/class/drm`.
    fn listed(test: &str, connectors: &[(&str, &str, &str, &str, &[u8])]) -> Vec<(String, String)> {
        let root = std::env::temp_dir().join(format!("nvr-displays-{test}-{}", std::process::id()));
        for (name, status, enabled, modes, edid) in connectors {
            let folder = root.join(name);
            fs::create_dir_all(&folder).unwrap();
            for (file, content) in [("status", status), ("enabled", enabled), ("modes", modes)] {
                fs::write(folder.join(file), format!("{content}\n")).unwrap();
            }
            fs::write(folder.join("edid"), edid).unwrap();
        }
        fs::create_dir_all(root.join("renderD128")).unwrap();
        let displays = list_in(&root);
        fs::remove_dir_all(&root).unwrap();
        displays.into_iter().map(|display| (display.name, display.label)).collect()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected.iter().map(|(name, label)| (name.to_string(), label.to_string())).collect()
    }

    #[test]
    fn lit_displays_are_listed_by_size_with_the_names_of_their_makers() {
        let found = listed("size", &[
            ("card2-eDP-1", "connected", "enabled", "1920x1080\n1280x720", &[]),
            ("card2-HDMI-A-3", "connected", "enabled", "2560x1440", &edid("LC27G5xT")),
            ("card1-DP-1", "disconnected", "disabled", "", &[]),
            ("card1-DP-2", "connected", "disabled", "3840x2160", &edid("Off")),
            ("card1-DP-3", "connected", "enabled", "1280x1024", &[]),
        ]);
        assert_eq!(found, pairs(&[("HDMI-A-3", "LC27G5xT"), ("eDP-1", "Built-in screen"), ("DP-3", "DP-3")]));
    }

    #[test]
    fn two_displays_of_one_model_are_told_apart() {
        let found = listed("twins", &[
            ("card0-DP-2", "connected", "enabled", "1920x1080", &edid("TWIN")),
            ("card0-DP-1", "connected", "enabled", "1920x1080", &edid("TWIN")),
        ]);
        assert_eq!(found, pairs(&[("DP-1", "TWIN (DP-1)"), ("DP-2", "TWIN (DP-2)")]));
    }

    #[test]
    fn broken_data_of_a_display_gives_no_name() {
        assert_eq!(maker_name(&[]), None);
        assert_eq!(maker_name(&[0; 100]), None);
        assert_eq!(maker_name(&edid("")), None);
        assert_eq!(area("1920x1080i"), Some(1920 * 1080));
        assert_eq!(area("wide"), None);
    }
}
