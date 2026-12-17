//! Provider API keys and their storage in the macOS Keychain (ADR-0021).
//!
//! A key enters the core once, as an [`ApiKey`], when the user saves it, and
//! is written directly to the [`SecretStore`]. No value of this module can
//! be serialized, printed, or formatted with the key in it, and errors never
//! contain the key.

use std::fmt;

/// The most bytes of an API key. Provider keys are a few hundred bytes at
/// most.
pub const MAX_KEY_BYTES: usize = 512;

/// A provider API key.
///
/// It cannot be cloned, serialized, or displayed, and its `Debug` output is
/// redacted. Its bytes are overwritten when it is dropped. Copies made
/// outside this type (the IPC message that carried it, and the Keychain
/// framework's buffers) cannot be cleared from here.
pub struct ApiKey(Vec<u8>);

impl ApiKey {
    /// Accepts a key that the user entered. Surrounding whitespace, such as
    /// a line break copied with it, is removed. The key must be 1 to
    /// [`MAX_KEY_BYTES`] visible ASCII characters without spaces, because it
    /// is sent in an HTTP header. The input is cleared in every case.
    pub fn parse(input: String) -> Result<Self, KeyError> {
        let bytes = input.into_bytes();
        let start = bytes.iter().position(|b| !b.is_ascii_whitespace());
        let end = bytes.iter().rposition(|b| !b.is_ascii_whitespace());
        let (start, end) = match (start, end) {
            (Some(start), Some(end)) => (start, end + 1),
            _ => {
                wipe(bytes);
                return Err(KeyError::Empty);
            }
        };
        let key = &bytes[start..end];
        let error = if key.len() > MAX_KEY_BYTES {
            Some(KeyError::TooLong)
        } else if !key.iter().all(|b| b.is_ascii_graphic()) {
            Some(KeyError::InvalidCharacters)
        } else {
            None
        };
        if let Some(error) = error {
            wipe(bytes);
            return Err(error);
        }
        if start == 0 && end == bytes.len() {
            return Ok(Self(bytes));
        }
        let key = Self(key.to_vec());
        wipe(bytes);
        Ok(key)
    }

    /// A key read back from the store. It is not checked again.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn from_stored(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// The key's bytes, for the store and for provider adapters only.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for ApiKey {
    fn drop(&mut self) {
        wipe_in_place(&mut self.0);
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(<redacted>)")
    }
}

/// Overwrites a buffer that held a secret and drops it.
fn wipe(mut bytes: Vec<u8>) {
    wipe_in_place(&mut bytes);
}

fn wipe_in_place(bytes: &mut Vec<u8>) {
    // Also clears spare capacity left by earlier contents.
    bytes.resize(bytes.capacity(), 0);
    bytes.fill(0);
    // Keeps the compiler from removing the writes as dead stores.
    std::hint::black_box(&bytes);
}

/// Why an entered key was refused. The messages never contain the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("Enter an API key.")]
    Empty,
    #[error("The API key can be at most {MAX_KEY_BYTES} characters long.")]
    TooLong,
    #[error("The API key can only contain letters, digits, and punctuation, without spaces.")]
    InvalidCharacters,
}

/// A failed Keychain operation. It carries only the operating system's
/// status code, never a key or an account's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreFailure {
    /// The `OSStatus` of the Keychain call, if there was one.
    pub code: Option<i32>,
}

impl fmt::Display for StoreFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Some(code) => write!(f, "Keychain error {code}"),
            None => f.write_str("secure key storage is not available on this system"),
        }
    }
}

/// Where API keys are kept, one per account. The application uses the
/// provider identifier as the account.
///
/// Implementations must not cache keys: after [`SecretStore::delete`], the
/// key is gone for every later call.
pub trait SecretStore: Send {
    /// Saves a key, replacing an existing one.
    fn save(&self, account: &str, key: &ApiKey) -> Result<(), StoreFailure>;
    /// Reads a key. Used by provider adapters (#18); no command returns it.
    #[allow(dead_code)]
    fn load(&self, account: &str) -> Result<Option<ApiKey>, StoreFailure>;
    /// Whether a key is stored, without reading it.
    fn contains(&self, account: &str) -> Result<bool, StoreFailure>;
    /// Deletes a key. Returns whether there was one.
    fn delete(&self, account: &str) -> Result<bool, StoreFailure>;
}

