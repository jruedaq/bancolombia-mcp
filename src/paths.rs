//! Where files live on each platform.
//!
//! Every path derives from the home directory alone. The browser also starts
//! `bcol`, and graphical programs do not see the variables that a shell profile
//! sets, such as `XDG_STATE_HOME`. Honoring those could leave both processes
//! looking at different directories.

use std::{
    env,
    path::{Path, PathBuf},
};

use crate::error::{Error, Result};

#[derive(Debug, Clone)]
pub struct Paths {
    home: PathBuf,
    #[cfg(debug_assertions)]
    is_test: bool,
}

impl Paths {
    /// Debug builds use `BCOL_TEST_HOME` when set, so tests never touch the
    /// real home directory.
    pub fn discover() -> Result<Self> {
        #[cfg(debug_assertions)]
        if let Some(home) = env::var_os("BCOL_TEST_HOME") {
            return Ok(Self::for_tests(home));
        }
        env::home_dir()
            .filter(|home| !home.as_os_str().is_empty())
            .map(Self::under)
            .ok_or(Error::NoHomeDirectory)
    }

    pub fn under(home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            #[cfg(debug_assertions)]
            is_test: false,
        }
    }

    #[cfg(debug_assertions)]
    pub fn for_tests(home: impl Into<PathBuf>) -> Self {
        Self {
            is_test: true,
            ..Self::under(home)
        }
    }

    /// Whether to leave alone what is not under the home directory.
    #[cfg(debug_assertions)]
    pub fn is_test(&self) -> bool {
        self.is_test
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Holds the session. This location is not usually synced across machines.
    pub fn state_dir(&self) -> PathBuf {
        self.home.join(if cfg!(windows) {
            r"AppData\Local\bcol"
        } else {
            ".local/state/bcol"
        })
    }

    /// Holds the unpacked extension, which the browser loads from here.
    pub fn extension_dir(&self) -> PathBuf {
        self.home.join(if cfg!(windows) {
            r"AppData\Local\bcol\extension"
        } else {
            ".local/share/bcol/extension"
        })
    }
}
