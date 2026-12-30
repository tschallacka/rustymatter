//! macOS: the secrets behind Touch ID instead of behind the Keychain's password prompt.
//!
//! The Keychain remembers "Always Allow" per signature, so an ad-hoc signed build asks for the
//! login password after every update, and that prompt can't take a fingerprint. So the secrets are
//! also kept in a file (`secrets.touchid`, next to the database), encrypted for a key that never
//! leaves this Mac's Secure Enclave. The Enclave uses that key only after Touch ID or the login
//! password, once per launch, whichever build asks.
//!
//! The Keychain item stays, up to date, as the copy to fall back on: the Enclave's key does not
//! move along to a new Mac, and losing an end-to-end encryption identity can't be undone.

use crate::keychain::{Backend, VAULT_ACCOUNT, VAULT_SERVICE};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

pub const FILE: &str = "secrets.touchid";

#[derive(Debug, PartialEq)]
pub enum OpenError {
    /// Not now: cancelled, no match, locked out. The secrets are still there.
    Refused(String),
    /// Never: damaged, or encrypted for another Mac.
    Broken(String),
}

/// Encrypts for this Mac; opening asks who is there. The Secure Enclave, or a stand-in in tests.
pub trait Lock: Send + Sync {
    /// A finger can be read now.
    fn available(&self) -> bool;
    /// Asks nothing.
    fn seal(&self, data: &[u8]) -> Result<Vec<u8>, String>;
    fn open(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, OpenError>;
}

/// The Keychain with the vault item behind a [`Lock`]. Other items go straight to the Keychain.
pub struct Guarded<K, L> {
    pub keychain: K,
    pub lock: L,
    file: std::sync::OnceLock<PathBuf>,
    on: AtomicBool,
}

impl<K: Backend, L: Lock> Guarded<K, L> {
    /// Just the Keychain until [`Guarded::configure`].
    pub fn new(keychain: K, lock: L) -> Self {
        Guarded { keychain, lock, file: std::sync::OnceLock::new(), on: AtomicBool::new(false) }
    }

    pub fn configure(&self, dir: &std::path::Path, on: bool) {
        self.file.get_or_init(|| dir.join(FILE));
        self.on.store(on, Ordering::SeqCst);
    }

    fn file(&self) -> Option<&PathBuf> {
        self.file.get().filter(|_| self.on.load(Ordering::SeqCst))
    }

    pub fn in_use(&self) -> bool {
        self.file().is_some_and(|f| f.exists())
    }

    /// Moves the vault behind the lock, after opening it once: a lock that doesn't open is no use.
    fn protect(&self, data: &[u8]) -> Result<(), String> {
        let file = self.file().ok_or("Touch ID is off")?;
        if !self.lock.available() {
            return Err("Touch ID isn't available".into());
        }
        let sealed = self.lock.seal(data)?;
        match self.lock.open(&sealed) {
            Ok(back) if back.as_slice() == data => crate::cache::write_atomic(file, &sealed).map_err(|e| e.to_string()),
            Ok(_) => Err("the Secure Enclave returned something else".into()),
            Err(OpenError::Refused(e) | OpenError::Broken(e)) => Err(e),
        }
    }

    /// The vault from the Keychain (asks for the password after an update) and from now on behind
    /// the lock.
    fn take_over(&self) -> Result<Option<Vec<u8>>, String> {
        let data = self.keychain.get(VAULT_SERVICE, VAULT_ACCOUNT)?;
        if let Some(data) = &data {
            match self.protect(data) {
                Ok(()) => log::info!("secrets: behind Touch ID from now on"),
                Err(e) => log::info!("secrets: still behind the Keychain: {e}"),
            }
        }
        Ok(data)
    }

    pub fn turn_on(&self, vault: &[u8]) -> Result<(), String> {
        self.on.store(true, Ordering::SeqCst);
        self.protect(vault).inspect_err(|_| self.on.store(false, Ordering::SeqCst))
    }