/// The login keychain of the current macOS user. Keys are generic password
/// items with the bundle identifier as their service and the provider
/// identifier as their account.
#[cfg(target_os = "macos")]
pub struct KeychainStore {
    service: String,
}

#[cfg(target_os = "macos")]
mod keychain {
    use security_framework::item::{ItemClass, ItemSearchOptions};
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password_options, generic_password,
        set_generic_password_options,
    };

    use super::{ApiKey, KeychainStore, SecretStore, StoreFailure};

    /// `errSecItemNotFound`.
    const ITEM_NOT_FOUND: i32 = -25300;

    fn failure(error: security_framework::base::Error) -> StoreFailure {
        StoreFailure {
            code: Some(error.code()),
        }
    }

    impl KeychainStore {
        /// A store for the application with this bundle identifier.
        pub fn new(service: &str) -> Self {
            Self {
                service: service.to_owned(),
            }
        }

        fn options(&self, account: &str) -> PasswordOptions {
            PasswordOptions::new_generic_password(&self.service, account)
        }
    }

    impl SecretStore for KeychainStore {
        fn save(&self, account: &str, key: &ApiKey) -> Result<(), StoreFailure> {
            let mut options = self.options(account);
            // Shown in Keychain Access.
            options.set_label(&format!("Text2Create API key ({account})"));
            set_generic_password_options(key.expose(), options).map_err(failure)
        }

        fn load(&self, account: &str) -> Result<Option<ApiKey>, StoreFailure> {
            match generic_password(self.options(account)) {
                Ok(bytes) => Ok(Some(ApiKey::from_stored(bytes))),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
                Err(error) => Err(failure(error)),
            }
        }

        fn contains(&self, account: &str) -> Result<bool, StoreFailure> {
            // Without `load_*` options, the search returns only whether the
            // item exists; neither the key nor its attributes are read.
            match ItemSearchOptions::new()
                .class(ItemClass::generic_password())
                .service(&self.service)
                .account(account)
                .search()
            {
                Ok(_) => Ok(true),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(false),
                Err(error) => Err(failure(error)),
            }
        }

        fn delete(&self, account: &str) -> Result<bool, StoreFailure> {
            match delete_generic_password_options(self.options(account)) {
                Ok(()) => Ok(true),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(false),
                Err(error) => Err(failure(error)),
            }
        }
    }
}

/// A store for platforms without a supported secure storage: every
/// operation fails, so no key is ever written elsewhere.
#[cfg(not(target_os = "macos"))]
pub struct UnavailableStore;

#[cfg(not(target_os = "macos"))]
impl SecretStore for UnavailableStore {
    fn save(&self, _: &str, _: &ApiKey) -> Result<(), StoreFailure> {
        Err(StoreFailure { code: None })
    }
    fn load(&self, _: &str) -> Result<Option<ApiKey>, StoreFailure> {
        Err(StoreFailure { code: None })
    }
    fn contains(&self, _: &str) -> Result<bool, StoreFailure> {
        Err(StoreFailure { code: None })
    }
    fn delete(&self, _: &str) -> Result<bool, StoreFailure> {
        Err(StoreFailure { code: None })
    }
}

/// The store of the running application.
pub fn system_store(bundle_identifier: &str) -> Box<dyn SecretStore> {
    #[cfg(target_os = "macos")]
    {
        Box::new(KeychainStore::new(bundle_identifier))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = bundle_identifier;
        Box::new(UnavailableStore)
    }
}

/// An in-memory store for tests, which can be told to fail.
#[cfg(test)]
pub mod memory {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use super::{ApiKey, SecretStore, StoreFailure};

    /// Shared state, so a test can inspect the store after handing it over.
    #[derive(Default)]
    pub struct State {
        pub keys: BTreeMap<String, Vec<u8>>,
        /// Fails every operation with this code while set.
        pub fail: Option<i32>,
    }

    #[derive(Clone, Default)]
    pub struct MemoryStore(pub Arc<Mutex<State>>);

