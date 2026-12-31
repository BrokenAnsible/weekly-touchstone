//! Keeps keys where the system keeps passwords, never in our own files or the log.

use std::fmt;
use std::io;

const APP: &str = "weekly-touchstone";

/// Something nobody should see. Printing it by mistake shows nothing.
#[derive(Clone, PartialEq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// Only for handing it on to whoever needs it.
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(...)")
    }
}

/// Where passwords are kept. Each system has its own.
pub trait SecretStore {
    fn save(&self, name: &str, secret: &Secret) -> io::Result<()>;
    fn find(&self, name: &str) -> io::Result<Option<Secret>>;
    /// It is fine if there is none.
    fn remove(&self, name: &str) -> io::Result<()>;

    /// Saves it and makes sure that it can be read again.
    fn save_for_sure(&self, name: &str, secret: &Secret) -> io::Result<()> {
        self.save(name, secret)?;
        match self.find(name)? {
            Some(found) if found == *secret => Ok(()),
            _ => Err(io::Error::other("the password store did not keep it")),
        }
    }
}

/// The one this system uses. On Linux that is whichever answers on the desktop's bus, such as
/// KDE Wallet or GNOME Keyring. It may ask for its password.
pub struct System;

impl System {
    fn entry(name: &str) -> io::Result<keyring::Entry> {
        keyring::Entry::new(APP, name).map_err(explain)
    }
}

impl SecretStore for System {
    fn save(&self, name: &str, secret: &Secret) -> io::Result<()> {
        Self::entry(name)?
            .set_password(secret.reveal())
            .map_err(explain)
    }

    fn find(&self, name: &str) -> io::Result<Option<Secret>> {
        match Self::entry(name)?.get_password() {
            Ok(text) => Ok(Some(Secret(text))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(explain(error)),
        }
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(explain(error)),
        }
    }
}

fn explain(error: keyring::Error) -> io::Error {
    let hint = match cfg!(target_os = "linux") {
        true => ". Is KDE Wallet or GNOME Keyring turned on?",
        false => "",
    };
    io::Error::other(format!(
        "could not use your system's password store: {error}{hint}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_never_printed() {
        assert_eq!(format!("{:?}", Secret::new("abc")), "Secret(...)");
    }

    /// Needs a real password store, so it only runs when asked to.
    #[test]
    #[ignore = "needs a password store"]
    fn the_system_keeps_a_secret() {
        let name = format!("test-{}", std::process::id());
        let secret = Secret::new("live_123-abc?x=1");
        assert_eq!(System.find(&name).unwrap(), None);
        System.save_for_sure(&name, &secret).unwrap();
        System.save_for_sure(&name, &Secret::new("other")).unwrap();
        System.remove(&name).unwrap();
        System.remove(&name).unwrap();
        assert_eq!(System.find(&name).unwrap(), None);
    }
}
