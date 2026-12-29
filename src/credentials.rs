//! The customer's username and password at the bank.
//!
//! They are only kept in the keychain of macOS. They leave it to fill in the
//! bank's login page and nothing else, each time with the customer's approval:
//! see [`native_host`](crate::native_host).

use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};

use crate::{
    error::{Error, Result},
    paths::Paths,
};

/// `Debug` never shows them.
#[derive(Debug, Clone)]
pub struct Credentials {
    username: SecretString,
    password: SecretString,
}

impl Credentials {
    pub fn new(username: impl Into<SecretString>, password: impl Into<SecretString>) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
        }
    }

    pub fn username(&self) -> &str {
        self.username.expose_secret()
    }

    pub fn password(&self) -> &str {
        self.password.expose_secret()
    }
}

/// Plain-text form of [`Credentials`]. The username goes along with the password
/// because the keychain shows everything else to any program.
#[derive(Serialize, Deserialize)]
struct StoredCredentials {
    username: String,
    password: String,
}

/// Keeps the [`Credentials`].
#[derive(Debug, Clone)]
pub struct Keychain {
    /// Stands in for the real one, which tests never touch.
    #[cfg(debug_assertions)]
    fake: Option<fake::Keychain>,
}

impl Keychain {
    #[cfg_attr(not(debug_assertions), expect(unused_variables))]
    pub fn open(paths: &Paths) -> Self {
        Self {
            #[cfg(debug_assertions)]
            fake: paths.is_test().then(|| fake::Keychain::at(paths.home())),
        }
    }

    /// Replaces the credentials that were there, if any.
    pub fn save(&self, credentials: &Credentials) -> Result<()> {
        let stored = StoredCredentials {
            username: credentials.username().to_owned(),
            password: credentials.password().to_owned(),
        };
        let secret = serde_json::to_vec(&stored).expect("credentials always serialize");
        #[cfg(debug_assertions)]
        if let Some(fake) = &self.fake {
            return fake.save(&secret);
        }
        system::save(&secret)
    }

    /// Whether there are credentials. The customer does not have to approve this.
    pub fn has_credentials(&self) -> Result<bool> {
        #[cfg(debug_assertions)]
        if let Some(fake) = &self.fake {
            return Ok(fake.exists());
        }
        system::exists()
    }

    /// Returns the credentials if there are any and the customer approves.
    pub fn unlock(&self) -> Result<Option<Credentials>> {
        if !self.has_credentials()? {
            return Ok(None);
        }
        let Some(secret) = self.read_with_approval()? else {
            return Ok(None);
        };
        // The original error could quote the password.
        let StoredCredentials { username, password } = serde_json::from_slice(&secret)
            .map_err(|_| Error::Keychain("its contents are damaged".to_owned()))?;
        Ok(Some(Credentials::new(username, password)))
    }

    fn read_with_approval(&self) -> Result<Option<Vec<u8>>> {
        #[cfg(debug_assertions)]
        if let Some(fake) = &self.fake {
            return fake.read_with_approval();
        }
        system::read_with_approval()
    }

    /// Reports whether there was anything to delete.
    pub fn delete(&self) -> Result<bool> {
        #[cfg(debug_assertions)]
        if let Some(fake) = &self.fake {
            return fake.delete();
        }
        system::delete()
    }
}

/// Asks for the credentials in the terminal, where the password is not shown.
/// There are none if nobody can type them here, or if the customer prefers not
/// to save them.
#[cfg(target_os = "macos")]
pub fn prompt() -> Result<Option<Credentials>> {
    use std::io::{self, IsTerminal as _, Write as _};

    if !io::stdin().is_terminal() {
        return Ok(None);
    }
    print!(
        "Type your username and password of the bank. bcol keeps them in the keychain \
         of this Mac, and only uses them to log in when you approve it.\n\
         To type them on the bank's page instead, press Enter.\n\n\
         Username: "
    );
    io::stdout().flush()?;
    let mut username = String::new();
    io::stdin().read_line(&mut username)?;
    let username = username.trim();
    if username.is_empty() {
        return Ok(None);
    }
    let password = rpassword::prompt_password("Password (it stays hidden): ")?;
    Ok((!password.is_empty()).then(|| Credentials::new(username, password)))
}

/// `bcol` cannot keep them on this system yet.
#[cfg(not(target_os = "macos"))]
pub fn prompt() -> Result<Option<Credentials>> {
    Ok(None)
}

