//! What Steam, Epic and Game Bar say about the games on this computer. All of
//! it belongs to other programs, so whatever is missing or damaged is left
//! out rather than reported.

use std::fs;
use std::path::{Path, PathBuf};

use nvr_core::tools::is_steam_tool;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW};
use windows::core::{HSTRING, Owned, PWSTR};

use crate::games::Libraries;

/// Reads all three again: games come and go while Renver runs.
pub fn read() -> Libraries {
    let steam_root = registry_string(HKEY_CURRENT_USER, &HSTRING::from(r"Software\Valve\Steam"), "SteamPath");
    let program_data = std::env::var_os("ProgramData").map(PathBuf::from);
    Libraries {
        steam: steam_root.map(|root| steam(Path::new(&root))).unwrap_or_default(),
        epic: program_data.map(|data| epic(&data.join(r"Epic\EpicGamesLauncher\Data\Manifests"))).unwrap_or_default(),
        game_bar: game_bar(r"System\GameConfigStore\Children"),
    }
}

/// The text of a file, empty when it cannot be read. Bytes that are no text
/// cost only the lines they are in.
fn text(path: &Path) -> String {
    String::from_utf8_lossy(&fs::read(path).unwrap_or_default()).into_owned()
}

/// The files in `dir` whose names end in `ending`.
fn files(dir: &Path, ending: &'static str) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).filter(move |path| path.to_string_lossy().to_lowercase().ends_with(ending))
}

/// One line of a Valve data file that holds a key and a value: `"key" "value"`.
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

/// The library folders that `libraryfolders.vdf` lists.
fn steam_folders(text: &str) -> Vec<String> {
    vdf_values(text, "path").collect()
}

/// The folder below `steamapps\common` and the name in an app manifest, if it
/// is a game's and not a tool's.
fn steam_game(text: &str) -> Option<(String, String)> {
    let first = |key| vdf_values(text, key).next().filter(|value| !value.is_empty());
    let tool = first("appid").is_some_and(|id| is_steam_tool(id.as_bytes()));
    (!tool).then_some((first("installdir")?, first("name")?))
}

/// The folder and the name in one of Epic's manifests, which are JSON, if it
/// is a game's. Only a few fields of the outermost object are needed, and they
/// are taken from however much of it is there.
fn epic_game(text: &str) -> Option<(String, String)> {
    let (mut folder, mut name, mut app, mut main_app) = (None, None, None, None);
    // The strings of `AppCategories` while it is being read, and then whether
    // "games" was one of them.
    let (mut categories, mut is_game) = (None::<Vec<String>>, None);
    let (mut depth, mut string, mut key) = (0u32, None, None);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                let Some(found) = json_string(&mut chars) else { break };
                if let Some(list) = categories.as_mut().filter(|_| depth == 2) {
                    list.push(found);
                    continue;
                }
                if depth != 1 {
                    continue;
                }
                match key.take().as_deref() {
                    Some("InstallLocation") => folder = Some(found),
                    Some("DisplayName") => name = Some(found),
                    Some("AppName") => app = Some(found),
                    Some("MainGameAppName") => main_app = Some(found),
                    Some(_) => {}
                    None => string = Some(found),
                }
            }
            ':' if depth == 1 => key = string.take(),
            '{' | '[' => {
                if c == '[' && depth == 1 && key.as_deref() == Some("AppCategories") {
                    categories = Some(Vec::new());
                }
                (depth, key) = (depth + 1, None);
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                if depth == 1
                    && let Some(list) = categories.take()
                {
                    is_game = Some(list.iter().any(|category| category == "games"));
                }
            }
            ',' => key = None,
            _ => {}
        }
    }
    let full = |value: Option<String>| value.filter(|value| !value.is_empty());
    // An add-on has a manifest of its own, which may name the game's folder,
    // and Unreal Engine one like a game's.
    let add_on = full(main_app).zip(app).is_some_and(|(main, app)| main != app);
    if add_on || is_game == Some(false) {
        return None;
    }
    Some((full(folder)?, full(name)?))
}

