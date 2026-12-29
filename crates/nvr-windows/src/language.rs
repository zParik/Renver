//! The language that Windows shows its own menus in.

use nvr_core::lang::Lang;
use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
use windows::core::PWSTR;

/// The first language of the user's Windows. English when it names none that
/// has a file, or does not say.
pub fn system() -> Lang {
    first_name().and_then(|name| Lang::from_locale(&name)).unwrap_or(Lang::En)
}

/// The name of the first language in the user's list, such as `de-DE`.
fn first_name() -> Option<String> {
    let (mut count, mut length) = (0, 0);
    // Without a buffer, the call says how long one has to be.
    unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut length) }.ok()?;
    let mut names = vec![0u16; length as usize];
    unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, Some(PWSTR(names.as_mut_ptr())), &mut length) }.ok()?;
    // Each name ends in a zero, and one more follows the last.
    let first = names.split(|&unit| unit == 0).next().filter(|name| !name.is_empty())?;
    Some(String::from_utf16_lossy(first))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_names_a_language() {
        assert!(Lang::ALL.contains(&system()));
        // English also stands in for a lookup that fails, so the name itself
        // is looked at.
        assert!(first_name().is_some_and(|name| name.len() >= 2 && name.is_ascii()));
    }
}
