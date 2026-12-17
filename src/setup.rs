//! One-time setup for notification access.
//!
//! Windows shows an app's notifications (and lets it read other apps' in the
//! notification centre) only to programs with a *package identity*. A tiny
//! signed sparse package (`package/pixelperch.msix`, embedded in the exe)
//! gives `pixelperch.exe` one while it stays in its own folder. Windows takes
//! the package once its certificate is trusted on this PC: the one thing
//! that asks for an administrator.
//!
//! Which package a program belongs to stands in its manifest. As built, the
//! exe's manifest names a package that doesn't exist (`PixelPerch.SetupApp`);
//! `enable` patches the copy in place to the real name (`PixelPerch.Personal`)
//! and registers the sparse package for its folder.

use std::path::Path;

use windows::ApplicationModel::Package;
use windows::Foundation::Uri;
use windows::Management::Deployment::{AddPackageOptions, PackageManager};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
use windows::Win32::Security::Cryptography::{
    CERT_CONTEXT, CERT_FIND_EXISTING, CERT_FIND_SUBJECT_STR_W, CERT_OPEN_STORE_FLAGS, CERT_STORE_ADD_REPLACE_EXISTING,
    CERT_STORE_OPEN_EXISTING_FLAG, CERT_STORE_PROV_SYSTEM_W, CERT_STORE_READONLY_FLAG, CERT_SYSTEM_STORE_LOCAL_MACHINE,
    CertAddEncodedCertificateToStore, CertCloseStore, CertCreateCertificateContext, CertDeleteCertificateFromStore,
    CertDuplicateCertificateContext, CertFindCertificateInStore, CertFreeCertificateContext, CertOpenStore, HCERTSTORE,
    PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::core::{Error, HRESULT, HSTRING, PCWSTR, Result, w};

use crate::log;

const PACKAGE: &[u8] = include_bytes!("../package/pixelperch.msix");
const CERTIFICATE: &[u8] = include_bytes!("../package/pixelperch.cer");
/// As in package/content/AppxManifest.xml.
const NAME: &str = "PixelPerch.Personal";
const PUBLISHER: &str = "CN=PixelPerch Dev";
const VERSION: (u16, u16, u16, u16) = (1, 0, 2, 0);
/// Part of the certificate's subject.
const SUBJECT: PCWSTR = w!("PixelPerch Dev");

/// As an administrator: trust (or untrust) the package's certificate.
pub const TRUST: &str = "--trust";
pub const UNTRUST: &str = "--untrust";

/// In front of the name in the manifest, and the two ends it can have.
const NAMED: &[u8] = b"packageName=\"PixelPerch.";
const APP: &[u8; 8] = b"Personal";
const SETUP: &[u8; 8] = b"SetupApp";

/// `program` as one of the package (`app`), or as a setup.
pub fn belonging(program: &[u8], app: bool) -> std::result::Result<Vec<u8>, String> {
    let name = NAMED.len()..NAMED.len() + APP.len();
    let is_name = |w: &[u8]| w.starts_with(NAMED) && w.ends_with(b"\"") && (w[name.clone()] == *APP || w[name.clone()] == *SETUP);
    let places: Vec<usize> = program.windows(name.end + 1).enumerate().filter(|(_, w)| is_name(w)).map(|(i, _)| i + name.start).collect();
    let &[at] = &places[..] else {
        let n = places.len();
        return Err(crate::i18n::trf("This file isn't whole ({} names)", &[&n]).to_string());
    };
    let mut out = program.to_vec();
    out[at..at + APP.len()].copy_from_slice(if app { APP } else { SETUP });
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// The administrator's question was answered with No.
    Declined,
    Failed(String),
}

struct Store(HCERTSTORE);

impl Store {
    /// The certificates whose packages this PC takes.
    fn open(write: bool) -> Result<Store> {
        let how = CERT_SYSTEM_STORE_LOCAL_MACHINE | CERT_STORE_OPEN_EXISTING_FLAG.0 | if write { 0 } else { CERT_STORE_READONLY_FLAG.0 };
        let name = w!("TrustedPeople");
        unsafe { CertOpenStore(CERT_STORE_PROV_SYSTEM_W, Default::default(), None, CERT_OPEN_STORE_FLAGS(how), Some(name.as_ptr().cast())) }.map(Store)
    }

    fn has_ours(&self) -> bool {
        unsafe {
            let ours = CertCreateCertificateContext(X509_ASN_ENCODING, CERTIFICATE);
            if ours.is_null() {
                return false;
            }
            let found = CertFindCertificateInStore(self.0, X509_ASN_ENCODING | PKCS_7_ASN_ENCODING, 0, CERT_FIND_EXISTING, Some(ours.cast_const().cast()), None);
            let _ = CertFreeCertificateContext(Some(ours));
            let there = !found.is_null();
            if there {
                let _ = CertFreeCertificateContext(Some(found));
            }
            there
        }
    }

    /// Takes every certificate of PixelPerch's out (earlier ones too).
    fn clear(&self) -> Result<()> {
        unsafe {
            let mut last: Option<*const CERT_CONTEXT> = None;
            loop {
                let found = CertFindCertificateInStore(self.0, X509_ASN_ENCODING | PKCS_7_ASN_ENCODING, 0, CERT_FIND_SUBJECT_STR_W, Some(SUBJECT.as_ptr().cast()), last);
                if found.is_null() {
                    return Ok(());
                }
                // Deleting frees what it is given; the search goes on from `found`.
                CertDeleteCertificateFromStore(CertDuplicateCertificateContext(Some(found)))?;
                last = Some(found);
            }
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = unsafe { CertCloseStore(Some(self.0), 0) };
    }
}

pub fn trusted() -> bool {
    Store::open(false).is_ok_and(|s| s.has_ours())
}

/// As an administrator (`--trust`, `--untrust`): only this very certificate,
/// so nothing else can be slipped in.
pub fn trust(on: bool) -> Result<()> {
    let s = Store::open(true)?;
    s.clear()?;
    if on { unsafe { CertAddEncodedCertificateToStore(Some(s.0), X509_ASN_ENCODING, CERTIFICATE, CERT_STORE_ADD_REPLACE_EXISTING, None) } } else { Ok(()) }
}

/// Runs this exe with `arg` as an administrator, and waits for it.
fn as_admin(arg: &str) -> Outcome {
    let Ok(exe) = std::env::current_exe() else { return Outcome::Failed("no path".into()) };
    let (file, args) = (HSTRING::from(exe.as_path()), HSTRING::from(arg));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            return if e.code() == ERROR_CANCELLED.to_hresult() { Outcome::Declined } else { Outcome::Failed(e.message().to_string()) };
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if code == 0 { Outcome::Done } else { Outcome::Failed(crate::i18n::tr("Windows didn't take the certificate").into()) }
    }
}

fn registered() -> Vec<Package> {
    let all = PackageManager::new().and_then(|m| m.FindPackagesByUserSecurityIdNamePublisher(&HSTRING::new(), &NAME.into(), &PUBLISHER.into()));
    all.map(|v| v.into_iter().collect()).unwrap_or_default()
}

/// This package, for the exe in `dir`.
fn is_current(p: &Package, dir: &Path) -> bool {
    let version = p.Id().and_then(|i| i.Version()).map(|v| (v.Major, v.Minor, v.Build, v.Revision));
    let at = p.EffectiveExternalPath().map(|s| s.to_string_lossy());
    version.is_ok_and(|v| v == VERSION) && at.is_ok_and(|a| same_folder(&a, &dir.to_string_lossy()))
}

fn same_folder(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.trim_end_matches('\\').to_lowercase();
    plain(a) == plain(b)
}

/// `file:///` URI for a local path, percent-encoded so spaces and non-ASCII
/// characters survive `Uri::CreateUri`.
fn file_uri(p: &Path) -> String {
    let raw = p.to_string_lossy().replace('\\', "/");
    let raw = raw.strip_prefix("//?/").unwrap_or(&raw);
    let mut out = String::from("file:///");
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn add(dir: &Path) -> Result<()> {
    for p in registered() {
        PackageManager::new()?.RemovePackageAsync(&p.Id()?.FullName()?)?.join()?;
    }
    let file = std::env::temp_dir().join(format!("PixelPerch-{}.msix", std::process::id()));
    std::fs::write(&file, PACKAGE).map_err(|e| Error::new(HRESULT(-1), e.to_string()))?;
    let uri = |p: &Path| Uri::CreateUri(&HSTRING::from(file_uri(p)));
    let done = (|| {
        let how = AddPackageOptions::new()?;
        how.SetExternalLocationUri(&uri(dir)?)?;
        let r = PackageManager::new()?.AddPackageByUriAsync(&uri(&file)?, &how)?.join()?;
        if r.IsRegistered()? { Ok(()) } else { Err(Error::new(r.ExtendedErrorCode()?, r.ErrorText()?.to_string_lossy())) }
    })();
    let _ = std::fs::remove_file(&file);
    done
}

/// Gives the exe in `dir` its identity; it counts from its next start on.
/// `ask`: an administrator may be asked for.
pub fn register(dir: &Path, ask: bool) -> Outcome {
    if crate::store::STORE || registered().iter().any(|p| is_current(p, dir)) {
        return Outcome::Done;
    }
    if !trusted() {
        match ask.then(|| as_admin(TRUST)) {
            Some(Outcome::Done) => {}
            Some(other) => return other,
            None => return Outcome::Declined,
        }
    }
    match add(dir) {
        Ok(()) => Outcome::Done,
        Err(e) => {
            log::debug(&format!("identity: {e}"));
            Outcome::Failed(e.message().to_string())
        }
    }
}

/// The same exe, its manifest naming the real package instead of the setup
/// one, written over itself. A running exe can be renamed (and so replaced)
/// on Windows; the new file counts from the next start on.
fn patch_self(exe: &Path, dir: &Path) -> std::result::Result<(), String> {
    let name = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name != "pixelperch.exe" {
        return Err(crate::i18n::tr("Rename the exe to pixelperch.exe, then try again").into());
    }
    let bytes = std::fs::read(exe).map_err(|e| crate::i18n::trf("This file can't be read: {}", &[&e]).to_string())?;
    let program = belonging(&bytes, true)?;
    if program == bytes {
        return Ok(());
    }
    let new = dir.join("pixelperch.new.exe");
    std::fs::write(&new, &program).map_err(|e| e.to_string())?;
    let old = dir.join("pixelperch.old.exe");
    let _ = std::fs::remove_file(&old);
    if let Err(e) = std::fs::rename(exe, &old) {
        let _ = std::fs::remove_file(&new);
        return Err(format!("{}: {e}", crate::i18n::tr("Can't replace the app")));
    }
    if let Err(e) = std::fs::rename(&new, exe) {
        let _ = std::fs::rename(&old, exe);
        let _ = std::fs::remove_file(&new);
        return Err(format!("{}: {e}", crate::i18n::tr("Can't replace the app")));
    }
    Ok(())
}

/// One-click setup from Settings: patches this exe to carry the package
/// identity and registers the sparse package for its folder (one
/// administrator question for the certificate). `Outcome::Done` means the
/// app must be restarted for the identity to count.
pub fn enable() -> Outcome {
    if crate::store::STORE {
        return Outcome::Done;
    }
    let Ok(exe) = std::env::current_exe() else { return Outcome::Failed("can't find the app".into()) };
    let Some(dir) = exe.parent().map(Path::to_path_buf) else { return Outcome::Failed("can't find the app's folder".into()) };
    // The certificate comes first: if the administrator prompt is declined
    // (or fails), nothing on disk has been changed yet.
    if !trusted() {
        match as_admin(TRUST) {
            Outcome::Done => {}
            other => return other,
        }
    }
    if !crate::notifications::listener::has_package_identity()
        && let Err(e) = patch_self(&exe, &dir)
    {
        return Outcome::Failed(e);
    }
    register(&dir, false)
}

/// A swapped-out exe from the last setup/enable goes at the next start.
pub fn tidy(dir: &Path) {
    let old = dir.join("pixelperch.old.exe");
    if old.exists() {
        let _ = std::fs::remove_file(&old);
    }
    let new = dir.join("pixelperch.new.exe");
    if new.exists() {
        let _ = std::fs::remove_file(&new);
    }
}

/// What an administrator run is for; None: it is the app.
pub fn job(args: &[String]) -> Option<bool> {
    match args.first().map(String::as_str) {
        Some(TRUST) => Some(true),
        Some(UNTRUST) => Some(false),
        _ => None,
    }
}

/// Does it; the exit code.
pub fn run(on: bool) -> i32 {
    match trust(on) {
        Ok(()) => 0,
        Err(e) => {
            log::debug(&format!("setup: {e}"));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_changes_sides_and_back() {
        let setup = include_bytes!("../res/app.manifest");
        let app = belonging(setup, true).unwrap();
        assert_ne!(app, setup);
        assert_eq!(belonging(&app, true).unwrap(), app);
        assert_eq!(belonging(&app, false).unwrap(), setup);
        assert!(belonging(b"something else", true).is_err());
    }

    #[test]
    fn folders_are_the_same_whatever_their_case() {
        assert!(same_folder(r"C:\A\PixelPerch\", r"c:\a\pixelperch"));
        assert!(!same_folder(r"C:\A\PixelPerch", r"C:\A"));
    }

    #[test]
    fn file_uris_are_encoded() {
        assert_eq!(file_uri(Path::new(r"C:\A B\p")), "file:///C:/A%20B/p");
        assert_eq!(file_uri(Path::new(r"\\?\D:\work\p")), "file:///D:/work/p");
    }
}
