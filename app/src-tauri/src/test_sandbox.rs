//! Desktop e2e isolation. Fake credentials persist across fixture app restarts.

use keyring::{Error, Result, credential::CredentialApi};
use std::any::Any;
use std::io;
use std::path::PathBuf;

pub(crate) fn root() -> Option<PathBuf> {
    std::env::var_os("HEARTH_E2E_FIXTURE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn credential(user: &str) -> Option<keyring::Entry> {
    let dir = root()?.join("credentials");
    Some(keyring::Entry::new_with_credential(Box::new(FileCredential(dir.join(user)))))
}

struct FileCredential(PathBuf);

impl CredentialApi for FileCredential {
    fn set_secret(&self, password: &[u8]) -> Result<()> {
        std::fs::create_dir_all(self.0.parent().expect("credential directory")).map_err(io_error)?;
        std::fs::write(&self.0, password).map_err(io_error)
    }

    fn get_secret(&self) -> Result<Vec<u8>> {
        std::fs::read(&self.0).map_err(io_error)
    }

    fn delete_credential(&self) -> Result<()> {
        std::fs::remove_file(&self.0).map_err(io_error)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn io_error(error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::NotFound {
        Error::NoEntry
    } else {
        Error::PlatformFailure(Box::new(error))
    }
}