/// The rest of a JSON string whose opening quote has been read. `None` when
/// the text ends inside it.
fn json_string(chars: &mut std::str::Chars) -> Option<String> {
    // In UTF-16, as `\u` gives the two halves of a character one at a time.
    let mut units = Vec::new();
    loop {
        let c = match chars.next()? {
            '"' => return Some(String::from_utf16_lossy(&units)),
            '\\' => match chars.next()? {
                'u' => {
                    let digits: String = chars.by_ref().take(4).collect();
                    units.push(u16::from_str_radix(&digits, 16).ok()?);
                    continue;
                }
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'b' => '\u{8}',
                'f' => '\u{c}',
                other => other,
            },
            other => other,
        };
        units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
    }
}

/// The games of the Steam in `root`, in all its libraries.
fn steam(root: &Path) -> Vec<(String, String)> {
    let mut libraries = vec![root.to_path_buf()];
    libraries.extend(steam_folders(&text(&root.join(r"steamapps\libraryfolders.vdf"))).into_iter().map(PathBuf::from));
    // The list names Steam's own folder too, spelled another way than the
    // registry does.
    let spelled = |path: &PathBuf| path.to_string_lossy().replace('/', "\\").to_lowercase();
    let mut seen = Vec::new();
    libraries.retain(|library| {
        let new = !seen.contains(&spelled(library));
        seen.push(spelled(library));
        new
    });
    libraries
        .iter()
        .map(|library| library.join("steamapps"))
        .flat_map(|apps| {
            files(&apps, ".acf").filter_map(move |manifest| {
                let file = manifest.file_name()?.to_string_lossy().to_lowercase();
                let (folder, name) = steam_game(&text(&manifest)).filter(|_| file.starts_with("appmanifest_"))?;
                Some((apps.join("common").join(folder).to_string_lossy().into_owned(), name))
            })
        })
        .collect()
}

/// The games in Epic's folder of manifests.
fn epic(manifests: &Path) -> Vec<(String, String)> {
    files(manifests, ".item").filter_map(|manifest| epic_game(&text(&manifest))).collect()
}

/// The programs in Game Bar's list, which lies at `key` of the current user.
fn game_bar(key: &str) -> Vec<String> {
    let mut list = HKEY::default();
    // SAFETY: the key is written only on success, and is then closed when
    // dropped.
    let opened = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), None, KEY_READ, &mut list) };
    if opened.is_err() {
        return Vec::new();
    }
    // SAFETY: the key is open and no one else closes it.
    let list = unsafe { Owned::new(list) };
    let mut found = Vec::new();
    // The longest name of a key Windows allows, and its end.
    let mut child = [0u16; 256];
    for index in 0.. {
        let mut len = child.len() as u32;
        // SAFETY: the key is open, and `len` is the size of `child`.
        let next = unsafe { RegEnumKeyExW(*list, index, Some(PWSTR(child.as_mut_ptr())), &mut len, None, None, None, None) };
        if next.is_err() {
            break;
        }
        let child = HSTRING::from_wide(&child[..len as usize]);
        found.extend(registry_string(*list, &child, "MatchedExeFullPath"));
    }
    found
}

