//! Which running program is a game, and what it is called.

use std::borrow::Cow;
use std::path::Path;

use crate::config::Config;
use crate::detectable::List;
use crate::front;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    /// What its clips are filed under.
    pub name: String,
    /// The program, as it was asked about.
    pub exe: String,
    /// Whether only `games` in the config file makes it one.
    pub from_games: bool,
}

/// What the stores on this computer say is installed, as pairs of folder and
/// name, and the programs Game Bar takes for games.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Libraries {
    pub steam: Vec<(String, String)>,
    pub epic: Vec<(String, String)>,
    pub game_bar: Vec<String>,
}

/// The game that `exe` is, if it is one. `class` is the window class of one of
/// its windows, and `list` is Discord's, once Renver has it.
pub fn game_of(exe: &str, class: &str, libraries: &Libraries, list: Option<&List>, config: &Config) -> Option<Game> {
    let path = plain(exe);
    let file = path.rsplit('\\').next().unwrap_or_default();
    if listed(&config.not_games, &path) || is_tool(exe) {
        return None;
    }
    // Only the player's own list makes one of these a game.
    let nothing = Libraries::default();
    let (libraries, list) = if APPS.contains(&file) { (&nothing, None) } else { (libraries, list) };
    let java = matches!(file, "java.exe" | "javaw.exe");
    let name = installed(&libraries.steam, &path)
        .or_else(|| installed(&libraries.epic, &path))
        .or_else(|| xbox_game(exe))
        .or_else(|| (file == "minecraft.windows.exe").then(|| MINECRAFT.to_string()))
        // Java Edition, under whichever launcher. Other programs are written
        // in Java too, its launchers among them, but their windows are not
        // made by the game's library.
        .or_else(|| (java && GAME_CLASSES.iter().any(|known| class.eq_ignore_ascii_case(known))).then(|| MINECRAFT.to_string()))
        // Game Bar's list holds paths, and one Java runs both a game and tools.
        .or_else(|| {
            let known = !java && libraries.game_bar.iter().any(|known| plain(known) == path);
            known.then(|| stem(exe))
        });
    let from_games = name.is_none() && listed(&config.games, &path);
    let on_list = || list?.name_of(exe).map(str::to_string);
    let name = name
        // Called as when the player picks it, or its clips would end up in two
        // folders.
        .or_else(|| from_games.then(|| front::name(Path::new(exe))))
        .or_else(on_list)?;
    Some(Game { name, exe: exe.to_string(), from_games: from_games && on_list().is_none() })
}

const MINECRAFT: &str = "Minecraft";

/// The window classes of Minecraft Java Edition: GLFW's from 1.13 on, LWJGL's
/// before.
const GAME_CLASSES: [&str; 2] = ["GLFW30", "LWJGL"];

/// Programs that stores install like games, and which run beside them.
const TOOLS: [&str; 2] = ["wallpaper64.exe", "wallpaper32.exe"];
/// Programs that Discord's or Game Bar's list may hold although they are no
/// games.
const APPS: [&str; 6] = ["aseprite.exe", "krita.exe", "losslessscaling.exe", "dock_64.exe", "blender.exe", "obs64.exe"];
const TOOL_FOLDER: &str = r"\steamapps\common\steamvr\";

/// Whether a program is one of the tools, which are never taken for games.
pub(crate) fn is_tool(exe: &str) -> bool {
    let path = plain(exe);
    path.contains(TOOL_FOLDER) || path.rsplit('\\').next().is_some_and(|file| TOOLS.contains(&file))
}

/// A path as it is compared: Windows takes either slash and any letter case.
pub(crate) fn plain(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

/// Whether `path`, which is plain, is in a list of file names and full paths.
pub(crate) fn listed(list: &[String], path: &str) -> bool {
    let (file, path) = (path.rsplit('\\').next(), unversioned(path));
    list.iter().map(|entry| plain(entry)).any(|entry| if entry.contains('\\') { unversioned(&entry) == path } else { file == Some(&entry) })
}

/// The plain path of a Store app without its version and architecture. Windows
/// puts each version into a folder of its own, called
/// `name_version_architecture_resource_publisher`.
fn unversioned(path: &str) -> Cow<'_, str> {
    const STORE: &str = r"\windowsapps\";
    let split = path.find(STORE).and_then(|at| {
        let (store, rest) = path.split_at(at + STORE.len());
        let (package, file) = rest.split_once('\\')?;
        let [name, version, _, resource, publisher] = package.split('_').collect::<Vec<_>>().try_into().ok()?;
        let numbers = version.split('.').all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()));
        numbers.then(|| format!(r"{store}{name}_{resource}_{publisher}\{file}"))
    });
    split.map_or(Cow::Borrowed(path), Cow::Owned)
}