    /// The file goes only after the Keychain has everything.
    pub fn turn_off(&self, vault: &[u8]) -> Result<(), String> {
        self.keychain.set(VAULT_SERVICE, VAULT_ACCOUNT, vault)?;
        if let Some(file) = self.file() {
            remove(file)?;
        }
        self.on.store(false, Ordering::SeqCst);
        Ok(())
    }
}

fn remove(file: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

impl<K: Backend, L: Lock> Backend for Guarded<K, L> {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(file) = self.file().filter(|_| service == VAULT_SERVICE) else {
            return self.keychain.get(service, account);
        };
        let sealed = match std::fs::read(file) {
            Ok(sealed) => sealed,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return self.take_over(),
            Err(e) => return Err(e.to_string()),
        };
        match self.lock.open(&sealed) {
            Ok(data) => Ok(Some(data.to_vec())),
            Err(OpenError::Refused(e)) => Err(e),
            Err(OpenError::Broken(e)) => {
                log::warn!("secrets: the Touch ID file can't be opened on this Mac ({e}); using the Keychain copy");
                // No copy either: an error, so that nothing overwrites the file.
                self.take_over()?.ok_or(e).map(Some)
            }
        }
    }

    fn set(&self, service: &str, account: &str, data: &[u8]) -> Result<(), String> {
        let Some(file) = self.file().filter(|f| service == VAULT_SERVICE && (f.exists() || self.lock.available())) else {
            return self.keychain.set(service, account, data);
        };
        if let Err(e) = self.lock.seal(data).and_then(|sealed| crate::cache::write_atomic(file, &sealed).map_err(|e| e.to_string())) {
            log::warn!("secrets: saving behind Touch ID failed: {e}");
            // The Keychain first: the old file is worth more than nothing.
            self.keychain.set(service, account, data)?;
            return remove(file);
        }
        // Another build's item: reading it asks for the password, updating it doesn't.
        if let Err(e) = self.keychain.set(service, account, data) {
            log::warn!("secrets: the Keychain copy is out of date: {e}");
        }
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) {
        self.keychain.delete(service, account);
    }
}

#[cfg(target_os = "macos")]
pub use enclave::Enclave;

#[cfg(target_os = "macos")]
mod enclave {
    use super::{Lock, OpenError};
    use core_foundation::base::{CFType, CFTypeRef, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::data::{CFData, CFDataRef};
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::error::{CFError, CFErrorRef};
    use core_foundation::number::CFNumber;
    use core_foundation::string::{CFString, CFStringRef};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use std::ptr;
    use zeroize::Zeroizing;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecAttrKeyType: CFStringRef;
        static kSecAttrKeyTypeECSECPrimeRandom: CFStringRef;
        static kSecAttrKeySizeInBits: CFStringRef;
        static kSecAttrKeyClass: CFStringRef;
        static kSecAttrKeyClassPrivate: CFStringRef;
        static kSecAttrTokenID: CFStringRef;
        static kSecAttrTokenIDSecureEnclave: CFStringRef;
        static kSecAttrIsPermanent: CFStringRef;
        static kSecAttrAccessControl: CFStringRef;
        static kSecAttrAccessibleWhenUnlockedThisDeviceOnly: CFStringRef;
        static kSecPrivateKeyAttrs: CFStringRef;
        static kSecUseAuthenticationContext: CFStringRef;
        static kSecKeyAlgorithmECIESEncryptionCofactorVariableIVX963SHA256AESGCM: CFStringRef;
        fn SecAccessControlCreateWithFlags(allocator: CFTypeRef, protection: CFTypeRef, flags: usize, error: *mut CFErrorRef) -> CFTypeRef;
        fn SecKeyCreateRandomKey(parameters: CFDictionaryRef, error: *mut CFErrorRef) -> CFTypeRef;
        fn SecKeyCreateWithData(data: CFDataRef, parameters: CFDictionaryRef, error: *mut CFErrorRef) -> CFTypeRef;
        fn SecKeyCopyAttributes(key: CFTypeRef) -> CFDictionaryRef;
        fn SecKeyCopyPublicKey(key: CFTypeRef) -> CFTypeRef;
        fn SecKeyCreateEncryptedData(key: CFTypeRef, algorithm: CFStringRef, data: CFDataRef, error: *mut CFErrorRef) -> CFDataRef;
        fn SecKeyCreateDecryptedData(key: CFTypeRef, algorithm: CFStringRef, data: CFDataRef, error: *mut CFErrorRef) -> CFDataRef;
    }
    // Only for its `LAContext` class.
    #[link(name = "LocalAuthentication", kind = "framework")]
    unsafe extern "C" {}