    impl MemoryStore {
        fn check(&self) -> Result<std::sync::MutexGuard<'_, State>, StoreFailure> {
            let state = self.0.lock().unwrap();
            match state.fail {
                Some(code) => Err(StoreFailure { code: Some(code) }),
                None => Ok(state),
            }
        }
    }

    impl SecretStore for MemoryStore {
        fn save(&self, account: &str, key: &ApiKey) -> Result<(), StoreFailure> {
            self.check()?
                .keys
                .insert(account.to_owned(), key.expose().to_vec());
            Ok(())
        }
        fn load(&self, account: &str) -> Result<Option<ApiKey>, StoreFailure> {
            Ok(self
                .check()?
                .keys
                .get(account)
                .map(|k| ApiKey::from_stored(k.clone())))
        }
        fn contains(&self, account: &str) -> Result<bool, StoreFailure> {
            Ok(self.check()?.keys.contains_key(account))
        }
        fn delete(&self, account: &str) -> Result<bool, StoreFailure> {
            Ok(self.check()?.keys.remove(account).is_some())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-test-KNOWN-0123456789abcdef";

    #[test]
    fn entered_keys_are_trimmed_and_checked() {
        let key = ApiKey::parse(format!("  {KEY}\n")).unwrap();
        assert_eq!(key.expose(), KEY.as_bytes());
        assert_eq!(
            ApiKey::parse(KEY.to_owned()).unwrap().expose(),
            KEY.as_bytes()
        );
        assert_eq!(
            ApiKey::parse(" \n\t".to_owned()).unwrap_err(),
            KeyError::Empty
        );
        assert_eq!(ApiKey::parse(String::new()).unwrap_err(), KeyError::Empty);
        for invalid in ["sk test", "sk-\u{e9}", "sk-\u{7f}", "sk-\0"] {
            assert_eq!(
                ApiKey::parse(invalid.to_owned()).unwrap_err(),
                KeyError::InvalidCharacters,
                "{invalid:?}"
            );
        }
        assert!(ApiKey::parse("k".repeat(MAX_KEY_BYTES)).is_ok());
        assert_eq!(
            ApiKey::parse("k".repeat(MAX_KEY_BYTES + 1)).unwrap_err(),
            KeyError::TooLong
        );
    }

    #[test]
    fn a_key_is_never_shown() {
        let key = ApiKey::parse(KEY.to_owned()).unwrap();
        assert_eq!(format!("{key:?}"), "ApiKey(<redacted>)");
        assert_eq!(format!("{:?}", Some(&key)), "Some(ApiKey(<redacted>))");
        for error in [
            KeyError::Empty,
            KeyError::TooLong,
            KeyError::InvalidCharacters,
        ] {
            assert!(!error.to_string().contains(KEY));
        }
        let failure = StoreFailure { code: Some(-25293) };
        assert_eq!(failure.to_string(), "Keychain error -25293");
    }

    #[test]
    fn wiping_clears_the_whole_buffer() {
        let mut bytes = Vec::with_capacity(64);
        bytes.extend_from_slice(KEY.as_bytes());
        bytes.truncate(4);
        wipe_in_place(&mut bytes);
        assert!(bytes.len() >= KEY.len());
        assert!(bytes.iter().all(|&b| b == 0));
    }

    /// Runs against the real login keychain, which may ask for permission.
    /// Run it by hand with
    /// `cargo test --lib keychain_round_trip -- --ignored`;
    /// see docs/DEVELOPMENT.md.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "uses the real macOS Keychain"]
    fn keychain_round_trip() {
        let store = KeychainStore::new("io.github.ensarsnr.text2create.manual-test");
        let account = "manual-test";
        let _ = store.delete(account);
        assert!(!store.contains(account).unwrap());
        assert!(store.load(account).unwrap().is_none());

        store
            .save(account, &ApiKey::parse("sk-manual-one".to_owned()).unwrap())
            .unwrap();
        assert!(store.contains(account).unwrap());
        assert_eq!(
            store.load(account).unwrap().unwrap().expose(),
            b"sk-manual-one"
        );
        store
            .save(account, &ApiKey::parse("sk-manual-two".to_owned()).unwrap())
            .unwrap();
        assert_eq!(
            store.load(account).unwrap().unwrap().expose(),
            b"sk-manual-two"
        );

        assert!(store.delete(account).unwrap());
        assert!(!store.contains(account).unwrap());
        assert!(store.load(account).unwrap().is_none());
        assert!(!store.delete(account).unwrap());
    }
}