/// A string in the registry, if it is there and is one.
fn registry_string(key: HKEY, subkey: &HSTRING, value: &str) -> Option<String> {
    let value = HSTRING::from(value);
    let mut size = 0u32;
    // SAFETY: with no buffer, only the size in bytes is written.
    unsafe { RegGetValueW(key, subkey, &value, RRF_RT_REG_SZ, None, None, Some(&mut size)) }.ok().ok()?;
    let mut data = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: the buffer is at least as large as `size` says; a value that has
    // grown since is answered with an error.
    unsafe { RegGetValueW(key, subkey, &value, RRF_RT_REG_SZ, None, Some(data.as_mut_ptr().cast()), Some(&mut size)) }.ok().ok()?;
    let len = data.iter().position(|&unit| unit == 0).unwrap_or(data.len());
    Some(String::from_utf16_lossy(&data[..len]))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteTreeW, RegSetKeyValueW};
    use windows::core::HSTRING;

    use super::{epic, epic_game, game_bar, read, steam, steam_folders, steam_game};

    const FOLDERS: &str = r#""libraryfolders"
{
    "0"
    {
        "path"      "C:\\Program Files (x86)\\Steam"
        "apps"
        {
            "228980"        "1"
        }
    }
    "1"
    {
        "path"      "D:\\SteamLibrary"
    }
}
"#;

    const MANIFEST: &str = r#""AppState"
{
    "appid"     "367520"
    "name"      "Hollow Knight"
    "installdir"        "Hollow Knight"
    "UserConfig"
    {
        "name"      "something else"
    }
}
"#;

    const ITEM: &str = r#"{
    "FormatVersion": 0,
    "bIsApplication": true,
    "AppCategories": ["public", "games", "}"],
    "Nested": { "DisplayName": "not this one", "InstallLocation": "C:\\nor this" },
    "DisplayName": "Pok\u00e9 \"Rocket\" \ud83d\ude80",
    "InstallSize": 12,
    "InstallLocation": "C:\\Epic Games/rocketleague",
    "AppName": "Sugar"
}
"#;

    fn pair(folder: &str, name: &str) -> (String, String) {
        (folder.to_string(), name.to_string())
    }

    /// An empty folder of its own, for files made up by a test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("renver-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `text` up to the middle of `at`.
    fn cut<'a>(text: &'a str, at: &str) -> &'a str {
        &text[..text.find(at).unwrap() + at.len() / 2]
    }

    #[test]
    fn steam_files_are_read_also_when_cut_off() {
        assert_eq!(steam_folders(FOLDERS), [r"C:\Program Files (x86)\Steam", r"D:\SteamLibrary"]);
        assert_eq!(steam_folders(cut(FOLDERS, "SteamLibrary")), [r"C:\Program Files (x86)\Steam"]);
        assert_eq!(steam_game(MANIFEST), Some(pair("Hollow Knight", "Hollow Knight")));
        assert_eq!(steam_game(cut(MANIFEST, "something else")), Some(pair("Hollow Knight", "Hollow Knight")));
        assert_eq!(steam_game(cut(MANIFEST, "installdir")), None);
        // Without a folder all of `common` would be this game.
        assert_eq!(steam_game("\"name\" \"x\"\n\"installdir\" \"\""), None);
        assert_eq!(steam_game(""), None);
        // Wallpaper Engine is a tool.
        assert_eq!(steam_game(&MANIFEST.replace("367520", "431960")), None);
    }

    #[test]
    fn an_epic_manifest_is_read_also_when_cut_off() {
        let game = Some(pair(r"C:\Epic Games/rocketleague", "Pok\u{e9} \"Rocket\" \u{1f680}"));
        assert_eq!(epic_game(ITEM), game);
        assert_eq!(epic_game(cut(ITEM, "Sugar")), game);
        assert_eq!(epic_game(cut(ITEM, "rocketleague")), None);
        for end in 0..ITEM.len() {
            if ITEM.is_char_boundary(end) {
                epic_game(&ITEM[..end]);
            }
        }
        assert_eq!(epic_game(r#"{"DisplayName": "x", "InstallLocation": ""}"#), None);
        assert_eq!(epic_game("}]}\\\"\\u"), None);
    }

    /// A manifest of a program in Unreal Engine's folder, with `rest` added.
    fn manifest(name: &str, rest: &str) -> String {
        format!(r#"{{"DisplayName": "{name}", "InstallLocation": "C:\\Epic Games\\UE_5", {rest}}}"#)
    }

    fn named(text: &str) -> Option<String> {
        epic_game(text).map(|(_, name)| name)
    }

    #[test]
    fn an_epic_add_on_is_not_a_game() {
        let base = manifest("Base", r#""AppName": "base", "MainGameAppName": "base""#);
        let add_on = manifest("Add-on", r#""AppName": "extra", "MainGameAppName": "base", "bIsApplication": true"#);
        assert_eq!(named(&base), Some("Base".to_string()));
        assert_eq!(named(&add_on), None);
        // What is not said does not make an add-on.
        for rest in [r#""AppName": "x""#, r#""MainGameAppName": "x""#, r#""AppName": "x", "MainGameAppName": """#] {
            assert_eq!(named(&manifest("Base", rest)), Some("Base".to_string()), "{rest}");
        }
        assert_eq!(named(cut(&add_on, "bIsApplication")), None);
        assert_eq!(named(cut(&add_on, "MainGameAppName")), Some("Add-on".to_string()));
        let dir = scratch("add-on");
        fs::write(dir.join("a.item"), add_on).unwrap();
        fs::write(dir.join("b.item"), base).unwrap();
        assert_eq!(epic(&dir), [pair(r"C:\Epic Games\UE_5", "Base")]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_epic_does_not_file_under_games_is_not_one() {
        let listed = |categories: &str| named(&manifest("x", &format!(r#""AppCategories": {categories}"#)));
        assert_eq!(listed(r#"["public", "games", "applications"]"#), Some("x".to_string()));
        for categories in [r#"["public", "engines"]"#, "[]", r#"["engines", {"a": "games"}]"#] {
            assert_eq!(listed(categories), None, "{categories}");
        }
        // Without a whole list there is nothing to go by.
        assert_eq!(named(&manifest("x", r#""AppName": "x""#)), Some("x".to_string()));
        let engine = manifest("x", r#""AppCategories": ["public", "engines"]"#);
        assert_eq!(named(cut(&engine, "engines")), Some("x".to_string()));
    }

    #[test]
    fn the_games_of_every_steam_library_are_read() {
        let dir = scratch("steam");
        let (root, second) = (dir.join("Steam"), dir.join("second"));
        fs::create_dir_all(root.join("steamapps")).unwrap();
        fs::create_dir_all(second.join("steamapps")).unwrap();
        let listed = |path: &str| format!("\"path\" \"{}\"\n", path.replace('\\', "\\\\"));
        // Steam lists its own folder too, spelled another way.
        let again = root.to_str().unwrap().replace('\\', "/").to_uppercase();
        let folders = listed(&again) + &listed(second.to_str().unwrap()) + &listed(r"Z:\gone");
        fs::write(root.join("steamapps/libraryfolders.vdf"), folders).unwrap();
        fs::write(root.join("steamapps/appmanifest_1.acf"), "\"name\" \"One\"\n\"installdir\" \"one\"").unwrap();
        fs::write(second.join("steamapps/appmanifest_2.acf"), "\"name\" \"Two\"\n\"installdir\" \"two\"").unwrap();
        fs::write(second.join("steamapps/appmanifest_3.acf"), [0xff, 0x00, b'"']).unwrap();
        fs::write(second.join("steamapps/other.acf"), "\"name\" \"No\"\n\"installdir\" \"no\"").unwrap();
        let mut found = steam(&root);
        found.sort_by(|a, b| a.1.cmp(&b.1));
        let common = |library: &PathBuf, game: &str| library.join("steamapps").join("common").join(game).to_str().unwrap().to_string();
        assert_eq!(found, [(common(&root, "one"), "One".to_string()), (common(&second, "two"), "Two".to_string())]);
        assert_eq!(steam(&dir.join("none")), []);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn epic_manifests_are_read_from_their_folder() {
        let dir = scratch("epic");
        fs::write(dir.join("a.item"), ITEM).unwrap();
        fs::write(dir.join("b.item"), "{").unwrap();
        fs::write(dir.join("c.txt"), ITEM).unwrap();
        assert_eq!(epic(&dir).len(), 1);
        assert_eq!(epic(&dir.join("none")), []);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_paths_in_game_bars_list_are_read() {
        let key = format!(r"Software\RenverTest{}", std::process::id());
        let set = |child: &str, value: &str, data: &str| {
            let data: Vec<u16> = data.encode_utf16().chain([0]).collect();
            let subkey = HSTRING::from(format!(r"{key}\{child}"));
            // SAFETY: the data is as long as it is said to be.
            unsafe {
                RegSetKeyValueW(HKEY_CURRENT_USER, &subkey, &HSTRING::from(value), REG_SZ.0, Some(data.as_ptr().cast()), 2 * data.len() as u32)
            }
            .ok()
            .unwrap();
        };
        set("first", "MatchedExeFullPath", r"C:\Games\Céleste\Celeste.exe");
        set("second", "Other", "x");
        set("third", "MatchedExeFullPath", r"D:\b.exe");
        let mut found = game_bar(&key);
        found.sort();
        // SAFETY: deletes only the key made above.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&key)) }.ok().unwrap();
        assert_eq!(found, [r"C:\Games\Céleste\Celeste.exe", r"D:\b.exe"]);
        assert_eq!(game_bar(&key), Vec::<String>::new());
    }

    #[test]
    fn a_computer_without_the_stores_is_no_error() {
        // The test prefix of Wine has none of them.
        read();
    }
}