    /// `kSecAccessControlPrivateKeyUsage | kSecAccessControlUserPresence`: Touch ID, else the
    /// login password. Fingers added later work too.
    const ASK: usize = 1 << 30 | 1;
    /// The attribute with the key itself, encrypted by the Enclave that made it (what CryptoKit's
    /// `dataRepresentation` is). It isn't in the Keychain, which would need a paid signature.
    const TOKEN_OBJECT: &str = "toid";
    /// `LAPolicyDeviceOwnerAuthenticationWithBiometrics`.
    const BIOMETRICS: isize = 1;
    const MAGIC: &[u8] = b"RMTID1\0\0";

    /// A new key per [`Lock::seal`], kept in front of what it encrypts.
    pub struct Enclave {
        /// Prompt: "Rustymatter is trying to …".
        pub reason: &'static str,
    }

    struct Failure {
        domain: String,
        code: isize,
    }

    impl std::fmt::Display for Failure {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{} {}", self.domain, self.code)
        }
    }

    /// Runs a Security call that returns an object or an error.
    fn call<R>(f: impl FnOnce(*mut CFErrorRef) -> *const R) -> Result<CFType, Failure> {
        let mut error: CFErrorRef = ptr::null_mut();
        let result = f(&mut error);
        if !result.is_null() {
            // SAFETY: a "Create" function's object, which is ours to release.
            return Ok(unsafe { CFType::wrap_under_create_rule(result as CFTypeRef) });
        }
        if error.is_null() {
            return Err(Failure { domain: "unknown".into(), code: 0 });
        }
        // SAFETY: with a null result, the error is set and ours to release.
        let error = unsafe { CFError::wrap_under_create_rule(error) };
        Err(Failure { domain: error.domain().to_string(), code: error.code() })
    }

    fn name(constant: CFStringRef) -> CFString {
        // SAFETY: a string constant of the Security framework.
        unsafe { CFString::wrap_under_get_rule(constant) }
    }

    fn context() -> Option<Retained<AnyObject>> {
        // SAFETY: `+[LAContext new]` returns an object we own.
        unsafe { msg_send![class!(LAContext), new] }
    }

    impl Lock for Enclave {
        fn available(&self) -> bool {
            let Some(context) = context() else { return false };
            // SAFETY: the error out-parameter may be nil.
            let yes: Bool = unsafe { msg_send![&*context, canEvaluatePolicy: BIOMETRICS, error: ptr::null_mut::<*mut AnyObject>()] };
            yes.as_bool()
        }

