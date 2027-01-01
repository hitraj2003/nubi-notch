//! Folders in which Claude or Codex already worked, from the lists they keep themselves. Only read, never written.
use std::path::{Path, PathBuf};

/// By name. Folders that are gone, whole drives and Nubi's own temporary ones are left out.
pub fn known() -> Vec<String> {
    let home = dirs::home_dir().unwrap_or_default();
    // Claude keeps this file beside its folder, unless the folder was moved.
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.clone()).join(".claude.json");
    let codex = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex")).join("config.toml");
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap_or_default();
    let mut all: Vec<String> = Vec::new();
    for folder in of_claude(&read(claude)).into_iter().chain(of_codex(&read(codex))) {
        let folder = plain(&folder);
        let path = Path::new(&folder);
        if path.parent().is_some() && path.is_absolute() && path.is_dir() && !crate::activity::own_writer(&folder) && !all.iter().any(|other| same(other, &folder)) {
            all.push(folder);
        }
    }
    all.sort_by_key(|folder| (name(folder).to_lowercase(), folder.to_lowercase()));
    all
}

pub fn same(one: &str, other: &str) -> bool {
    plain(one).to_lowercase() == plain(other).to_lowercase()
}

/// The last part, which is what people call it.
pub fn name(folder: &str) -> String {
    Path::new(folder).file_name().map_or_else(|| folder.into(), |name| name.to_string_lossy().into_owned())
}

/// One way of writing for both programs: "c:/work/" and "\\?\C:\work" become "C:\work".
fn plain(folder: &str) -> String {
    let folder = folder.replace('/', "\\");
    let folder = folder.strip_prefix(r"\\?\").unwrap_or(&folder);
    let folder = if folder.len() > 3 { folder.trim_end_matches('\\') } else { folder };
    match folder.get(..2) {
        Some(drive) if drive.ends_with(':') => format!("{}{}", drive.to_uppercase(), &folder[2..]),
        _ => folder.into(),
    }
}

fn of_claude(text: &str) -> Vec<String> {
    let file: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    file["projects"].as_object().map(|projects| projects.keys().cloned().collect()).unwrap_or_default()
}

/// Lines such as `[projects.'c:\work\shop']` or `[projects."c:\\work\\shop"]`.
fn of_codex(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let key = line.trim().strip_prefix("[projects.")?.strip_suffix(']')?;
            match key.strip_prefix('\'') {
                Some(plain) => plain.strip_suffix('\'').map(Into::into),
                None => serde_json::from_str(key).ok(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_both_programs_are_read() {
        assert_eq!(of_claude(r#"{"projects":{"C:/Work/shop":{"lastCost":1},"D:/x":{}},"other":1}"#), ["C:/Work/shop", "D:/x"]);
        assert_eq!(of_codex("model = 'a'\n[projects.'c:\\work\\shop']\ntrust_level = 'trusted'\n[projects.\"d:\\\\my x\"]\n[other]"), [r"c:\work\shop", r"d:\my x"]);
        assert!(of_claude("broken").is_empty() && of_codex("[projects.").is_empty());
    }

    #[test]
    fn one_folder_written_in_two_ways_is_one() {
        assert_eq!(plain("c:/work/shop/"), r"C:\work\shop");
        assert_eq!(plain(r"\\?\c:\Work"), r"C:\Work");
        assert!(same("c:/work/Shop", r"C:\Work\shop\") && !same(r"C:\Work", r"C:\Work\shop"));
        assert_eq!((name(r"C:\Work\shop").as_str(), name(r"C:\").as_str()), ("shop", r"C:\"));
    }

    #[test]
    fn what_this_pc_offers_exists_and_is_no_whole_drive() {
        for folder in known() {
            assert!(Path::new(&folder).is_dir() && Path::new(&folder).parent().is_some(), "{folder}");
        }
    }
}
