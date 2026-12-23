//! Which program addresses to write to are opened with, on the desktop.
//! <https://specifications.freedesktop.org/mime-apps-spec/latest/>

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{config_home, data_home, write_private};
use crate::tr;

const OURS: &str = "se.kuvert.Kuvert.desktop";
const MAILTO: &str = "x-scheme-handler/mailto";
const GROUP: &str = "[Default Applications]";

fn list(name: &str, or: &str) -> Vec<PathBuf> {
    let v = std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| or.into());
    v.split(':').map(PathBuf::from).filter(|p| p.is_absolute()).collect()
}

/// Where programs are told of.
fn applications() -> Vec<PathBuf> {
    std::iter::once(data_home()).chain(list("XDG_DATA_DIRS", "/usr/local/share:/usr/share")).map(|d| d.join("applications")).collect()
}

/// The files that say it, with the one that counts most first.
fn files() -> Vec<PathBuf> {
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    let names: Vec<String> = desktops
        .split(':')
        .filter(|d| !d.is_empty() && !d.contains('/'))
        .map(|d| format!("{d}-mimeapps.list"))
        .chain(["mimeapps.list".into()])
        .collect();
    let mut dirs = vec![config_home()];
    dirs.extend(list("XDG_CONFIG_DIRS", "/etc/xdg"));
    dirs.extend(applications());
    dirs.iter().flat_map(|d| names.iter().map(|n| d.join(n))).collect()
}

pub fn is_ours() -> bool {
    files().iter().find_map(|p| said(&fs::read_to_string(p).ok()?)).is_some_and(|s| s == OURS)
}

/// The user's own files, never those of the computer.
pub fn set(on: bool) -> Result<(), String> {
    if on && !applications().iter().any(|d| d.join(OURS).exists()) {
        return Err(tr("Kuvert är inte installerat, bara startat.", "Kuvert is not installed, only started.").into());
    }
    let home = config_home();
    for p in files().into_iter().filter(|p| p.parent() == Some(&home)) {
        let old = match fs::read_to_string(&p) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", p.display())),
        };
        // That of one desktop is only changed if it says something else
        if !p.ends_with("mimeapps.list") && said(&old).is_none() {
            continue;
        }
        let new = with(&old, on);
        if new != old {
            put(&p, &new).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    Ok(())
}

/// It may be a link to somewhere else, which it then stays.
fn put(p: &Path, s: &str) -> std::io::Result<()> {
    write_private(&fs::canonicalize(p).unwrap_or_else(|_| p.into()), s.as_bytes())
}

fn ours_to_say(line: &str) -> Option<&str> {
    let (k, v) = line.split_once('=')?;
    (k.trim() == MAILTO).then_some(v)
}

fn said(s: &str) -> Option<String> {
    let mut inside = false;
    s.lines().find_map(|l| {
        if l.trim_start().starts_with('[') {
            inside = l.trim() == GROUP;
        }
        let first = ours_to_say(l).filter(|_| inside)?.split(';').next()?.trim();
        (!first.is_empty()).then(|| first.to_string())
    })
}

/// All else in the file is as it was.
fn with(s: &str, on: bool) -> String {
    let line = format!("{MAILTO}={OURS}");
    let (mut v, mut inside, mut done) = (vec![], false, !on);
    for l in s.lines() {
        if l.trim_start().starts_with('[') {
            inside = l.trim() == GROUP;
            v.push(l.to_string());
            if inside && !done {
                v.push(line.clone());
                done = true;
            }
            continue;
        }
        match ours_to_say(l).filter(|_| inside) {
            // Another program's is put back by choosing it, not by this
            Some(old) if !on && !old.split(';').any(|o| o.trim() == OURS) => v.push(l.into()),
            Some(old) if !on => {
                let rest: Vec<&str> = old.split(';').map(str::trim).filter(|o| !o.is_empty() && *o != OURS).collect();
                if !rest.is_empty() {
                    v.push(format!("{MAILTO}={}", rest.join(";")));
                }
            }
            Some(_) => {}
            None => v.push(l.into()),
        }
    }
    if !done {
        if v.last().is_some_and(|l| !l.is_empty()) {
            v.push(String::new());
        }
        v.extend([GROUP.into(), line]);
    }
    let mut s = v.join("\n");
    if !s.is_empty() {
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_one_line() {
        let old = "[Added Associations]\nx-scheme-handler/mailto=a.desktop;\n\n[Default Applications]\ntext/plain=b.desktop\nx-scheme-handler/mailto=a.desktop;c.desktop\n";
        assert_eq!(said(old).as_deref(), Some("a.desktop"));
        let new = with(old, true);
        assert_eq!(said(&new).as_deref(), Some(OURS));
        assert_eq!(
            new,
            "[Added Associations]\nx-scheme-handler/mailto=a.desktop;\n\n[Default Applications]\nx-scheme-handler/mailto=se.kuvert.Kuvert.desktop\ntext/plain=b.desktop\n"
        );
        assert_eq!(with(&new, true), new);
        assert_eq!(said(&with(&new, false)), None);
        // That of another is left
        assert_eq!(with(old, false), old);
        assert_eq!(with("", true), "[Default Applications]\nx-scheme-handler/mailto=se.kuvert.Kuvert.desktop\n");
        assert_eq!(with("", false), "");
        assert_eq!(said(&with("[Added Associations]\na=b", true)).as_deref(), Some(OURS));
        assert_eq!(said("[Added Associations]\nx-scheme-handler/mailto=a.desktop"), None);
    }

    #[test]
    fn a_link_stays_one() {
        let d = tempfile::tempdir().unwrap();
        let (real, link) = (d.path().join("real"), d.path().join("link"));
        fs::write(&real, "x").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        put(&link, "y").unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), "y");
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    }
}
