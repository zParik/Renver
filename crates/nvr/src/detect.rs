//! Game detection: a game counts as running when any of the user's processes
//! was started by a game launcher. Launchers mark the games they start with
//! environment variables.

use std::fs;

/// Environment variables that game launchers set for the games they start.
const MARKERS: [&[u8]; 3] = [
    b"SteamGameId=",     // Steam, including Proton
    b"HEROIC_APP_NAME=", // Heroic (Epic, GOG, Amazon)
    b"LUTRIS_GAME_UUID=", // Lutris
];

/// True when a process environment block (`NAME=value` entries separated by
/// NUL) carries a launcher marker with a non-empty value.
pub fn is_game_environment(environ: &[u8]) -> bool {
    environ.split(|byte| *byte == 0).any(|entry| MARKERS.iter().any(|marker| entry.len() > marker.len() && entry.starts_with(marker)))
}

/// True when process `pid` was started by a game launcher.
pub fn is_game_process(pid: u32) -> bool {
    fs::read(format!("/proc/{pid}/environ")).is_ok_and(|environ| is_game_environment(&environ))
}

/// Process IDs of every running game process. Other users' processes are
/// unreadable and therefore never match.
pub fn game_processes() -> Vec<u32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| is_game_process(*pid))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_markers_are_detected() {
        assert!(is_game_environment(b"HOME=/home/x\0SteamGameId=1245620\0PATH=/usr/bin\0"));
        assert!(is_game_environment(b"HEROIC_APP_NAME=Fortnite\0"));
        assert!(is_game_environment(b"A=1\0LUTRIS_GAME_UUID=abc-def\0"));
    }

    #[test]
    fn ordinary_and_empty_environments_are_not_games() {
        assert!(!is_game_environment(b"HOME=/home/x\0PATH=/usr/bin\0"));
        assert!(!is_game_environment(b"SteamGameId=\0"));
        assert!(!is_game_environment(b"NOT_SteamGameId=5\0"));
        assert!(!is_game_environment(b""));
    }

    #[test]
    fn finds_a_marked_child_process() {
        let mut child = std::process::Command::new("sleep").arg("30").env("SteamGameId", "42").spawn().unwrap();
        let found = game_processes().contains(&child.id());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(found);
    }
}