/// The name of the folder that holds `path`, which is plain.
fn installed(folders: &[(String, String)], path: &str) -> Option<String> {
    folders.iter().find_map(|(folder, name)| {
        let folder = plain(folder);
        let folder = folder.trim_end_matches('\\');
        // A whole drive holds everything else as well.
        (folder.contains('\\') && path.strip_prefix(folder)?.starts_with('\\')).then(|| name.clone())
    })
}

/// The Xbox app installs into `XboxGames\<name>` at the top of a drive.
fn xbox_game(exe: &str) -> Option<String> {
    let mut parts = exe.split(['\\', '/']);
    let (drive, store, name) = (parts.next()?, parts.next()?, parts.next()?);
    (drive.ends_with(':') && store.eq_ignore_ascii_case("XboxGames") && parts.next().is_some()).then(|| name.to_string())
}

/// The file name of `exe` without `.exe`.
pub(crate) fn stem(exe: &str) -> String {
    let file = exe.rsplit(['\\', '/']).next().unwrap_or_default();
    match file.len().checked_sub(4).and_then(|end| file.split_at_checked(end)) {
        Some((stem, ending)) if ending.eq_ignore_ascii_case(".exe") => stem.to_string(),
        _ => file.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Game, Libraries, game_of, is_tool, listed, plain};
    use crate::config::Config;
    use crate::detectable::List;
    use crate::front;

    const HOLLOW: &str = r"D:\SteamLibrary\steamapps\common\Hollow Knight\hollow_knight.exe";

    fn libraries() -> Libraries {
        let pair = |folder: &str, name: &str| (folder.to_string(), name.to_string());
        Libraries {
            steam: vec![
                pair(r"d:/steamlibrary\steamapps\common\Hollow Knight", "Hollow Knight"),
                pair(r"D:\SteamLibrary\steamapps\common\SteamVR", "SteamVR"),
                pair(r"D:\SteamLibrary\steamapps\common\wallpaper_engine", "Wallpaper Engine"),
                pair(r"D:\SteamLibrary\steamapps\common\Zomboid", "Project Zomboid"),
            ],
            epic: vec![pair("C:/Epic Games/rocketleague/", "Rocket League")],
            game_bar: [r"C:\Games\Celeste\Celeste.exe", r"C:\Java\bin\javaw.exe", r"C:\Java\bin\java.exe", r"C:\Bedrock\Minecraft.Windows.exe"]
                .map(String::from)
                .to_vec(),
        }
    }

    /// The name `exe` gets, asked as it is and in capitals with the other
    /// slash, which must not differ in anything but the letters.
    fn named_with(exe: &str, class: &str, config: &Config) -> Option<String> {
        let found = game_of(exe, class, &libraries(), None, config);
        let other = exe.to_uppercase().replace('\\', "/");
        let again = game_of(&other, &class.to_lowercase(), &libraries(), None, config);
        let lower = |game: &Option<Game>| game.as_ref().map(|game| game.name.to_lowercase());
        assert_eq!(lower(&found), lower(&again), "{exe} and {other}");
        assert!(found.as_ref().is_none_or(|game| game.exe == exe));
        found.map(|game| game.name)
    }

    fn named(exe: &str) -> Option<String> {
        named_with(exe, "UnityWndClass", &Config::default())
    }

    fn is(name: &str) -> Option<String> {
        Some(name.to_string())
    }

    #[test]
    fn an_update_of_a_store_app_does_not_make_it_another_program() {
        let app = |folder: &str| format!(r"C:\Program Files\WindowsApps\{folder}\bin\App.exe");
        let entry = app("Microsoft.WindowsCalculator_11.2502.2.0_x64__8wekyb3d8bbwe");
        let matches = |path: &str| listed(std::slice::from_ref(&entry), &plain(path));
        assert!(matches(&entry));
        assert!(matches(&app("Microsoft.WindowsCalculator_12.0.0.0_x64__8wekyb3d8bbwe")));
        assert!(matches(&app("microsoft.windowscalculator_11.2502.2.0_ARM64__8wekyb3d8bbwe").replace('\\', "/")));
        assert!(!matches(&app("Microsoft.WindowsCamera_11.2502.2.0_x64__8wekyb3d8bbwe")));
        assert!(!matches(&app("Microsoft.WindowsCalculator_11.2502.2.0_x64__abcdefghjkmnp")));
        assert!(!matches(&app("Microsoft.WindowsCalculator_11.2502.2.0_x64__8wekyb3d8bbwe").replace("App.exe", "Other.exe")));
    }

    #[test]
    fn other_folders_with_underscores_are_compared_as_they_are() {
        for (entry, path) in [
            (r"D:\Games\a_1.0.0.0_x64__b\a.exe", r"D:\Games\a_2.0.0.0_x64__b\a.exe"),
            (r"D:\WindowsApps\mods\a_1.0.0.0_x64__b\a.exe", r"D:\WindowsApps\mods\a_2.0.0.0_x64__b\a.exe"),
            (r"D:\WindowsApps\my_old_game\a.exe", r"D:\WindowsApps\my_new_game\a.exe"),
            (r"D:\WindowsApps\a_one_x64__b\a.exe", r"D:\WindowsApps\a_two_x64__b\a.exe"),
        ] {
            assert!(listed(&[entry.to_string()], &plain(entry)), "{entry}");
            assert!(!listed(&[entry.to_string()], &plain(path)), "{entry}");
        }
    }

    #[test]
    fn a_store_app_in_the_config_is_known_after_its_update() {
        let (old, new) = (r"C:\WindowsApps\Tribez_1.0.0.0_x64__abc\Tribez.exe", r"C:\WindowsApps\Tribez_1.1.0.0_x64__abc\Tribez.exe");
        let list = |entries: &[&str]| entries.iter().map(|entry| entry.to_string()).collect::<Vec<_>>();
        let config = |games: &[&str], not: &[&str]| Config { games: list(games), not_games: list(not), ..Config::default() };
        assert!(game_of(new, "", &Libraries::default(), None, &config(&[old], &[])).is_some());
        assert_eq!(game_of(new, "", &Libraries::default(), None, &config(&[new], &[old])), None);
    }

    #[test]
    fn a_steam_game_has_the_name_of_its_manifest() {
        assert_eq!(named(HOLLOW), is("Hollow Knight"));
        assert_eq!(named(r"D:\SteamLibrary\steamapps\common\Hollow Knight\bin\x64\x.exe"), is("Hollow Knight"));
        assert_eq!(named(r"D:\SteamLibrary\steamapps\common\Hollow Knight 2\x.exe"), None);
        assert_eq!(named(r"E:\SteamLibrary\steamapps\common\Hollow Knight\x.exe"), None);
    }

    #[test]
    fn a_whole_drive_is_not_the_folder_of_a_game() {
        for folder in [r"C:\", "C:/", "C:", r"\", ""] {
            let all = vec![(folder.to_string(), "Everything".to_string())];
            let libraries = Libraries { steam: all.clone(), epic: all, ..Libraries::default() };
            assert_eq!(game_of(r"C:\Windows\explorer.exe", "", &libraries, None, &Config::default()), None, "{folder}");
        }
    }

    #[test]
    fn epic_and_xbox_games_are_found_by_their_folders() {
        assert_eq!(named(r"C:\Epic Games\rocketleague\Binaries\Win64\RocketLeague.exe"), is("Rocket League"));
        assert_eq!(named(r"E:\XboxGames\Forza Horizon 5\Content\x.exe"), is("Forza Horizon 5"));
        assert_eq!(named(r"E:\XboxGames\x.exe"), None);
        assert_eq!(named(r"E:\Backup\XboxGames\Forza Horizon 5\x.exe"), None);
    }

    #[test]
    fn game_bar_and_the_config_name_a_program_after_its_file() {
        assert_eq!(named(r"C:\Games\Celeste\Celeste.exe").map(|name| name.to_lowercase()), is("celeste"));
        assert_eq!(named(r"C:\Games\Other\Celeste.exe"), None);
        let osu = r"C:\Users\a\AppData\Local\osu!\osu!.exe";
        for entry in ["OSU!.exe", "c:/users/a/appdata/local/osu!/osu!.exe"] {
            let config = Config { games: vec![entry.to_string()], ..Config::default() };
            assert_eq!(named_with(osu, "", &config).map(|name| name.to_lowercase()), is("osu!"), "{entry}");
            assert_eq!(named_with(r"C:\Tools\notosu!.exe", "", &config), None);
        }
    }

    #[test]
    fn a_program_in_not_games_is_never_one() {
        for exe in [
            HOLLOW,
            r"C:\Epic Games\rocketleague\RocketLeague.exe",
            r"E:\XboxGames\Forza Horizon 5\Content\x.exe",
            r"C:\Games\Celeste\Celeste.exe",
            r"C:\Bedrock\Minecraft.Windows.exe",
            r"C:\Java\bin\javaw.exe",
        ] {
            let file = exe.rsplit('\\').next().unwrap().to_uppercase();
            for entry in [file, exe.replace('\\', "/")] {
                let config = Config { games: vec![entry.clone()], not_games: vec![entry], ..Config::default() };
                assert_eq!(named_with(exe, "GLFW30", &config), None, "{exe}");
            }
        }
    }

    #[test]
    fn known_tools_are_never_games() {
        for exe in [
            r"D:\SteamLibrary\steamapps\common\wallpaper_engine\wallpaper64.exe",
            r"D:\SteamLibrary\steamapps\common\wallpaper_engine\wallpaper32.exe",
            r"D:\SteamLibrary\steamapps\common\SteamVR\bin\win64\vrmonitor.exe",
        ] {
            let config = Config { games: vec![exe.to_string()], ..Config::default() };
            assert_eq!(named_with(exe, "", &config), None, "{exe}");
        }
    }

    #[test]
    fn an_app_is_a_game_only_when_the_player_says_so() {
        let exe = r"C:\Program Files\Krita (x64)\bin\krita.exe";
        let libraries = Libraries { game_bar: vec![exe.to_string()], ..Libraries::default() };
        assert_eq!(game_of(exe, "", &libraries, None, &Config::default()), None);
        let mine = Config { games: vec!["krita.exe".to_string()], ..Config::default() };
        assert!(game_of(exe, "", &libraries, None, &mine).is_some_and(|game| game.from_games));
    }

    #[test]
    fn a_tool_is_known_by_its_path() {
        assert!(is_tool(r"C:\Steam\steamapps\common\wallpaper_engine\Wallpaper64.exe"));
        assert!(is_tool("c:/Steam/steamapps/common/SteamVR/bin/vrmonitor.exe"));
        assert!(!is_tool(HOLLOW));
    }

    #[test]
    fn a_program_of_no_source_is_no_game() {
        assert_eq!(named(r"C:\Program Files\Mozilla Firefox\firefox.exe"), None);
        assert_eq!(named("firefox.exe"), None);
        assert_eq!(named(""), None);
    }

    #[test]
    fn bedrock_is_minecraft_wherever_it_is() {
        assert_eq!(named(r"C:\Program Files\WindowsApps\Microsoft.MinecraftUWP_1\Minecraft.Windows.exe"), is("Minecraft"));
        // Game Bar knows it too, and would name it after its file.
        assert_eq!(named(r"C:\Bedrock\Minecraft.Windows.exe"), is("Minecraft"));
        assert_eq!(named("Minecraft.Windows.exe"), is("Minecraft"));
        let store = r"C:\XboxGames\Minecraft for Windows\Content\Minecraft.Windows.exe";
        assert_eq!(named(store).map(|name| name.to_lowercase()), is("minecraft for windows"));
    }

    #[test]
    fn java_is_minecraft_only_with_a_game_window() {
        let config = Config::default();
        for exe in [r"C:\Users\a\AppData\Roaming\PrismLauncher\java\bin\javaw.exe", r"C:\Java\bin\javaw.exe", r"C:\Java\bin\java.exe"] {
            for class in ["GLFW30", "LWJGL"] {
                assert_eq!(named_with(exe, class, &config), is("Minecraft"), "{exe} {class}");
            }
            // A launcher, a Java tool, anything else, also for the paths that
            // are in Game Bar's list.
            for class in ["SunAwtFrame", "ConsoleWindowClass", ""] {
                assert_eq!(named_with(exe, class, &config), None, "{exe} {class}");
            }
        }
        assert_eq!(named_with(r"C:\Other\python.exe", "GLFW30", &config), None);
    }

    #[test]
    fn java_in_the_config_or_a_store_folder_needs_no_game_window() {
        let config = Config { games: vec!["javaw.exe".to_string()], ..Config::default() };
        let java = r"C:\Java\bin\javaw.exe";
        assert_eq!(named_with(java, "SunAwtFrame", &config).map(|name| name.to_lowercase()), is("javaw"));
        assert_eq!(named_with(java, "GLFW30", &config), is("Minecraft"));
        let zomboid = r"D:\SteamLibrary\steamapps\common\Zomboid\jre\bin\javaw.exe";
        for class in ["SunAwtFrame", "GLFW30"] {
            assert_eq!(named_with(zomboid, class, &Config::default()), is("Project Zomboid"), "{class}");
        }
    }

    #[test]
    fn a_program_in_the_config_is_called_like_one_that_was_picked() {
        // Any file with a description will do.
        let exe = format!(r"{}\System32\kernel32.dll", std::env::var("SystemRoot").unwrap());
        let picked = front::name(Path::new(&exe));
        assert_ne!(picked, "kernel32.dll");
        let config = Config { games: vec![exe.clone()], ..Config::default() };
        assert_eq!(named_with(&exe, "", &config), Some(picked));

        // One that Game Bar knows keeps its name, in the config or not.
        let known = Libraries { game_bar: vec![exe.clone()], ..Libraries::default() };
        for config in [Config::default(), config] {
            assert_eq!(game_of(&exe, "", &known, None, &config).unwrap().name, "kernel32.dll");
        }
    }

    #[test]
    fn a_game_that_is_known_anyway_is_not_one_by_the_config_alone() {
        let exe = r"C:\Tools\Paint.exe";
        let config = Config { games: vec![exe.to_string()], ..Config::default() };
        let known = Libraries { game_bar: vec![exe.to_string()], ..Libraries::default() };
        assert!(game_of(exe, "", &Libraries::default(), None, &config).unwrap().from_games);
        for config in [Config::default(), config] {
            assert!(!game_of(exe, "", &known, None, &config).unwrap().from_games);
        }
    }

    #[test]
    fn discords_list_is_asked_last() {
        let programs = ["hollow_knight.exe", "bin/tunic.exe", "celeste.exe", "wallpaper64.exe", "javaw.exe"];
        let programs = programs.map(|name| format!(r#"{{"name": "{name}", "os": "win32"}}"#)).join(",");
        let list = List::parse(format!(r#"[{{"name": "From Discord", "executables": [{programs}]}}]"#).as_bytes()).unwrap();
        let named = |exe: &str, class: &str, config: &Config| game_of(exe, class, &libraries(), Some(&list), config).map(|game| game.name);
        let config = Config::default();
        let tunic = r"C:\Games\TUNIC\bin\Tunic.exe";
        assert_eq!(named(tunic, "", &config), is("From Discord"));
        assert_eq!(named(r"C:\Games\TUNIC\Tunic.exe", "", &config), None);
        assert_eq!(game_of(tunic, "", &libraries(), None, &config), None);

        // Every other source comes before it.
        assert_eq!(named(HOLLOW, "", &config), is("Hollow Knight"));
        assert_eq!(named(r"C:\Games\Celeste\Celeste.exe", "", &config), is("Celeste"));
        let mine = Config { games: vec!["tunic.exe".to_string()], ..Config::default() };
        assert_eq!(named(tunic, "", &mine), is("Tunic"));
        // The config names it, and the list would find it without.
        assert!(!game_of(tunic, "", &libraries(), Some(&list), &mine).unwrap().from_games);

        // And so does what is never a game.
        let not_mine = Config { not_games: vec!["tunic.exe".to_string()], ..Config::default() };
        assert_eq!(named(tunic, "", &not_mine), None);
        assert_eq!(named(r"C:\Tools\wallpaper64.exe", "", &config), None);
        assert_eq!(named(r"C:\Java\bin\javaw.exe", "SunAwtFrame", &config), None);
        assert_eq!(named(r"C:\Java\bin\javaw.exe", "GLFW30", &config), is("Minecraft"));
    }
}
