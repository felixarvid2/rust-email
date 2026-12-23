//! Files that come with messages: their names are the sender's, and are not
//! to be trusted.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::address::clean;
use crate::config::home;
use crate::tr;

/// A name without folders, tricks or a dot first.
pub fn safe_name(name: &str) -> String {
    let name = clean(name).replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
    let name = name.trim_matches(['.', ' ', '_']);
    if name.is_empty() {
        return tr("bilaga", "attachment").into();
    }
    if name.len() <= 180 {
        return name.into();
    }
    // The ending says what it is, and is kept
    let (stem, end) = name.rsplit_once('.').filter(|(_, e)| e.len() < 12).unwrap_or((name, ""));
    let mut n = 160.min(stem.len());
    while !stem.is_char_boundary(n) {
        n -= 1;
    }
    if end.is_empty() { stem[..n].into() } else { format!("{}.{end}", &stem[..n]) }
}

/// By the name that it is given on the disk, which is what other programs
/// go by.
fn ending(name: &str) -> String {
    let name = safe_name(name).to_lowercase();
    name.rsplit_once('.').map(|(_, e)| e.trim().to_string()).unwrap_or_default()
}

/// What can be opened from here. Anything else is only saved: another
/// program may look inside it, and find that it is something to run.
pub fn opens(name: &str) -> bool {
    const ENDS: [&str; 55] = [
        "pdf", "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "avif", "bmp", "tif", "tiff", "txt", "log", "md", "csv", "tsv", "ics",
        "vcf", "eml", "odt", "ods", "odp", "odg", "rtf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "epub", "zip", "7z", "tar", "gz",
        "tgz", "bz2", "xz", "rar", "zst", "mp3", "m4a", "ogg", "opus", "flac", "wav", "aac", "mp4", "m4v", "mov", "mkv", "webm", "avi",
        "gpx",
    ];
    ENDS.contains(&ending(name).as_str())
}

/// Something to read or write in.
pub fn document(name: &str) -> bool {
    const ENDS: [&str; 20] = [
        "pdf", "txt", "md", "csv", "tsv", "odt", "ods", "odp", "odg", "rtf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "epub", "pages",
        "numbers", "key",
    ];
    ENDS.contains(&ending(name).as_str())
}

/// Programs, and files that can start one.
pub fn risky(name: &str) -> bool {
    const ENDS: [&str; 88] = [
        "appimage",
        "apk",
        "app",
        "bash",
        "bat",
        "bin",
        "chm",
        "cmd",
        "com",
        "cpl",
        "csh",
        "deb",
        "desktop",
        "dll",
        "dmg",
        "docm",
        "dotm",
        "exe",
        "fish",
        "flatpak",
        "flatpakref",
        "flatpakrepo",
        "gadget",
        "hta",
        "htm",
        "html",
        "img",
        "inf",
        "iso",
        "jar",
        "jnlp",
        "js",
        "jse",
        "ksh",
        "lnk",
        "lua",
        "mht",
        "mhtml",
        "mjs",
        "msc",
        "msi",
        "msix",
        "msp",
        "one",
        "php",
        "pif",
        "pl",
        "potm",
        "ppam",
        "ppsm",
        "pptm",
        "ps1",
        "psm1",
        "py",
        "pyc",
        "pyw",
        "pyz",
        "rb",
        "reg",
        "rpm",
        "run",
        "scr",
        "sct",
        "service",
        "sh",
        "shtml",
        "sldm",
        "snap",
        "so",
        "svg",
        "svgz",
        "url",
        "vb",
        "vbe",
        "vbs",
        "vhd",
        "vhdx",
        "wsf",
        "wsh",
        "xht",
        "xhtml",
        "xla",
        "xlam",
        "xll",
        "xlsb",
        "xlsm",
        "xltm",
        "zsh",
    ];
    ENDS.contains(&ending(name).as_str())
}

fn downloads() -> PathBuf {
    let dirs = std::fs::read_to_string(home().join(".config/user-dirs.dirs")).unwrap_or_default();
    dirs.lines()
        .find_map(|l| {
            l.trim().strip_prefix("XDG_DOWNLOAD_DIR=\"")?.strip_suffix('"').map(|p| p.replace("$HOME", &home().to_string_lossy()))
        })
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join("Downloads"))
}

/// A file on the command line, as a link.
pub fn link(a: &str) -> Option<String> {
    if a.starts_with("file://") {
        return Some(a.into());
    }
    let p = Path::new(a).canonicalize().ok().filter(|p| p.is_file())?;
    url::Url::from_file_path(p).ok().map(String::from)
}

/// Files that are dropped on the window, as a list of links.
pub fn dropped(list: &[u8]) -> Vec<PathBuf> {
    let list = String::from_utf8_lossy(list);
    let all = list.lines().map(|l| l.trim_matches(['\0', ' ', '\r'])).filter(|l| !l.starts_with('#'));
    all.filter_map(|l| url::Url::parse(l).ok().filter(|u| u.scheme() == "file")?.to_file_path().ok()).filter(|p| p.is_file()).collect()
}

