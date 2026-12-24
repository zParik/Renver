//! Game detection: a game counts as running when any of the user's processes
//! was started by a game launcher. Launchers mark the games they start with
//! environment variables.
//!
//! A Discord client is known by the name of its program file.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use nvr_core::tools::is_steam_tool;
use serde_json::Value;

use crate::config;

#[derive(Clone, Copy, PartialEq)]
enum Launcher {
    Steam,
    Heroic,
    Lutris,
    Prism,
}

/// Environment variables that game launchers set for the games they start,
/// in the order they are looked for. Heroic and Lutris run Windows games
/// through Proton, which sets Steam's variable as well, often to 0, so
/// their own variables come first. So does Prism's: the launcher may itself
/// have been started from Steam.
const MARKERS: [(&[u8], Launcher); 4] = [
    (b"HEROIC_APP_NAME=", Launcher::Heroic), // Epic, GOG and Amazon games
    (b"LUTRIS_GAME_UUID=", Launcher::Lutris),
    (b"INST_ID=", Launcher::Prism), // Minecraft; MultiMC and its forks share the name
    (b"SteamGameId=", Launcher::Steam), // also set for Proton games
];

/// Files in which Heroic keeps the titles of its games, relative to its
/// data folder, smallest first: the installed Epic games, the games added by
/// hand, then the library of each store.
const HEROIC_FILES: [&str; 5] = [
    "legendaryConfig/legendary/installed.json",
    "sideload_apps/library.json",
    "store_cache/legendary_library.json",
    "store_cache/gog_library.json",
    "store_cache/nile_library.json",
];

fn entries(environ: &[u8]) -> impl Iterator<Item = &[u8]> {
    environ.split(|byte| *byte == 0)
}

/// The launcher marker in a process environment block (`NAME=value` entries
/// separated by NUL), with its value. A marker with an empty value is ignored,
/// and a tool from Steam, such as Wallpaper Engine, is no game.
fn marker(environ: &[u8]) -> Option<(Launcher, &[u8])> {
    // The first value of each marker, taken in one pass over the block.
    let mut values = [None; MARKERS.len()];
    for entry in entries(environ) {
        for ((name, _), value) in MARKERS.iter().zip(&mut values) {
            if value.is_none() {
                *value = entry.strip_prefix(*name);
            }
        }
    }
    let found = MARKERS.iter().zip(values).find_map(|((_, launcher), value)| value.filter(|value| !value.is_empty()).map(|value| (*launcher, value)));
    found.filter(|(launcher, id)| !(matches!(launcher, Launcher::Steam) && is_steam_tool(id)))
}

/// True when a process environment block carries a launcher marker.
pub fn is_game_environment(environ: &[u8]) -> bool {
    marker(environ).is_some()
}

/// True when process `pid` was started by a game launcher.
pub fn is_game_process(pid: u32) -> bool {
    fs::read(format!("/proc/{pid}/environ")).is_ok_and(|environ| is_game_environment(&environ))
}

/// The process that started `pid`.
fn parent(pid: u32) -> Option<u32> {
    // `<pid> (<name>) <state> <parent> ...`, and the name may hold brackets.
    fs::read_to_string(format!("/proc/{pid}/stat")).ok()?.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// True when `pid` is `ancestor` or was started by it, directly or not. A
/// browser plays its sound from a process below the one with the window.
pub fn descends_from(pid: u32, ancestor: u32) -> bool {
    std::iter::successors(Some(pid), |pid| parent(*pid)).take_while(|pid| *pid != 0).any(|pid| pid == ancestor)
}

/// Program files of Discord clients, in lower case: the official client as
/// stable, Canary, PTB and development build, Vesktop under the two names
/// its packages give it, then Equibop, Legcord and WebCord.
const DISCORD_PROGRAMS: [&str; 9] = ["discord", "discordcanary", "discordptb", "discorddevelopment", "vesktop", "vesktop.bin", "equibop", "legcord", "webcord"];

/// True when `program` is a Discord client. `program` is the path or the
/// bare name of a program file, as `/proc/<pid>/exe` and the
/// `application.process.binary` property of a PipeWire stream give it. The
/// kernel adds " (deleted)" once an update has replaced the file of a
/// running program.
pub fn is_discord_program(program: &str) -> bool {
    let name = program.rsplit('/').next().unwrap_or(program);
    let name = name.strip_suffix(" (deleted)").unwrap_or(name);
    DISCORD_PROGRAMS.iter().any(|client| name.eq_ignore_ascii_case(client))
}

/// True when process `pid` runs a Discord client.
pub fn is_discord_process(pid: u32) -> bool {
    fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|program| program.to_str().is_some_and(is_discord_program))
}

