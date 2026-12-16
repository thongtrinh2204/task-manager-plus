//! Authenticode signature checks (embedded and catalog), plus SHA-256 hashing.
//! Revocation checks are disabled so verification never touches the network.

use super::{from_wide_buf, wide};
use std::path::Path;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::Cryptography::Catalog::*;
use windows::Win32::Security::Cryptography::*;
use windows::Win32::Security::WinTrust::*;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::core::{GUID, PCWSTR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signature {
    /// Valid signature; `catalog` = signed through a Windows catalog file.
    Valid { signer: String, catalog: bool },
    Unsigned,
    /// Signed, but the signature doesn't verify (tampered, expired root, untrusted…).
    Invalid(String),
}

impl Signature {
    pub fn summary(&self) -> String {
        match self {
            Signature::Valid { signer, catalog } => {
                format!("Signed by {signer}{}", if *catalog { " (catalog)" } else { "" })
            }
            Signature::Unsigned => "Not signed".into(),
            Signature::Invalid(e) => format!("Invalid signature: {e}"),
        }
    }
}

const TRUST_E_NOSIGNATURE: i32 = 0x800B0100u32 as i32;
const TRUST_E_SUBJECT_FORM_UNKNOWN: i32 = 0x800B0003u32 as i32;
const TRUST_E_PROVIDER_UNKNOWN: i32 = 0x800B0001u32 as i32;
const CERT_E_UNTRUSTEDROOT: i32 = 0x800B0109u32 as i32;
const CERT_E_EXPIRED: i32 = 0x800B0101u32 as i32;
const TRUST_E_BAD_DIGEST: i32 = 0x80096010u32 as i32;
const TRUST_E_EXPLICIT_DISTRUST: i32 = 0x800B0111u32 as i32;

fn describe(code: i32) -> String {
    match code {
        CERT_E_UNTRUSTEDROOT => "untrusted root certificate".into(),
        CERT_E_EXPIRED => "certificate expired".into(),
        TRUST_E_BAD_DIGEST => "file was modified after signing".into(),
        TRUST_E_EXPLICIT_DISTRUST => "certificate explicitly distrusted".into(),
        c => format!("0x{:08X}", c as u32),
    }
}

/// Run WinVerifyTrust and pull out the signer's display name.
unsafe fn verify(data: &mut WINTRUST_DATA) -> (i32, Option<String>) {
    unsafe {
        let mut action: GUID = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        data.dwStateAction = WTD_STATEACTION_VERIFY;
        let status = WinVerifyTrust(HWND(-1isize as _), &mut action, (data as *mut WINTRUST_DATA).cast());
        let mut signer = None;
        if !data.hWVTStateData.is_invalid() {
            let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
            if !prov.is_null() {
                let sgnr = WTHelperGetProvSignerFromChain(prov, 0, false, 0);
                if !sgnr.is_null() && (*sgnr).csCertChain > 0 && !(*sgnr).pasCertChain.is_null() {
                    let cert = (*(*sgnr).pasCertChain).pCert;
                    if !cert.is_null() {
                        let mut buf = [0u16; 256];
                        CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut buf));
                        let name = from_wide_buf(&buf);
                        if !name.is_empty() {
                            signer = Some(name);
                        }
                    }
                }
            }
        }
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(HWND(-1isize as _), &mut action, (data as *mut WINTRUST_DATA).cast());
        (status, signer)
    }
}

fn base_data() -> WINTRUST_DATA {
    WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE,
        ..Default::default()
    }
}