        fn seal(&self, data: &[u8]) -> Result<Vec<u8>, String> {
            // SAFETY: valid CF objects for the duration of each call; the constants are Security's.
            unsafe {
                let access = call(|e| SecAccessControlCreateWithFlags(ptr::null(), kSecAttrAccessibleWhenUnlockedThisDeviceOnly as CFTypeRef, ASK, e))
                    .map_err(|e| e.to_string())?;
                let private = CFDictionary::from_CFType_pairs(&[
                    (name(kSecAttrIsPermanent), CFBoolean::false_value().as_CFType()),
                    (name(kSecAttrAccessControl), access),
                ]);
                let parameters = CFDictionary::from_CFType_pairs(&[
                    (name(kSecAttrKeyType), name(kSecAttrKeyTypeECSECPrimeRandom).as_CFType()),
                    (name(kSecAttrKeySizeInBits), CFNumber::from(256).as_CFType()),
                    (name(kSecAttrTokenID), name(kSecAttrTokenIDSecureEnclave).as_CFType()),
                    (name(kSecPrivateKeyAttrs), private.as_CFType()),
                ]);
                let key = call(|e| SecKeyCreateRandomKey(parameters.as_concrete_TypeRef(), e)).map_err(|e| e.to_string())?;
                let attributes = SecKeyCopyAttributes(key.as_CFTypeRef());
                if attributes.is_null() {
                    return Err("the new key has no attributes".into());
                }
                let attributes: CFDictionary<CFString, CFType> = CFDictionary::wrap_under_create_rule(attributes);
                let blob = attributes.find(CFString::new(TOKEN_OBJECT)).and_then(|v| v.downcast::<CFData>()).ok_or("the new key can't be stored")?;
                let public = call(|_| SecKeyCopyPublicKey(key.as_CFTypeRef())).map_err(|e| e.to_string())?;
                let plain = CFData::from_buffer(data);
                let sealed = call(|e| {
                    let algorithm = kSecKeyAlgorithmECIESEncryptionCofactorVariableIVX963SHA256AESGCM;
                    SecKeyCreateEncryptedData(public.as_CFTypeRef(), algorithm, plain.as_concrete_TypeRef(), e)
                })
                .map_err(|e| e.to_string())?;
                let sealed = sealed.downcast::<CFData>().ok_or("no data")?;
                let length = u32::try_from(blob.len()).map_err(|e| e.to_string())?;
                Ok([MAGIC, &length.to_le_bytes(), blob.bytes(), sealed.bytes()].concat())
            }
        }

        fn open(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, OpenError> {
            let (blob, sealed) = split(sealed).ok_or_else(|| OpenError::Broken("damaged".into()))?;
            let context = context().ok_or_else(|| OpenError::Refused("no LAContext".into()))?;
            let reason = CFString::new(self.reason);
            // SAFETY: as in `seal`; CFString is toll-free bridged to NSString, and the context to an
            // `id`, which a CFDictionary retains like any CF object.
            unsafe {
                let _: () = msg_send![&*context, setLocalizedReason: reason.as_CFTypeRef() as *mut AnyObject];
                let parameters = CFDictionary::from_CFType_pairs(&[
                    (name(kSecAttrKeyType), name(kSecAttrKeyTypeECSECPrimeRandom).as_CFType()),
                    (name(kSecAttrKeyClass), name(kSecAttrKeyClassPrivate).as_CFType()),
                    (name(kSecAttrTokenID), name(kSecAttrTokenIDSecureEnclave).as_CFType()),
                    (CFString::new(TOKEN_OBJECT), CFData::from_buffer(blob).as_CFType()),
                    (name(kSecUseAuthenticationContext), CFType::wrap_under_get_rule(Retained::as_ptr(&context) as CFTypeRef)),
                ]);
                let none = CFData::from_buffer(&[]);
                let key = call(|e| SecKeyCreateWithData(none.as_concrete_TypeRef(), parameters.as_concrete_TypeRef(), e)).map_err(refused_or_broken)?;
                let sealed = CFData::from_buffer(sealed);
                let plain = call(|e| {
                    let algorithm = kSecKeyAlgorithmECIESEncryptionCofactorVariableIVX963SHA256AESGCM;
                    SecKeyCreateDecryptedData(key.as_CFTypeRef(), algorithm, sealed.as_concrete_TypeRef(), e)
                })
                .map_err(refused_or_broken)?;
                let plain = plain.downcast::<CFData>().ok_or_else(|| OpenError::Broken("no data".into()))?;
                Ok(Zeroizing::new(plain.bytes().to_vec()))
            }
        }
    }

    fn split(file: &[u8]) -> Option<(&[u8], &[u8])> {
        let rest = file.strip_prefix(MAGIC)?;
        let (length, rest) = rest.split_first_chunk::<4>()?;
        rest.split_at_checked(u32::from_le_bytes(*length) as usize)
    }

