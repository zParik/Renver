//! Programs that Steam sells next to games and that nobody records: they are
//! tools, and many of them stay open all day or run beside a game.

/// Steam's numbers of these programs. Its store calls every one a game.
const STEAM_TOOLS: [&str; 20] = [
    "431960",  // Wallpaper Engine
    "616720",  // Live2DViewerEX
    "1787090", // MyDockFinder
    "227260",  // DisplayFusion
    "388080",  // Borderless Gaming
    "993090",  // Lossless Scaling
    "367670",  // Controller Companion
    "629520",  // Soundpad
    "250820",  // SteamVR
    "1009850", // OVR Advanced Settings
    "1173510", // XSOverlay
    "908520",  // fpsVR
    "1905180", // OBS Studio
    "400040",  // ShareX
    "1325860", // VTube Studio
    "274920",  // FaceRig
    "365670",  // Blender
    "280680",  // Krita
    "431730",  // Aseprite
    "404790",  // Godot Engine
];

/// Whether Steam's number `id` belongs to a tool and not to a game.
pub fn is_steam_tool(id: &[u8]) -> bool {
    STEAM_TOOLS.iter().any(|tool| tool.as_bytes() == id)
}

#[cfg(test)]
mod tests {
    use super::is_steam_tool;

    #[test]
    fn a_tool_is_known_by_its_whole_number() {
        assert!(is_steam_tool(b"431960"));
        for game in ["367520", "43196", "4319600", "0", ""] {
            assert!(!is_steam_tool(game.as_bytes()), "{game}");
        }
    }
}