/// The two strings of a `"key"  "value"` line of a Valve data file.
fn vdf_pair(line: &str) -> Option<(String, String)> {
    let mut strings = Vec::new();
    let mut chars = line.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                let mut text = String::new();
                loop {
                    match chars.next()? {
                        '"' => break,
                        // A backslash keeps the next character as it is.
                        '\\' => text.push(chars.next()?),
                        other => text.push(other),
                    }
                }
                strings.push(text);
            }
            c if c.is_whitespace() => {}
            _ => return None,
        }
    }
    let [key, value] = <[String; 2]>::try_from(strings).ok()?;
    Some((key, value))
}

/// Every value stored under `key` in a Valve data file.
fn vdf_values<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = String> + 'a {
    text.lines().filter_map(vdf_pair).filter(move |(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, value)| value)
}

/// Folders where a Steam client keeps its data: the native one, then Flatpak.
fn steam_roots() -> Vec<PathBuf> {
    let home = config::home();
    vec![home.join(".steam/steam"), home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam")]
}

/// Title of the Steam app `app_id`, read from the manifest that Steam writes
/// when it installs the app. Shortcuts to non-Steam games have no manifest.
fn steam_title(app_id: &str, roots: &[PathBuf]) -> Option<String> {
    // The id comes from another process and becomes part of a file name.
    if app_id.is_empty() || !app_id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    roots.iter().find_map(|root| {
        let libraries = fs::read_to_string(root.join("steamapps/libraryfolders.vdf")).ok()?;
        vdf_values(&libraries, "path").find_map(|library| {
            let manifest = Path::new(&library).join(format!("steamapps/appmanifest_{app_id}.acf"));
            vdf_values(&fs::read_to_string(manifest).ok()?, "name").next()
        })
    })
}

/// Folders where Heroic keeps its data: the native one, then Flatpak.
fn heroic_roots() -> Vec<PathBuf> {
    vec![config::xdg_dir("XDG_CONFIG_HOME", ".config").join("heroic"), config::home().join(".var/app/com.heroicgameslauncher.hgl/config/heroic")]
}

/// The `title` of the entry whose `app_name` is `app_name`, wherever it is
/// in a JSON value. Heroic's files differ in shape: one is a map keyed by
/// app name, the others hold a list.
fn json_title(value: &Value, app_name: &str) -> Option<String> {
    match value {
        Value::Object(entry) => {
            let own = (entry.get("app_name").and_then(Value::as_str) == Some(app_name))
                .then(|| entry.get("title").and_then(Value::as_str).map(str::trim).filter(|title| !title.is_empty()))
                .flatten();
            own.map(str::to_string).or_else(|| entry.values().find_map(|inner| json_title(inner, app_name)))
        }
        Value::Array(items) => items.iter().find_map(|inner| json_title(inner, app_name)),
        _ => None,
    }
}

/// Title of the Heroic game `app_name`, read from Heroic's own files. The
/// app name is a store's identifier, for example a code name or a number.
fn heroic_title(app_name: &str, roots: &[PathBuf]) -> Option<String> {
    roots.iter().flat_map(|root| HEROIC_FILES.iter().map(move |file| root.join(file))).find_map(|file| {
        let value: Value = serde_json::from_str(&fs::read_to_string(file).ok()?).ok()?;
        json_title(&value, app_name)
    })
}

/// Name of the game that owns a process environment block, when it has one.
/// `heroic` gives the title of a Heroic app name. Falls back to the
/// launcher's own identifier when the title is unknown: Steam shortcuts have
/// no manifest, and Heroic's files may not list the game.
fn game_name(environ: &[u8], steam_roots: &[PathBuf], heroic: impl FnOnce(&str) -> Option<String>) -> Option<String> {
    let (launcher, value) = marker(environ)?;
    let id = String::from_utf8_lossy(value).into_owned();
    // Lutris and Prism export the title next to their marker.
    let exported = |name: &[u8]| {
        entries(environ)
            .find_map(|entry| entry.strip_prefix(name))
            .filter(|title| !title.is_empty())
            .map(|title| String::from_utf8_lossy(title).into_owned())
    };
    let title = match launcher {
        Launcher::Steam => steam_title(&id, steam_roots),
        Launcher::Lutris => exported(b"GAME_NAME="),
        Launcher::Prism => exported(b"INST_NAME="),
        Launcher::Heroic => heroic(&id),
    };
    Some(title.unwrap_or(id))
}

/// The game that the last scan found.
struct Found {
    /// The process that carried the marker.
    pid: u32,
    launcher: Launcher,
    /// The value of the marker: the launcher's identifier of the game.
    id: Vec<u8>,
    name: String,
}

/// Name of a game that is running now. Other users' processes are unreadable
/// and therefore never match.
///
/// The scan runs every 2 seconds. While a game runs, the process that showed
/// it last time answers alone, and the title is worked out once per game: it
/// comes from files of the launcher, and those of a store can be large.
pub fn running_game() -> Option<String> {
    static LAST: Mutex<Option<Found>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    let look = |pid: u32| {
        let environ = fs::read(format!("/proc/{pid}/environ")).ok()?;
        let (launcher, id) = marker(&environ)?;
        let name = match &*last {
            Some(found) if found.launcher == launcher && found.id == id => found.name.clone(),
            _ => game_name(&environ, &steam_roots(), |app| heroic_title(app, &heroic_roots()))?,
        };
        Some(Found { pid, launcher, id: id.to_vec(), name })
    };
    let found = last.as_ref().and_then(|found| look(found.pid)).or_else(|| {
        let processes = fs::read_dir("/proc").ok()?.flatten();
        processes.filter_map(|entry| entry.file_name().to_str()?.parse().ok()).find_map(look)
    });
    *last = found;
    last.as_ref().map(|found| found.name.clone())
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
    fn a_tool_from_steam_is_not_a_game() {
        assert!(!is_game_environment(b"HOME=/home/x\0SteamGameId=431960\0"));
        // Heroic, started from Steam next to Wallpaper Engine's number.
        assert!(is_game_environment(b"SteamGameId=431960\0HEROIC_APP_NAME=Fortnite\0"));
    }

    #[test]
    fn a_process_descends_from_itself_and_from_what_started_it() {
        let own = std::process::id();
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        assert!(descends_from(own, own));
        assert!(descends_from(child.id(), own));
        assert!(!descends_from(own, child.id()));
        assert!(!descends_from(own, 0));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn finds_a_marked_child_process() {
        let mut child = std::process::Command::new("sleep").arg("30").env("LUTRIS_GAME_UUID", "42").spawn().unwrap();
        // Until the child has started `sleep`, it still shows the environment
        // of this test process.
        let mut found = false;
        for _ in 0..200 {
            found = is_game_process(child.id());
            if found {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let running = running_game();
        // The next scan asks the process of the last one first.
        let again = running_game();
        child.kill().unwrap();
        child.wait().unwrap();
        let after = running_game();
        assert!(found);
        assert!(running.is_some());
        assert_eq!(again, running);
        // A process that is gone no longer answers.
        if running.as_deref() == Some("42") {
            assert_ne!(after.as_deref(), Some("42"));
        }
    }

    #[test]
    fn discord_clients_are_known_by_their_program_file() {
        // The official client: from a package, from its own updater, as
        // Canary and PTB, and inside its Flatpak.
        assert!(is_discord_program("/opt/discord/Discord"));
        assert!(is_discord_program("/usr/share/discord/Discord"));
        assert!(is_discord_program("/home/someone/.config/discord/app-1.0.176/Discord"));
        assert!(is_discord_program("/opt/discord-canary/DiscordCanary"));
        assert!(is_discord_program("/home/someone/.config/discordcanary/app-0.0.812/DiscordCanary"));
        assert!(is_discord_program("/opt/discord-ptb/DiscordPTB"));
        assert!(is_discord_program("/app/discord/Discord"));
        // Vesktop: from a package and inside its Flatpak.
        assert!(is_discord_program("/opt/Vesktop/vesktop"));
        assert!(is_discord_program("/usr/lib/vesktop/vesktop"));
        assert!(is_discord_program("/app/bin/vesktop/vesktop.bin"));
        // The bare name that a stream reports, and a file that an update
        // replaced while the client ran.
        assert!(is_discord_program("Discord"));
        assert!(is_discord_program("vesktop.bin"));
        assert!(is_discord_program("/home/someone/.config/discord/app-1.0.176/Discord (deleted)"));
    }

    #[test]
    fn other_programs_are_not_discord_clients() {
        // A browser with Discord in a tab, and a client that runs under a
        // shared Electron.
        assert!(!is_discord_program("/usr/bin/vivaldi-bin"));
        assert!(!is_discord_program("/usr/lib/electron37/electron"));
        // The folder does not count, only the file.
        assert!(!is_discord_program("/opt/discord/chrome_crashpad_handler"));
        assert!(!is_discord_program("/home/someone/discord/bot"));
        assert!(!is_discord_program("/usr/bin/python3"));
        for near in ["discord-bot", "Discordian", "notdiscord", "Discord.exe", "vesktop.sh", "Discord (copy)", "Discord/", ""] {
            assert!(!is_discord_program(near), "{near}");
        }
        assert!(!is_discord_process(std::process::id()));
        assert!(!is_discord_process(0));
    }

    /// A Steam folder with one library that holds one installed game.
    fn steam_fixture(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("nvr-test-{}-{name}", std::process::id()));
        let library = root.join("library");
        fs::create_dir_all(root.join("steamapps")).unwrap();
        fs::create_dir_all(library.join("steamapps")).unwrap();
        let folders = format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n", library.display());
        fs::write(root.join("steamapps/libraryfolders.vdf"), folders).unwrap();
        let manifest = "\"AppState\"\n{\n\t\"appid\"\t\t\"1030300\"\n\t\"name\"\t\t\"Hollow Knight: Silksong\"\n\t\"installdir\"\t\t\"Hollow Knight Silksong\"\n}\n";
        fs::write(library.join("steamapps/appmanifest_1030300.acf"), manifest).unwrap();
        root
    }

    #[test]
    fn steam_games_are_named_by_their_manifest() {
        let root = steam_fixture("named");
        let roots = [PathBuf::from("/nonexistent"), root.clone()];
        assert_eq!(game_name(b"A=1\0SteamGameId=1030300\0", &roots, |_| None).as_deref(), Some("Hollow Knight: Silksong"));
        // A shortcut to a non-Steam game has no manifest: the id is all there is.
        assert_eq!(game_name(b"SteamGameId=16005442139034681344\0", &roots, |_| None).as_deref(), Some("16005442139034681344"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn steam_ids_that_are_not_numbers_never_reach_the_file_system() {
        let root = steam_fixture("traversal");
        fs::write(root.join("library/steamapps/x.acf"), "\"name\"\t\"secret\"\n").unwrap();
        assert_eq!(steam_title("1030300/../x", &[root.clone()]), None);
        assert_eq!(steam_title("", &[root.clone()]), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lutris_and_heroic_games_are_named_from_their_environment() {
        assert_eq!(game_name(b"LUTRIS_GAME_UUID=ab-12\0GAME_NAME=Celeste\0", &[], |_| None).as_deref(), Some("Celeste"));
        assert_eq!(game_name(b"LUTRIS_GAME_UUID=ab-12\0", &[], |_| None).as_deref(), Some("ab-12"));
        assert_eq!(game_name(b"HEROIC_APP_NAME=Fortnite\0", &[], |_| None).as_deref(), Some("Fortnite"));
        assert_eq!(game_name(b"HOME=/home/x\0", &[], |_| None), None);
    }

    /// A Heroic folder with one installed Epic game, and one GOG game that
    /// is only in the store's library file.
    fn heroic_fixture(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("nvr-test-{}-{name}", std::process::id()));
        fs::create_dir_all(root.join("legendaryConfig/legendary")).unwrap();
        fs::create_dir_all(root.join("store_cache")).unwrap();
        let installed = r#"{"Wombat": {"app_name": "Wombat", "executable": "bin/wwz.exe", "title": "World War Z"}}"#;
        fs::write(root.join("legendaryConfig/legendary/installed.json"), installed).unwrap();
        let library = r#"{"games": [{"app_name": "1207658924", "runner": "gog", "title": " Unreal Gold "}, {"app_name": "17", "title": ""}]}"#;
        fs::write(root.join("store_cache/gog_library.json"), library).unwrap();
        fs::write(root.join("store_cache/nile_library.json"), "not json").unwrap();
        root
    }

    #[test]
    fn heroic_games_are_named_by_heroics_own_files() {
        let root = heroic_fixture("heroic");
        let roots = [PathBuf::from("/nonexistent"), root.clone()];
        let name = |environ: &[u8]| game_name(environ, &[], |app| heroic_title(app, &roots));
        assert_eq!(name(b"HEROIC_APP_NAME=Wombat\0").as_deref(), Some("World War Z"));
        assert_eq!(name(b"HEROIC_APP_NAME=1207658924\0").as_deref(), Some("Unreal Gold"));
        // No title in the files: the app name is all there is.
        assert_eq!(name(b"HEROIC_APP_NAME=17\0").as_deref(), Some("17"));
        assert_eq!(name(b"HEROIC_APP_NAME=Fortnite\0").as_deref(), Some("Fortnite"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_heroic_game_started_through_proton_is_not_named_by_steams_variable() {
        // Proton sets SteamGameId next to Heroic's variable, here before it.
        let environ = b"SteamGameId=0\0STORE=egs\0SteamAppId=0\0HEROIC_APP_NAME=Wombat\0GAMEID=umu-0\0";
        assert_eq!(game_name(environ, &[], |_| None).as_deref(), Some("Wombat"));
        let first = b"HEROIC_APP_NAME=Wombat\0SteamAppId=0\0SteamGameId=heroic-WorldWarZ\0";
        assert_eq!(game_name(first, &[], |_| None).as_deref(), Some("Wombat"));
        assert_eq!(game_name(b"LUTRIS_GAME_UUID=ab-12\0GAME_NAME=Celeste\0SteamGameId=0\0", &[], |_| None).as_deref(), Some("Celeste"));
    }

    #[test]
    fn minecraft_instances_are_named_from_their_environment() {
        assert_eq!(game_name(b"INST_ID=RLCraft-1\0INST_NAME=RLCraft\0", &[], |_| None).as_deref(), Some("RLCraft"));
        assert_eq!(game_name(b"INST_ID=RLCraft-1\0", &[], |_| None).as_deref(), Some("RLCraft-1"));
        // The launcher itself was started from Steam.
        assert_eq!(game_name(b"SteamGameId=16005442139034681344\0INST_ID=1\0INST_NAME=RLCraft\0", &[], |_| None).as_deref(), Some("RLCraft"));
    }

    #[test]
    fn valve_data_lines_are_unescaped() {
        assert_eq!(vdf_pair("\t\"name\"\t\t\"Say \\\"hi\\\"\""), Some(("name".to_string(), "Say \"hi\"".to_string())));
        assert_eq!(vdf_pair("\t\"path\"\t\"C:\\\\Games\""), Some(("path".to_string(), "C:\\Games".to_string())));
        assert_eq!(vdf_pair("\t\"0\""), None);
        assert_eq!(vdf_pair("{"), None);
        assert_eq!(vdf_pair("\"open"), None);
    }
}
