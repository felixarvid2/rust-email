//! The signs of the interface: one family (the same as Hylla's), drawn as round lines on 24 × 24
//! with a light tone in the shapes that have an inside. They go by the names
//! of the freedesktop icons, so that one that is not here comes from the theme.

/// `~` stands for the light tone.
pub fn body(name: &str) -> Option<&'static str> {
    Some(match name {
        // Places
        "document-open-recent-symbolic" => r#"<circle ~ cx="12" cy="12" r="8.500"/><path d="M12 7.200V12l3.200 2"/>"#,
        "user-trash-symbolic" => {
            r#"<path ~ d="m6 7 .8 11.600a2 2 0 0 0 2 1.900h6.400a2 2 0 0 0 2-1.900L18 7"/><path d="M4 7h16M9 6.800V5.300a1.800 1.800 0 0 1 1.800-1.800h2.400A1.800 1.800 0 0 1 15 5.300v1.500"/>"#
        }
        "edit-delete-symbolic" => {
            r#"<path ~ d="m6 7 .8 11.600a2 2 0 0 0 2 1.900h6.400a2 2 0 0 0 2-1.900L18 7"/><path d="M4 7h16M9 6.800V5.300a1.800 1.800 0 0 1 1.800-1.800h2.400A1.800 1.800 0 0 1 15 5.300v1.500M10 11.700l4 4M14 11.700l-4 4"/>"#
        }
        "folder-documents-symbolic" => {
            r#"<path ~ d="M7.500 3.500h5.700a2 2 0 0 1 1.400.6l3.800 3.800a2 2 0 0 1 .6 1.400V18a2.500 2.500 0 0 1-2.500 2.500h-9A2.500 2.500 0 0 1 5 18V6a2.500 2.500 0 0 1 2.500-2.500z"/><path d="M9 12.500h6M9 16.200h3.700"/>"#
        }
        "folder-download-symbolic" => {
            r#"<path d="M12 3.700v11M7.500 10.500l4.500 4.500 4.500-4.500"/><path d="M4 15.500v2.300a2.700 2.700 0 0 0 2.700 2.700h10.600a2.700 2.700 0 0 0 2.700-2.700v-2.300"/>"#
        }
        "folder-pictures-symbolic" => {
            r#"<rect ~ x="3.500" y="4" width="17" height="16" rx="3.200"/><circle cx="9" cy="9.200" r="1.500"/><path d="m4 17.300 4.300-3.900a1.500 1.500 0 0 1 2 0l2 1.900 2.300-2a1.500 1.500 0 0 1 2 0l3.700 3.300"/>"#
        }
        "folder-symbolic" => {
            r#"<path ~ d="M3.500 7.200a2.700 2.700 0 0 1 2.700-2.700h2.900a2.500 2.500 0 0 1 1.800.8l1.400 1.500h5.500a2.700 2.700 0 0 1 2.700 2.700v7.300a2.700 2.700 0 0 1-2.700 2.700H6.200a2.700 2.700 0 0 1-2.700-2.700z"/>"#
        }
        // What is done
        "edit-copy-symbolic" => {
            r#"<rect ~ x="8.500" y="8.500" width="12" height="12" rx="2.700"/><path d="M15.500 8.300V6.200a2.700 2.700 0 0 0-2.700-2.700H6.200a2.700 2.700 0 0 0-2.700 2.700v6.600a2.700 2.700 0 0 0 2.700 2.700h2.100"/>"#
        }
        "edit-symbolic" => {
            r#"<path ~ d="m4.200 19.800.9-4.200a2 2 0 0 1 .5-1L15.800 4.500a2.300 2.300 0 0 1 3.300 0l.4.400a2.300 2.300 0 0 1 0 3.300L9.400 18.400a2 2 0 0 1-1 .5z"/><path d="m13.700 6.700 3.600 3.600"/>"#
        }
        "edit-undo-symbolic" => r#"<path d="M4.500 9.300h9.700a5.200 5.200 0 0 1 0 10.400H9M8.500 5.200 4.400 9.300l4.100 4.100"/>"#,
        "edit-redo-symbolic" => r#"<path d="M19.500 9.300H9.800a5.200 5.200 0 0 0 0 10.400H15M15.500 5.200l4.100 4.100-4.100 4.100"/>"#,
        "edit-clear-symbolic" => r#"<circle ~ cx="12" cy="12" r="8.500"/><path d="m9.300 9.300 5.400 5.400M14.700 9.300l-5.400 5.400"/>"#,
        "edit-find-symbolic" | "system-search-symbolic" => {
            r#"<circle ~ cx="10.700" cy="10.700" r="6.700"/><path d="m15.700 15.700 4.600 4.600"/>"#
        }
        "document-properties-symbolic" => r#"<circle ~ cx="12" cy="12" r="8.500"/><path d="M12 11.300v4.700M12 8h.01"/>"#,
        "image-red-eye-symbolic" => {
            r#"<path ~ d="M2.900 12.900a2 2 0 0 1 0-1.800C4.700 7.700 8 5.500 12 5.500s7.300 2.200 9.100 5.600a2 2 0 0 1 0 1.800c-1.800 3.400-5.100 5.600-9.100 5.600s-7.300-2.200-9.100-5.600z"/><circle cx="12" cy="12" r="2.700"/>"#
        }
        "insert-link-symbolic" => {
            r#"<path d="M10 13.700a4.300 4.300 0 0 0 6.300.3l2.700-2.700a4.300 4.300 0 0 0-6.100-6.100l-1.300 1.200M14 10.300a4.300 4.300 0 0 0-6.300-.3L5 12.700a4.300 4.300 0 0 0 6.100 6.100l1.300-1.200"/>"#
        }
        "insert-text-symbolic" => {
            r#"<path d="M5 7.200V6a1.300 1.300 0 0 1 1.300-1.300h11.400A1.300 1.300 0 0 1 19 6v1.200M12 4.700v14.600M9.300 19.300h5.400"/>"#
        }
        "media-playback-start-symbolic" => {
            r#"<path d="M8 6.300v11.400a1 1 0 0 0 1.500.9l9.300-5.700a1 1 0 0 0 0-1.700L9.500 5.400a1 1 0 0 0-1.500.9z" fill="currentColor"/>"#
        }
        "system-lock-screen-symbolic" => {
            r#"<rect ~ x="5" y="10.500" width="14" height="10" rx="2.700"/><path d="M8 10.300V8a4 4 0 0 1 8 0v2.300M12 14.500v2"/>"#
        }
        "input-keyboard-symbolic" => {
            r#"<rect ~ x="2.500" y="6" width="19" height="12.500" rx="2.900"/><path d="M6.700 10.200h.01M10.200 10.200h.01M13.800 10.200h.01M17.300 10.200h.01M8.500 14.500h7"/>"#
        }
        "emblem-system-symbolic" => {
            r#"<path d="M4 7.500h8M17.700 7.500H20M4 16.500h2.300M12 16.500h8"/><circle ~ cx="15" cy="7.500" r="2.700"/><circle ~ cx="9" cy="16.500" r="2.700"/>"#
        }
        "dialog-warning-symbolic" => {
            r#"<path ~ d="M10.300 4.700 3 17.400a2 2 0 0 0 1.700 3h14.600a2 2 0 0 0 1.700-3L13.700 4.700a2 2 0 0 0-3.400 0z"/><path d="M12 9.700v4M12 17h.01"/>"#
        }
        // Arrows and marks
        "go-next-symbolic" => r#"<path d="m9.500 5.500 6.500 6.500-6.500 6.500"/>"#,
        "go-previous-symbolic" => r#"<path d="M14.500 5.500 8 12l6.500 6.500"/>"#,
        "go-up-symbolic" => r#"<path d="M12 19.300V5M6 10.800 12 4.800l6 6"/>"#,
        "go-jump-symbolic" => r#"<path d="M4.700 12h14.300M13.200 6l6 6-6 6"/>"#,
        "pan-down-symbolic" => r#"<path d="m5.500 9 6.500 6.500L18.500 9"/>"#,
        "pan-up-symbolic" => r#"<path d="m5.500 15 6.500-6.500 6.500 6.500"/>"#,
        "list-add-symbolic" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "list-remove-symbolic" => r#"<path d="M5 12h14"/>"#,
        "object-select-symbolic" => r#"<path stroke-width="2.900" d="m5.500 12.700 4.300 4.300 8.900-9.700"/>"#,
        "window-close-symbolic" => r#"<path d="m6.300 6.300 11.400 11.400M17.700 6.300 6.300 17.700"/>"#,
        "open-menu-symbolic" => r#"<path d="M4.500 7h15M4.500 12h15M4.500 17h15"/>"#,
        "view-refresh-symbolic" => r#"<path d="M19.500 12.500a7.500 7.500 0 1 1-2.300-6L19.500 8.700M19.700 4.300v4.500h-4.500"/>"#,
        "view-fullscreen-symbolic" => {
            r#"<path d="M4 9V6.700A2.700 2.700 0 0 1 6.700 4H9M15 4h2.300A2.700 2.700 0 0 1 20 6.700V9M20 15v2.300a2.700 2.700 0 0 1-2.700 2.700H15M9 20H6.700A2.700 2.700 0 0 1 4 17.300V15"/>"#
        }
        "window-pop-out-symbolic" => {
            r#"<path d="M14 4h6v6M19.700 4.300 11.500 12.500M18.500 14v3.300a2.700 2.700 0 0 1-2.700 2.700H6.700A2.700 2.700 0 0 1 4 17.300V8.200a2.700 2.700 0 0 1 2.700-2.700H10"/>"#
        }
        "kuvert:sidebar" => {
            r#"<path ~ stroke="none" d="M9.500 4.500H6.700a3.200 3.200 0 0 0-3.200 3.200v8.600a3.200 3.200 0 0 0 3.200 3.200h2.800z"/><rect x="3.500" y="4.500" width="17" height="15" rx="3.200"/><path d="M9.500 4.500v15"/>"#
        }
        // Kuvert's own
        "kuvert:mail" => r#"<rect ~ x="3" y="5" width="18" height="14" rx="3"/><path d="m4 7.500 6.500 5a2.500 2.500 0 0 0 3 0l6.500-5"/>"#,
        "kuvert:mail-open" => {
            r#"<path ~ d="M3.500 10.300 10.400 5a2.600 2.600 0 0 1 3.200 0l6.900 5.300v6.500a2.700 2.700 0 0 1-2.700 2.700H6.200a2.700 2.700 0 0 1-2.700-2.700z"/><path d="m4 10.800 6.500 4.300a2.600 2.600 0 0 0 3 0l6.500-4.300"/>"#
        }
        "kuvert:inbox" => {
            r#"<path ~ d="M3.500 13.500 5.700 6.700a2.700 2.700 0 0 1 2.600-1.900h7.400a2.700 2.700 0 0 1 2.600 1.900l2.200 6.800v3.300a2.700 2.700 0 0 1-2.700 2.700H6.200a2.700 2.700 0 0 1-2.700-2.700z"/><path d="M3.700 13.500h4.100l1.200 2.300h6l1.200-2.300h4.100"/>"#
        }
        "kuvert:sent" => {
            r#"<path ~ d="M20.300 4.800 14.600 19.600a.9.9 0 0 1-1.700 0l-2.500-6-6-2.500a.9.9 0 0 1 0-1.700l14.800-5.700a.9.9 0 0 1 1.100 1.100z"/><path d="m10.500 13.500 4.200-4.200"/>"#
        }
        "kuvert:archive" => {
            r#"<rect ~ x="3.500" y="4.500" width="17" height="4.700" rx="1.500"/><path ~ d="M5 9.200v7.600a2.700 2.700 0 0 0 2.700 2.700h8.600a2.700 2.700 0 0 0 2.700-2.700V9.200"/><path d="M10 13h4"/>"#
        }
        "kuvert:spam" => {
            r#"<path ~ d="M8.900 3.500h6.200a1.500 1.500 0 0 1 1 .4l4 4a1.500 1.500 0 0 1 .4 1v6.200a1.500 1.500 0 0 1-.4 1l-4 4a1.500 1.500 0 0 1-1 .4H8.900a1.500 1.500 0 0 1-1-.4l-4-4a1.500 1.500 0 0 1-.4-1V8.900a1.500 1.500 0 0 1 .4-1l4-4a1.500 1.500 0 0 1 1-.4z"/><path d="M12 8v4.500M12 15.800h.01"/>"#
        }
        "kuvert:snooze" => r#"<circle ~ cx="12" cy="13" r="7.500"/><path d="M12 9v4.200l2.700 1.700M4 6.300 6.700 4M20 6.300 17.300 4"/>"#,
        "kuvert:reply" => r#"<path d="M9.500 5.500 4 11l5.500 5.500"/><path d="M4.500 11h9a6 6 0 0 1 6 6v1.500"/>"#,
        "kuvert:reply-all" => {
            r#"<path d="M12.500 5.500 7 11l5.500 5.500M7.700 5.700 2.500 11l5.200 5.300"/><path d="M7.500 11H15a5.500 5.500 0 0 1 5.500 5.500v2"/>"#
        }
        "kuvert:forward" => r#"<path d="M14.500 5.500 20 11l-5.500 5.500"/><path d="M19.500 11h-9a6 6 0 0 0-6 6v1.500"/>"#,
        "kuvert:star" => {
            r#"<path d="M11.100 4.300a1 1 0 0 1 1.800 0l2 4 4.400.7a1 1 0 0 1 .6 1.700l-3.200 3.100.8 4.400a1 1 0 0 1-1.500 1.100l-4-2.100-4 2.100a1 1 0 0 1-1.500-1.100l.8-4.400-3.200-3.100a1 1 0 0 1 .6-1.700l4.400-.7z"/>"#
        }
        "kuvert:starred" => {
            r#"<path fill="currentColor" d="M11.100 4.300a1 1 0 0 1 1.800 0l2 4 4.400.7a1 1 0 0 1 .6 1.700l-3.200 3.100.8 4.400a1 1 0 0 1-1.500 1.100l-4-2.100-4 2.100a1 1 0 0 1-1.500-1.100l.8-4.400-3.200-3.100a1 1 0 0 1 .6-1.700l4.400-.7z"/>"#
        }
        "kuvert:clip" => {
            r#"<path d="m19.500 11.300-7.600 7.600a4.700 4.700 0 0 1-6.700-6.700l8-8a3.100 3.100 0 0 1 4.500 4.400l-7.900 7.900a1.600 1.600 0 0 1-2.300-2.200l7-7"/>"#
        }
        "kuvert:write" => {
            r#"<path d="M12.500 4.500H7.200a2.700 2.700 0 0 0-2.700 2.700v9.600a2.700 2.700 0 0 0 2.700 2.700h9.600a2.700 2.700 0 0 0 2.700-2.700v-5.300"/><path ~ d="M17.200 3.900a1.900 1.900 0 0 1 2.700 0l.2.200a1.900 1.900 0 0 1 0 2.700l-7.200 7.200-3.300.8.7-3.500z"/>"#
        }
        "kuvert:shield" => {
            r#"<path ~ d="M11.200 3.700a2.500 2.500 0 0 1 1.600 0l5.500 1.900a1.500 1.500 0 0 1 1 1.400v4.500c0 4.300-2.800 7.300-6.500 8.800a2.200 2.200 0 0 1-1.600 0c-3.700-1.500-6.500-4.500-6.500-8.800V7a1.500 1.500 0 0 1 1-1.400z"/><path d="m9 12 2.200 2.200 4-4.300"/>"#
        }
        "kuvert:danger" => {
            r#"<path ~ d="M11.200 3.700a2.500 2.500 0 0 1 1.600 0l5.500 1.900a1.500 1.500 0 0 1 1 1.400v4.500c0 4.300-2.800 7.300-6.500 8.800a2.200 2.200 0 0 1-1.600 0c-3.700-1.500-6.500-4.500-6.500-8.800V7a1.500 1.500 0 0 1 1-1.400z"/><path d="M12 8.300v4.200M12 15.700h.01"/>"#
        }
        "kuvert:bell" => {
            r#"<path ~ d="M6.500 10.200a5.500 5.500 0 0 1 11 0c0 4 1.200 5.200 2 6.100a.7.700 0 0 1-.5 1.200H5a.7.700 0 0 1-.5-1.200c.8-.9 2-2.100 2-6.100z"/><path d="M10.200 20.300a2.300 2.300 0 0 0 3.600 0"/>"#
        }
        "kuvert:news" => {
            r#"<path ~ d="M4 6.700A1.700 1.700 0 0 1 5.700 5h9.600A1.700 1.700 0 0 1 17 6.700V17a2.500 2.500 0 0 0 2.500 2.500H6.500A2.500 2.500 0 0 1 4 17z"/><path d="M17 9.500h2a1.500 1.500 0 0 1 1.500 1.500v6a2 2 0 0 1-2 2.500M7.300 9h6.200M7.300 12.300h6.200M7.300 15.600h3.500"/>"#
        }
        "kuvert:translate" => {
            r#"<path d="M4 6.500h9M8.500 4.300v2.200M11 6.500c-.8 3.700-3 6-6.500 7.500M6 9c1 2 2.900 3.700 5.500 4.500"/><path ~ d="m11.500 20 4-10 4 10"/><path d="M12.900 16.500h5.200"/>"#
        }
        "kuvert:leave" => {
            r#"<path d="M4.500 12h15M7 7.500 4.500 12 7 16.500"/><circle ~ cx="12" cy="12" r="8.500" stroke-dasharray="3 3.200"/>"#
        }
        "kuvert:agent" => {
            r#"<path ~ d="M10.500 4.200c.8 4.300 2.500 6 6.800 6.800-4.300.8-6 2.500-6.800 6.800-.8-4.300-2.500-6-6.800-6.800 4.300-.8 6-2.500 6.800-6.800z"/><path d="M18.200 15.700v4.600M15.900 18h4.600M18.700 4v3.200M17.100 5.600h3.200"/>"#
        }
        "media-playback-stop-symbolic" => r#"<rect ~ x="6" y="6" width="12" height="12" rx="2.600"/>"#,
        _ => return None,
    })
}

pub fn svg(name: &str) -> Option<String> {
    let body = body(name)?.replace('~', r#"fill="currentColor" fill-opacity=".2""#);
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.900" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    ))
}

#[cfg(test)]
mod tests {
    /// Every icon that the program asks for by name is one of the family.
    #[test]
    fn all_are_drawn() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut n = 0;
        for f in std::fs::read_dir(src).unwrap().flatten() {
            let s = std::fs::read_to_string(f.path()).unwrap();
            for name in s.split('"').filter(|w| w.ends_with("-symbolic") || (w.starts_with("kuvert:") && w.len() > 7)) {
                if name.contains(|c: char| c.is_whitespace()) || name.len() < 10 {
                    continue;
                }
                assert!(super::svg(name).is_some(), "{name}");
                n += 1;
            }
        }
        assert!(n > 60);
    }
}