    fn refused_or_broken(e: Failure) -> OpenError {
        let refused = match e.domain.as_str() {
            "com.apple.LocalAuthentication" => true,
            // TKError: canceledByUser, authenticationFailed, authenticationNeeded.
            "CryptoTokenKit" => matches!(e.code, -4 | -5 | -9),
            // errSecUserCanceled, errSecAuthFailed, errSecInteractionNotAllowed.
            "NSOSStatusErrorDomain" => matches!(e.code, -128 | -25293 | -25308),
            _ => false,
        };
        if refused { OpenError::Refused(e.to_string()) } else { OpenError::Broken(e.to_string()) }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const ENCLAVE: Enclave = Enclave { reason: "run a test" };

        #[test]
        fn damaged_files_are_broken_without_asking() {
            assert!(matches!(ENCLAVE.open(b""), Err(OpenError::Broken(_))));
            assert!(matches!(ENCLAVE.open(b"something else"), Err(OpenError::Broken(_))));
            let too_long = [MAGIC, &u32::MAX.to_le_bytes(), b"key"].concat();
            assert!(matches!(ENCLAVE.open(&too_long), Err(OpenError::Broken(_))));
            let no_key = [MAGIC, &3u32.to_le_bytes(), b"keydata"].concat();
            assert!(matches!(ENCLAVE.open(&no_key), Err(OpenError::Broken(_))));
        }

        /// Needs a Mac with Touch ID and someone to touch it.
        #[test]
        #[ignore = "asks for a fingerprint"]
        fn round_trip() {
            assert!(ENCLAVE.available());
            let sealed = ENCLAVE.seal(b"secret").unwrap();
            assert!(!sealed.windows(6).any(|w| w == b"secret"));
            assert_eq!(ENCLAVE.open(&sealed).unwrap().as_slice(), b"secret");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keychain::tests::Mem;
    use std::sync::Mutex;

    /// "Encrypts" by reversing; `answer` is what opening says.
    struct Finger {
        available: bool,
        answer: Mutex<Option<OpenError>>,
        asked: AtomicBool,
    }

    impl Lock for Finger {
        fn available(&self) -> bool {
            self.available
        }
        fn seal(&self, data: &[u8]) -> Result<Vec<u8>, String> {
            if self.available { Ok(data.iter().rev().copied().collect()) } else { Err("no enclave".into()) }
        }
        fn open(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, OpenError> {
            self.asked.store(true, Ordering::SeqCst);
            match self.answer.lock().unwrap().take() {
                Some(e) => Err(e),
                None => Ok(Zeroizing::new(sealed.iter().rev().copied().collect())),
            }
        }
    }

    fn guarded(dir: &tempfile::TempDir, keychain: &[u8], answer: Option<OpenError>) -> Guarded<Mem, Finger> {
        let mem = Mem::default();
        if !keychain.is_empty() {
            mem.set(VAULT_SERVICE, VAULT_ACCOUNT, keychain).unwrap();
        }
        let g = Guarded::new(mem, Finger { available: true, answer: Mutex::new(answer), asked: AtomicBool::new(false) });
        g.configure(dir.path(), true);
        g
    }

    fn vault(g: &impl Backend) -> Result<Option<Vec<u8>>, String> {
        g.get(VAULT_SERVICE, VAULT_ACCOUNT)
    }

    #[test]
    fn the_keychain_is_asked_once_and_keeps_its_copy() {
        let dir = tempfile::tempdir().unwrap();
        let first = guarded(&dir, b"abc", None);
        assert_eq!(vault(&first), Ok(Some(b"abc".to_vec())));
        assert_eq!(vault(&first.keychain), Ok(Some(b"abc".to_vec())));
        // The next launch doesn't touch the Keychain: here it isn't even there.
        let next = guarded(&dir, b"", None);
        assert_eq!(vault(&next), Ok(Some(b"abc".to_vec())));
        assert_eq!(next.keychain.reads(), 0);
    }

    #[test]
    fn a_lock_that_did_not_open_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let g = guarded(&dir, b"abc", Some(OpenError::Refused("cancelled".into())));
        assert_eq!(vault(&g), Ok(Some(b"abc".to_vec())), "the Keychain's answer still counts");
        assert!(!g.in_use());
    }

    #[test]
    fn cancelling_loses_and_overwrites_nothing() {
        let dir = tempfile::tempdir().unwrap();
        vault(&guarded(&dir, b"abc", None)).unwrap();
        let g = guarded(&dir, b"old", Some(OpenError::Refused("cancelled".into())));
        assert_eq!(vault(&g), Err("cancelled".into()));
        assert_eq!(g.keychain.reads(), 0, "no second question right after cancelling");
        assert_eq!(vault(&g), Ok(Some(b"abc".to_vec())));
    }

    #[test]
    fn a_file_of_another_mac_falls_back_to_the_keychain() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "other mac").unwrap();
        let g = guarded(&dir, b"abc", Some(OpenError::Broken("other mac".into())));
        assert_eq!(vault(&g), Ok(Some(b"abc".to_vec())));
        assert_eq!(std::fs::read(dir.path().join(FILE)).unwrap(), b"cba", "sealed again for this Mac");
        // Without a copy it is an error, never an empty vault.
        std::fs::write(dir.path().join(FILE), "other mac").unwrap();
        let g = guarded(&dir, b"", Some(OpenError::Broken("other mac".into())));
        assert_eq!(vault(&g), Err("other mac".into()));
    }