fn open_read(path: &Path) -> Option<HANDLE> {
    let p = wide(&path.to_string_lossy());
    unsafe {
        CreateFileW(
            PCWSTR(p.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()
    }
}

pub fn check(path: &Path) -> Signature {
    let p = wide(&path.to_string_lossy());
    // 1. Signature embedded in the file.
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(p.as_ptr()),
        ..Default::default()
    };
    let mut data = base_data();
    data.dwUnionChoice = WTD_CHOICE_FILE;
    data.Anonymous.pFile = &mut info;
    let (status, signer) = unsafe { verify(&mut data) };
    match status {
        0 => return Signature::Valid { signer: signer.unwrap_or_else(|| "unknown".into()), catalog: false },
        TRUST_E_NOSIGNATURE | TRUST_E_SUBJECT_FORM_UNKNOWN | TRUST_E_PROVIDER_UNKNOWN => {}
        other => return Signature::Invalid(describe(other)),
    }
    // 2. Signed through a security catalog (most in-box Windows binaries).
    catalog(path, &p).unwrap_or(Signature::Unsigned)
}

fn catalog(path: &Path, wide_path: &[u16]) -> Option<Signature> {
    let file = open_read(path)?;
    let result = (|| unsafe {
        let mut admin = 0isize;
        CryptCATAdminAcquireContext2(&mut admin, None, BCRYPT_SHA256_ALGORITHM, None, None).ok()?;
        let mut size = 0u32;
        let _ = CryptCATAdminCalcHashFromFileHandle2(admin, file, &mut size, None, None);
        let mut hash = vec![0u8; size as usize];
        let ok = size > 0 && CryptCATAdminCalcHashFromFileHandle2(admin, file, &mut size, Some(hash.as_mut_ptr()), None).is_ok();
        let catinfo = if ok { CryptCATAdminEnumCatalogFromHash(admin, &hash, None, None) } else { 0 };
        if catinfo == 0 {
            let _ = CryptCATAdminReleaseContext(admin, 0);
            return Some(Signature::Unsigned);
        }
        let mut ci = CATALOG_INFO { cbStruct: size_of::<CATALOG_INFO>() as u32, ..Default::default() };
        let _ = CryptCATCatalogInfoFromContext(catinfo, &mut ci, 0);
        let tag: String = hash.iter().map(|b| format!("{b:02X}")).collect();
        let tag_w = wide(&tag);
        let mut cat = WINTRUST_CATALOG_INFO {
            cbStruct: size_of::<WINTRUST_CATALOG_INFO>() as u32,
            pcwszCatalogFilePath: PCWSTR(ci.wszCatalogFile.as_ptr()),
            pcwszMemberTag: PCWSTR(tag_w.as_ptr()),
            pcwszMemberFilePath: PCWSTR(wide_path.as_ptr()),
            hMemberFile: file,
            pbCalculatedFileHash: hash.as_mut_ptr(),
            cbCalculatedFileHash: hash.len() as u32,
            hCatAdmin: admin,
            ..Default::default()
        };
        let mut data = base_data();
        data.dwUnionChoice = WTD_CHOICE_CATALOG;
        data.Anonymous.pCatalog = &mut cat;
        let (status, signer) = verify(&mut data);
        let _ = CryptCATAdminReleaseCatalogContext(admin, catinfo, 0);
        let _ = CryptCATAdminReleaseContext(admin, 0);
        Some(if status == 0 {
            Signature::Valid { signer: signer.unwrap_or_else(|| "Microsoft Windows".into()), catalog: true }
        } else {
            Signature::Invalid(describe(status))
        })
    })();
    unsafe {
        let _ = CloseHandle(file);
    }
    result
}

/// SHA-256 of a file, as lowercase hex.
pub fn sha256(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        let st = BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_SHA256_ALGORITHM, PCWSTR::null(), Default::default());
        if st.is_err() {
            return Err(format!("BCryptOpenAlgorithmProvider 0x{:08X}", st.0 as u32));
        }
        let mut hash = BCRYPT_HASH_HANDLE::default();
        let st = BCryptCreateHash(alg, &mut hash, None, None, 0);
        if st.is_err() {
            let _ = BCryptCloseAlgorithmProvider(alg, 0);
            return Err(format!("BCryptCreateHash 0x{:08X}", st.0 as u32));
        }
        let mut buf = vec![0u8; 1 << 20];
        let mut err = None;
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let _ = BCryptHashData(hash, &buf[..n], 0);
                }
                Err(e) => {
                    err = Some(e.to_string());
                    break;
                }
            }
        }
        let mut out = [0u8; 32];
        let _ = BCryptFinishHash(hash, &mut out, 0);
        let _ = BCryptDestroyHash(hash);
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        if let Some(e) = err {
            return Err(e);
        }
        Ok(out.iter().map(|b| format!("{b:02x}")).collect())
    }
}
