//! Makes Windows trust the certificate this exe is signed with, or stop trusting it.
//! The certificate is read from our own signature, so there is no extra file.

use crate::sys::{self, wide};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::CERT_E_UNTRUSTEDROOT;
use windows_sys::Win32::Security::Cryptography::*;

/// Only this name is ever offered.
pub const NAME: &str = "herrhebeler.de";
const STORES: [&str; 2] = ["Root", "TrustedPublisher"];
const ENCODING: u32 = X509_ASN_ENCODING | PKCS_7_ASN_ENCODING;

struct Store(HCERTSTORE);
impl Store {
    /// Writes changes right away and says whether that worked.
    fn commit(&self) -> bool {
        unsafe { CertControlStore(self.0, 0, CERT_STORE_CTRL_COMMIT, null()) != 0 }
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        unsafe { CertCloseStore(self.0, 0) };
    }
}

pub struct Certificate(*const CERT_CONTEXT);
impl Drop for Certificate {
    fn drop(&mut self) {
        unsafe { CertFreeCertificateContext(self.0) };
    }
}

/// Our own certificate. None if this exe is not signed with it or was changed afterwards.
pub fn own() -> Option<Certificate> {
    ours(&std::env::current_exe().ok()?)
}

fn ours(exe: &Path) -> Option<Certificate> {
    // The signature has to match the file. That Windows does not know the certificate yet is fine.
    let status = sys::signature_status(exe);
    if status != 0 && status != CERT_E_UNTRUSTEDROOT {
        return None;
    }
    let cert = signer_of(exe)?;
    (cert.name() == NAME && cert.only_signs_programs()).then_some(cert)
}

/// The certificate in the signature of a file, no matter whether it is trusted.
fn signer_of(path: &Path) -> Option<Certificate> {
    let path = wide(path);
    unsafe {
        let (mut store, mut message) = (null_mut(), null_mut());
        let ok = CryptQueryObject(
            CERT_QUERY_OBJECT_FILE, path.as_ptr() as _, CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_BINARY, 0, null_mut(), null_mut(), null_mut(), &mut store, &mut message, null_mut(),
        );
        if ok == 0 {
            return None;
        }
        let store = Store(store);
        let mut size = 0;
        CryptMsgGetParam(message, CMSG_SIGNER_CERT_INFO_PARAM, 0, null_mut(), &mut size);
        // u64 keeps the structure aligned
        let mut info = vec![0u64; (size as usize).div_ceil(8)];
        let ok = CryptMsgGetParam(message, CMSG_SIGNER_CERT_INFO_PARAM, 0, info.as_mut_ptr() as _, &mut size);
        CryptMsgClose(message);
        if ok == 0 || size == 0 {
            return None;
        }
        let cert = CertFindCertificateInStore(store.0, ENCODING, 0, CERT_FIND_SUBJECT_CERT, info.as_ptr() as _, null());
        (!cert.is_null()).then_some(Certificate(cert))
    }
}

impl Certificate {
    fn name(&self) -> String {
        let mut buffer = [0u16; 256];
        let n = unsafe { CertGetNameStringW(self.0, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, null(), buffer.as_mut_ptr(), 256) };
        String::from_utf16_lossy(&buffer[..(n as usize).saturating_sub(1)])
    }

    /// Never install a certificate that could also vouch for websites.
    fn only_signs_programs(&self) -> bool {
        let mut size = 0;
        unsafe {
            CertGetEnhancedKeyUsage(self.0, 0, null_mut(), &mut size);
            let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
            let usage = buffer.as_mut_ptr() as *mut CTL_USAGE;
            size > 0
                && CertGetEnhancedKeyUsage(self.0, 0, usage, &mut size) != 0
                && (*usage).cUsageIdentifier == 1
                && std::ffi::CStr::from_ptr(*(*usage).rgpszUsageIdentifier as _).to_bytes() == b"1.3.6.1.5.5.7.3.3"
        }
    }

    pub fn thumbprint(&self) -> String {
        let (mut hash, mut size) = ([0u8; 20], 20);
        unsafe { CertGetCertificateContextProperty(self.0, CERT_SHA1_HASH_PROP_ID, hash.as_mut_ptr() as _, &mut size) };
        hash.iter().map(|b| format!("{b:02X}")).collect()
    }

    pub fn is_trusted(&self) -> bool {
        STORES.iter().all(|s| self.is_in(s))
    }

    /// Needs admin rights, like `remove`.
    pub fn install(&self) -> bool {
        STORES.iter().all(|s| self.add_to(s))
    }

    pub fn remove(&self) -> bool {
        STORES.iter().all(|s| self.remove_from(s)) && !STORES.iter().any(|s| self.is_in(s))
    }

    fn is_in(&self, store: &str) -> bool {
        open(store, true).is_some_and(|store| self.find(&store).is_some())
    }

    fn find(&self, store: &Store) -> Option<Certificate> {
        let found = unsafe { CertFindCertificateInStore(store.0, ENCODING, 0, CERT_FIND_EXISTING, self.0 as _, null()) };
        (!found.is_null()).then_some(Certificate(found))
    }

    fn remove_from(&self, store: &str) -> bool {
        let Some(store) = open(store, false) else { return false };
        match self.find(&store) {
            Some(found) => {
                let handle = found.0;
                // Deleting also frees it
                std::mem::forget(found);
                unsafe { CertDeleteCertificateFromStore(handle) != 0 && store.commit() }
            }
            None => true,
        }
    }

    fn add_to(&self, store: &str) -> bool {
        let Some(store) = open(store, false) else { return false };
        unsafe { CertAddCertificateContextToStore(store.0, self.0, CERT_STORE_ADD_REPLACE_EXISTING, null_mut()) != 0 && store.commit() }
    }
}

/// A certificate store of the whole PC.
fn open(name: &str, read_only: bool) -> Option<Store> {
    let name = wide(name);
    let flags = CERT_SYSTEM_STORE_LOCAL_MACHINE | if read_only { CERT_STORE_READONLY_FLAG } else { 0 };
    let store = unsafe { CertOpenStore(CERT_STORE_PROV_SYSTEM_W, 0, 0, flags, name.as_ptr() as _) };
    (!store.is_null()).then_some(Store(store))
}