/// Among the downloads, beside what is there already.
pub fn save(name: &str, data: &[u8]) -> Result<PathBuf, String> {
    save_in(&downloads(), name, data)
}

pub fn save_in(dir: &Path, name: &str, data: &[u8]) -> Result<PathBuf, String> {
    let name = safe_name(name);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (stem, end) = name.rsplit_once('.').map_or((name.as_str(), String::new()), |(s, e)| (s, format!(".{e}")));
    for n in 1..1000 {
        let p = dir.join(if n == 1 { name.clone() } else { format!("{stem} ({n}){end}") });
        // Never over another file, nor through a link; and never as a program
        match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(data).and_then(|()| f.sync_all()) {
                    let _ = std::fs::remove_file(&p);
                    return Err(e.to_string());
                }
                return Ok(p);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(tr("Det finns för många filer med det namnet.", "There are too many files with that name.").into())
}

/// Copies to look at in other programs: for the user only, and gone when
/// the session ends.
pub fn temporary(name: &str, data: &[u8]) -> Result<PathBuf, String> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(crate::config::data_dir);
    let dir = base.join("kuvert").join(crate::secrets::hex(&crate::secrets::random::<6>()?));
    crate::config::private_dir(&dir).map_err(|e| e.to_string())?;
    save_in(&dir, name, data)
}

fn pasted_dir() -> PathBuf {
    crate::config::data_dir().join("pasted")
}

/// A picture that was pasted in a draft: it has to be there as long as the
/// draft is.
pub fn pasted(name: &str, data: &[u8]) -> Result<PathBuf, String> {
    let dir = pasted_dir().join(crate::secrets::hex(&crate::secrets::random::<8>()?));
    crate::config::private_dir(&dir).map_err(|e| e.to_string())?;
    save_in(&dir, name, data)
}

/// Those that no draft has any longer; `kept` is asked about each folder.
pub fn sweep_pasted(kept: impl Fn(&str) -> bool) {
    for d in std::fs::read_dir(pasted_dir()).into_iter().flatten().flatten() {
        if !d.file_name().to_str().is_some_and(&kept) {
            let _ = std::fs::remove_dir_all(d.path());
        }
    }
}

/// What is left of the copies.
pub fn sweep() {
    let session = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir());
    for d in session.into_iter().chain([crate::config::data_dir()]) {
        let _ = std::fs::remove_dir_all(d.join("kuvert"));
    }
}

/// The kind of a file, by its ending: for those that are sent.
pub fn mime(name: &str) -> &'static str {
    let end = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    match end.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "ics" => "text/calendar",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(safe_name("../../etc/passwd"), "etc_passwd");
        assert_eq!(safe_name(".bashrc"), "bashrc");
        assert_eq!(safe_name("a\0b\n.txt"), "ab .txt");
        assert!(!safe_name("..").is_empty() && !safe_name("").contains('/'));
        let long = safe_name(&format!("{}.pdf", "å".repeat(300)));
        assert!(long.len() < 200 && long.ends_with(".pdf"));
    }

    #[test]
    fn what_can_start_something() {
        for bad in ["a.exe", "faktura.pdf.js", "X.DESKTOP", "a.sh ", "rapport.docm", "a.html", "a.html_", "a.jar?", "x.desktop/", "a.mht"] {
            assert!(risky(bad), "{bad}");
        }
        for good in ["a.pdf", "bild.png", "a", "exe", "a.docx"] {
            assert!(!risky(good), "{good}");
        }
        // Cut in the middle, the name ends in something else
        let long = format!("{}.html{}", "a".repeat(155), "x".repeat(40));
        assert!(safe_name(&long).ends_with(".html") && risky(&long));
        assert!(opens("Räkning.PDF") && opens("a.docx") && !opens("Faktura") && !opens("a.pdf.exe") && !opens("a.okänd"));
    }

    #[test]
    fn nothing_is_written_over() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let a = save_in(d.path(), "a.txt", b"1").unwrap();
        let b = save_in(d.path(), "a.txt", b"2").unwrap();
        assert_eq!((std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap()), (b"1".to_vec(), b"2".to_vec()));
        assert!(b.ends_with("a (2).txt"));
        std::os::unix::fs::symlink(d.path().join("mål"), d.path().join("l.txt")).unwrap();
        assert!(save_in(d.path(), "l.txt", b"x").unwrap().ends_with("l (2).txt"));
        assert!(!d.path().join("mål").exists());
        assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn dropped_on_the_window() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("en fil å.txt");
        std::fs::write(&p, "x").unwrap();
        let link = url::Url::from_file_path(&p).unwrap();
        let list =
            format!("# tre\r\n{link}\r\nhttps://a.example/x\r\nfile:///finns/inte\r\n{}\r\n", url::Url::from_file_path(d.path()).unwrap());
        assert_eq!(dropped(list.as_bytes()), std::slice::from_ref(&p));
        // And one from the command line
        assert_eq!(dropped(super::link(&p.to_string_lossy()).unwrap().as_bytes()), [p.canonicalize().unwrap()]);
        assert_eq!(super::link("/not/there.eml"), None);
        assert!(dropped(b"\xff\0").is_empty());
    }
}