/// The login keychain. macOS warns the customer if a program other than `bcol`
/// tries to read what `bcol` keeps there.
#[cfg(target_os = "macos")]
mod system {
    use security_framework::{
        base,
        item::{ItemClass, ItemSearchOptions},
        passwords::{
            PasswordOptions, delete_generic_password, generic_password, set_generic_password,
        },
    };

    use crate::{
        approval,
        error::{Error, Result},
        extension::HOST_NAME,
    };

    const ACCOUNT: &str = "bank login";

    /// `errSecItemNotFound`.
    const NOT_FOUND: i32 = -25300;

    pub fn save(secret: &[u8]) -> Result<()> {
        set_generic_password(HOST_NAME, ACCOUNT, secret).map_err(failure)
    }

    pub fn exists() -> Result<bool> {
        let found = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(HOST_NAME)
            .account(ACCOUNT)
            .load_attributes(true)
            .search();
        found_or_not(found.map(drop))
    }

    pub fn read_with_approval() -> Result<Option<Vec<u8>>> {
        if !approval::ask("log in to the bank with your saved password") {
            return Ok(None);
        }
        let options = PasswordOptions::new_generic_password(HOST_NAME, ACCOUNT);
        generic_password(options).map(Some).map_err(failure)
    }

    pub fn delete() -> Result<bool> {
        found_or_not(delete_generic_password(HOST_NAME, ACCOUNT))
    }

    fn found_or_not(result: base::Result<()>) -> Result<bool> {
        match result {
            Ok(()) => Ok(true),
            Err(error) if error.code() == NOT_FOUND => Ok(false),
            Err(error) => Err(failure(error)),
        }
    }

    fn failure(error: base::Error) -> Error {
        Error::Keychain(error.to_string())
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use crate::error::{Error, Result};

    pub fn save(_: &[u8]) -> Result<()> {
        let cause = "bcol only supports the one of macOS for now";
        Err(Error::Keychain(cause.to_owned()))
    }

    pub fn exists() -> Result<bool> {
        Ok(false)
    }

    pub fn read_with_approval() -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    pub fn delete() -> Result<bool> {
        Ok(false)
    }
}

/// A file for tests, which are debug builds. Nobody approves anything if there
/// is another one called `declined`.
#[cfg(debug_assertions)]
mod fake {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use crate::error::{Error, Result};

    #[derive(Debug, Clone)]
    pub struct Keychain {
        file: PathBuf,
    }

    impl Keychain {
        pub fn at(home: &Path) -> Self {
            Self {
                file: home.join("fake-keychain"),
            }
        }

        pub fn save(&self, secret: &[u8]) -> Result<()> {
            fs::write(&self.file, secret).map_err(Error::Output)
        }

        pub fn exists(&self) -> bool {
            self.file.exists()
        }

        pub fn read_with_approval(&self) -> Result<Option<Vec<u8>>> {
            if self.file.with_file_name("declined").exists() {
                return Ok(None);
            }
            fs::read(&self.file).map(Some).map_err(Error::Output)
        }

        pub fn delete(&self) -> Result<bool> {
            Ok(fs::remove_file(&self.file).is_ok())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keychain() -> (tempfile::TempDir, Keychain) {
        let home = tempfile::tempdir().unwrap();
        let keychain = Keychain::open(&Paths::for_tests(home.path()));
        (home, keychain)
    }

    #[test]
    fn keeps_the_last_credentials_until_they_are_deleted() {
        let (_home, keychain) = keychain();
        assert!(!keychain.has_credentials().unwrap());
        assert!(keychain.unlock().unwrap().is_none());

        keychain.save(&Credentials::new("fake", "0000")).unwrap();
        keychain.save(&Credentials::new("fäke", "9\"87")).unwrap();

        assert!(keychain.has_credentials().unwrap());
        let found = keychain.unlock().unwrap().unwrap();
        assert_eq!((found.username(), found.password()), ("fäke", "9\"87"));
        assert!(keychain.delete().unwrap());
        assert!(!keychain.has_credentials().unwrap());
        assert!(!keychain.delete().unwrap());
    }

    #[test]
    fn debug_output_and_errors_hide_the_credentials() {
        let (home, keychain) = keychain();
        let output = format!("{:?}", Credentials::new("fake-user", "fake-password"));
        assert!(!output.contains("fake"), "{output}");

        std::fs::write(home.path().join("fake-keychain"), r#"{"password": 9876}"#).unwrap();
        let error = keychain.unlock().unwrap_err();

        let output = format!("{error} {error:?}");
        assert!(!output.contains("9876"), "{output}");
    }
}
