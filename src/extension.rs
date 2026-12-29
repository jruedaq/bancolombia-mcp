//! Installs the browser extension and connects the browser to `bcol`.
//!
//! The connection is a "native messaging host": a small file that tells the
//! browser which program an extension is allowed to start.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use clap::ValueEnum as _;
use serde_json::json;

use crate::{
    browser::Browser,
    error::{Error, Result},
    paths::Paths,
};

/// Name the extension uses to reach `bcol`.
pub const HOST_NAME: &str = "io.github.jruedaq.bcol";

/// Derived from the `key` in the extension's manifest, so it is the same on
/// every computer.
pub const EXTENSION_ID: &str = "dfgjgbffdenaijbnoidlnjpcmcdjlaol";

const FILES: &[(&str, &[u8])] = &[
    (
        "manifest.json",
        include_bytes!("../extension/manifest.json"),
    ),
    (
        "background.js",
        include_bytes!("../extension/background.js"),
    ),
    ("login.js", include_bytes!("../extension/login.js")),
    ("icon-16.png", include_bytes!("../extension/icon-16.png")),
    ("icon-32.png", include_bytes!("../extension/icon-32.png")),
    ("icon-48.png", include_bytes!("../extension/icon-48.png")),
    ("icon-128.png", include_bytes!("../extension/icon-128.png")),
];

/// The origin the browser reports when the extension starts `bcol`.
pub fn origin() -> String {
    format!("chrome-extension://{EXTENSION_ID}/")
}

/// Writes the extension's files and reports whether any of them changed.
pub fn write_files(paths: &Paths) -> Result<bool> {
    let dir = paths.extension_dir();
    let mut changed = false;
    for (name, contents) in FILES {
        let path = dir.join(name);
        if fs::read(&path).is_ok_and(|current| current == *contents) {
            continue;
        }
        write(&path, contents)?;
        changed = true;
    }
    Ok(changed)
}

/// Allows the extension to start `program` from `browser`, and only from it:
/// `bcol login` needs to know which browser to open.
pub fn connect(paths: &Paths, browser: Browser, program: &Path) -> Result<()> {
    let manifest = json!({
        "name": HOST_NAME,
        "description": "Connects the bcol command with the browser",
        "path": program,
        "type": "stdio",
        "allowed_origins": [origin()],
    });
    if let Some(previous) = connected_browser(paths).filter(|&previous| previous != browser) {
        disconnect(paths, previous)?;
    }
    let path = host_manifest(paths, browser);
    write(&path, format!("{manifest:#}\n").as_bytes())?;
    #[cfg(windows)]
    windows_registry::CURRENT_USER
        .create(host_key(browser))
        .and_then(|key| key.set_string("", path.to_string_lossy()))
        .map_err(|error| Error::Registry(error.to_string()))?;
    Ok(())
}

/// The browser that can start `bcol`, if any.
pub fn connected_browser(paths: &Paths) -> Option<Browser> {
    Browser::value_variants()
        .iter()
        .copied()
        .find(|&browser| host_manifest(paths, browser).exists())
}

fn disconnect(paths: &Paths, browser: Browser) -> Result<()> {
    #[cfg(windows)]
    windows_registry::CURRENT_USER
        .remove_tree(host_key(browser))
        .map_err(|error| Error::Registry(error.to_string()))?;
    let path = host_manifest(paths, browser);
    fs::remove_file(&path).map_err(|source| Error::File { path, source })
}

/// Undoes [`write_files`] and [`connect`]. Reports whether there was anything
/// to remove.
pub fn remove(paths: &Paths) -> Result<bool> {
    let browser = connected_browser(paths);
    if let Some(browser) = browser {
        disconnect(paths, browser)?;
    }
    let dir = paths.extension_dir();
    match fs::remove_dir_all(&dir) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(browser.is_some()),
        Err(source) => Err(Error::File { path: dir, source }),
    }
}

fn host_manifest(paths: &Paths, browser: Browser) -> PathBuf {
    if cfg!(windows) {
        // The registry points here, so each browser needs its own file name.
        let name = format!("{HOST_NAME}.{browser:?}.json").to_lowercase();
        paths.state_dir().join(name)
    } else {
        browser
            .native_hosts_dir(paths.home())
            .join(format!("{HOST_NAME}.json"))
    }
}

#[cfg(windows)]
fn host_key(browser: Browser) -> String {
    format!(r"{}\{HOST_NAME}", browser.native_hosts_key())
}

fn write(path: &Path, contents: &[u8]) -> Result<()> {
    let result = path
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(path, contents));
    result.map_err(|source| Error::File {
        path: path.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn paths() -> (tempfile::TempDir, Paths) {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::under(home.path());
        (home, paths)
    }

    fn extension_manifest() -> Value {
        serde_json::from_slice(FILES[0].1).unwrap()
    }

    #[test]
    fn ships_every_file_the_manifest_mentions() {
        let manifest = extension_manifest();
        let icons = manifest["icons"].as_object().unwrap().values();
        let worker = &manifest["background"]["service_worker"];
        for file in icons.chain([worker]) {
            let file = file.as_str().unwrap();
            assert!(FILES.iter().any(|(name, _)| *name == file), "{file}");
        }
    }

    #[test]
    fn extension_and_crate_share_version_and_host_name() {
        let script = std::str::from_utf8(FILES[1].1).unwrap();

        assert_eq!(extension_manifest()["version"], env!("CARGO_PKG_VERSION"));
        assert!(script.contains(&format!("NATIVE_HOST = \"{HOST_NAME}\"")));
    }

    #[test]
    fn writes_only_what_changed() {
        let (_home, paths) = paths();
        let script = paths.extension_dir().join("background.js");

        assert!(write_files(&paths).unwrap());
        assert!(!write_files(&paths).unwrap());

        fs::write(&script, "outdated").unwrap();
        assert!(write_files(&paths).unwrap());
        assert_eq!(fs::read(&script).unwrap(), FILES[1].1);
    }

    #[cfg_attr(windows, ignore = "writes to the real registry")]
    #[test]
    fn connects_one_browser_at_a_time() {
        let (_home, paths) = paths();
        write_files(&paths).unwrap();
        assert_eq!(connected_browser(&paths), None);

        let program = Path::new("/opt/bcol");
        for browser in [Browser::Chrome, Browser::Edge, Browser::Edge] {
            connect(&paths, browser, program).unwrap();
            assert_eq!(connected_browser(&paths), Some(browser));
        }

        let manifest = fs::read(host_manifest(&paths, Browser::Edge)).unwrap();
        let manifest: Value = serde_json::from_slice(&manifest).unwrap();
        assert_eq!(manifest["name"], HOST_NAME);
        assert_eq!(manifest["path"], "/opt/bcol");
        assert_eq!(manifest["allowed_origins"], json!([origin()]));

        assert!(remove(&paths).unwrap());
        assert_eq!(connected_browser(&paths), None);
        assert!(!paths.extension_dir().exists());
        assert!(!remove(&paths).unwrap());
    }
}