    #[test]
    fn saving_asks_nothing_and_updates_both() {
        let dir = tempfile::tempdir().unwrap();
        let g = guarded(&dir, b"", None);
        assert_eq!(vault(&g), Ok(None));
        g.set(VAULT_SERVICE, VAULT_ACCOUNT, b"new").unwrap();
        assert!(!g.lock.asked.load(Ordering::SeqCst));
        assert_eq!(vault(&g.keychain), Ok(Some(b"new".to_vec())));
        assert_eq!(vault(&g), Ok(Some(b"new".to_vec())));
    }

    #[test]
    fn a_failed_save_does_not_leave_the_old_secrets_in_front() {
        let dir = tempfile::tempdir().unwrap();
        vault(&guarded(&dir, b"old", None)).unwrap();
        let mut g = guarded(&dir, b"old", None);
        g.lock.available = false;
        g.set(VAULT_SERVICE, VAULT_ACCOUNT, b"new").unwrap();
        assert!(!g.in_use());
        assert_eq!(vault(&g), Ok(Some(b"new".to_vec())));
    }

    #[test]
    fn off_and_on() {
        let dir = tempfile::tempdir().unwrap();
        let g = guarded(&dir, b"abc", None);
        vault(&g).unwrap();
        assert!(g.in_use());
        g.turn_off(b"abd").unwrap();
        assert!(!dir.path().join(FILE).exists());
        assert_eq!(vault(&g), Ok(Some(b"abd".to_vec())));
        assert!(!dir.path().join(FILE).exists(), "stays off");
        *g.lock.answer.lock().unwrap() = Some(OpenError::Refused("cancelled".into()));
        assert_eq!(g.turn_on(b"abd"), Err("cancelled".into()));
        assert!(!g.in_use());
        g.turn_on(b"abd").unwrap();
        assert!(g.in_use());
    }

    #[test]
    fn other_items_and_unconfigured_stores_use_the_keychain() {
        let dir = tempfile::tempdir().unwrap();
        let g = guarded(&dir, b"", None);
        g.set("other", "a", b"x").unwrap();
        assert_eq!(g.get("other", "a"), Ok(Some(b"x".to_vec())));
        assert!(!dir.path().join(FILE).exists());
        let plain = Guarded::new(Mem::default(), Finger { available: true, answer: Mutex::new(None), asked: AtomicBool::new(false) });
        plain.set(VAULT_SERVICE, VAULT_ACCOUNT, b"x").unwrap();
        assert_eq!(vault(&plain), Ok(Some(b"x".to_vec())));
    }
}
