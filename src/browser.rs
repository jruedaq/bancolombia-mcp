//! The browsers the extension supports.

use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use clap::ValueEnum;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Browser {
    Chrome,
    Edge,
    Brave,
    Chromium,
}

impl Browser {
    pub fn name(self) -> &'static str {
        match self {
            Self::Chrome => "Google Chrome",
            Self::Edge => "Microsoft Edge",
            Self::Brave => "Brave",
            Self::Chromium => "Chromium",
        }
    }

    /// The page where unpacked extensions are loaded. Only macOS lets other
    /// programs open it: elsewhere, browsers show a new tab instead.
    pub fn extensions_page(self) -> &'static str {
        match self {
            Self::Chrome | Self::Chromium => "chrome://extensions",
            Self::Edge => "edge://extensions",
            Self::Brave => "brave://extensions",
        }
    }

    /// The browsers found on this computer.
    pub fn installed() -> Vec<Self> {
        Self::value_variants()
            .iter()
            .copied()
            .filter(|browser| browser.is_installed())
            .collect()
    }

    /// The directory where the browser looks for native messaging hosts on
    /// macOS and Linux. Windows uses the registry instead.
    pub fn native_hosts_dir(self, home: &Path) -> PathBuf {
        let data_dir = if cfg!(target_os = "macos") {
            match self {
                Self::Chrome => "Library/Application Support/Google/Chrome",
                Self::Edge => "Library/Application Support/Microsoft Edge",
                Self::Brave => "Library/Application Support/BraveSoftware/Brave-Browser",
                Self::Chromium => "Library/Application Support/Chromium",
            }
        } else {
            match self {
                Self::Chrome => ".config/google-chrome",
                Self::Edge => ".config/microsoft-edge",
                Self::Brave => ".config/BraveSoftware/Brave-Browser",
                Self::Chromium => ".config/chromium",
            }
        };
        home.join(data_dir).join("NativeMessagingHosts")
    }

    /// The registry key, under `HKEY_CURRENT_USER`, that lists native messaging
    /// hosts on Windows.
    #[cfg(windows)]
    pub fn native_hosts_key(self) -> &'static str {
        match self {
            Self::Chrome => r"Software\Google\Chrome\NativeMessagingHosts",
            Self::Edge => r"Software\Microsoft\Edge\NativeMessagingHosts",
            Self::Brave => r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts",
            Self::Chromium => r"Software\Chromium\NativeMessagingHosts",
        }
    }
}

#[cfg(target_os = "macos")]
impl Browser {
    fn app(self) -> &'static str {
        match self {
            Self::Chrome => "Google Chrome",
            Self::Edge => "Microsoft Edge",
            Self::Brave => "Brave Browser",
            Self::Chromium => "Chromium",
        }
    }

    // Leftover data directories survive uninstalling a browser, so look for the
    // application itself.
    fn is_installed(self) -> bool {
        let bundle = format!("{}.app", self.app());
        let user_apps = std::env::home_dir().map(|home| home.join("Applications"));
        [Some(PathBuf::from("/Applications")), user_apps]
            .into_iter()
            .flatten()
            .any(|apps| apps.join(&bundle).exists())
    }

    pub fn open(self, url: &str) -> io::Result<()> {
        run(Command::new("open").args(["-a", self.app(), url]))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
impl Browser {
    fn executable(self) -> Option<PathBuf> {
        let names: &[&str] = match self {
            Self::Chrome => &["google-chrome-stable", "google-chrome"],
            Self::Edge => &["microsoft-edge-stable", "microsoft-edge"],
            Self::Brave => &["brave-browser", "brave"],
            Self::Chromium => &["chromium", "chromium-browser"],
        };
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
            .find(|candidate| candidate.is_file())
    }

    fn is_installed(self) -> bool {
        self.executable().is_some()
    }

    pub fn open(self, url: &str) -> io::Result<()> {
        let executable = self.executable().ok_or(io::ErrorKind::NotFound)?;
        // The browser keeps running, so do not wait for it.
        quiet(Command::new(executable).arg(url)).spawn().map(drop)
    }
}

#[cfg(windows)]
impl Browser {
    fn executable(self) -> &'static str {
        match self {
            Self::Chrome => "chrome.exe",
            Self::Edge => "msedge.exe",
            Self::Brave => "brave.exe",
            Self::Chromium => "chromium.exe",
        }
    }

    fn is_installed(self) -> bool {
        let key = format!(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{}",
            self.executable()
        );
        windows_registry::CURRENT_USER.open(&key).is_ok()
            || windows_registry::LOCAL_MACHINE.open(&key).is_ok()
    }

    pub fn open(self, url: &str) -> io::Result<()> {
        // `start` resolves the executable through the registry. Its first
        // quoted argument is the window title.
        run(Command::new("cmd").args(["/C", "start", "", self.executable(), url]))
    }
}

/// Shows a directory in the system's file manager.
pub fn reveal(dir: &Path) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        run(Command::new("open").arg("-R").arg(dir))
    } else if cfg!(windows) {
        // Explorer reports failure even when it succeeds.
        quiet(Command::new("explorer").arg("/select,").arg(dir))
            .status()
            .map(drop)
    } else {
        run(Command::new("xdg-open").arg(dir.parent().unwrap_or(dir)))
    }
}

fn run(command: &mut Command) -> io::Result<()> {
    let status = quiet(command).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(status.to_string()))
    }
}

fn quiet(command: &mut Command) -> &mut Command {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}
