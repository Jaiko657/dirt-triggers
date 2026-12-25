//! Switches on the game's telemetry in hardware_settings_config.xml.
use std::io;
use std::path::PathBuf;

pub fn game_config() -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath};
    let mut p: *mut u16 = std::ptr::null_mut();
    let docs = unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_Documents, 0, std::ptr::null_mut(), &mut p);
        let s = if hr == 0 && !p.is_null() {
            let len = (0..).take_while(|&i| *p.add(i) != 0).count();
            Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)))
        } else {
            None
        };
        CoTaskMemFree(p as _);
        s?
    };
    Some(PathBuf::from(docs).join(r"My Games\DiRT Rally 2.0\hardwaresettings\hardware_settings_config.xml"))
}

#[derive(Debug, PartialEq)]
pub enum Patch {
    AlreadyOn,
    Changed(String),
    Unknown,
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    tag[start..].split('"').next()
}

pub fn patch(xml: &str, port: u16) -> Patch {
    let line = format!(r#"<udp enabled="true" extradata="3" ip="127.0.0.1" port="{port}" delay="1" />"#);
    if let Some(a) = xml.find("<udp ") {
        let Some(len) = xml[a..].find('>') else { return Patch::Unknown };
        let tag = &xml[a..a + len + 1];
        if !tag.ends_with("/>") {
            return Patch::Unknown;
        }
        let port = port.to_string();
        let want = [("enabled", "true"), ("extradata", "3"), ("ip", "127.0.0.1"), ("port", port.as_str())];
        if want.iter().all(|(k, v)| attr(tag, k) == Some(v)) {
            return Patch::AlreadyOn;
        }
        return Patch::Changed(format!("{}{}{}", &xml[..a], line, &xml[a + len + 1..]));
    }
    if let Some(a) = xml.find("<motion_platform>") {
        let at = a + "<motion_platform>".len();
        return Patch::Changed(format!("{}\r\n\t\t{}{}", &xml[..at], line, &xml[at..]));
    }
    Patch::Unknown
}

/// Returns a sentence describing what happened. Keeps a backup of the original file.
pub fn enable_telemetry(port: u16) -> io::Result<String> {
    let Some(path) = game_config().filter(|p| p.exists()) else {
        return Ok("game settings not found yet: start the game once, then telemetry is switched on next time".into());
    };
    let xml = std::fs::read_to_string(&path)?;
    match patch(&xml, port) {
        Patch::AlreadyOn => Ok("telemetry is on".into()),
        Patch::Unknown => Ok(format!("could not recognise {}; telemetry was not changed", path.display())),
        Patch::Changed(new) => {
            let backup = path.with_extension("xml.dirt-triggers-backup");
            if !backup.exists() {
                std::fs::copy(&path, &backup)?;
            }
            std::fs::write(&path, new)?;
            Ok(format!("telemetry switched on (original kept as {})", backup.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STOCK: &str = "<hardware>\r\n\t<motion_platform>\r\n\t\t<dbox enabled=\"true\" />\r\n\t\t<udp enabled=\"false\" extradata=\"0\" ip=\"127.0.0.1\" port=\"20777\" delay=\"1\" />\r\n\t\t<custom_udp enabled=\"false\" />\r\n\t</motion_platform>\r\n</hardware>";

    #[test]
    fn switches_on_and_touches_nothing_else() {
        let Patch::Changed(new) = patch(STOCK, 20777) else { panic!() };
        assert_eq!(new, STOCK.replace(r#"enabled="false" extradata="0""#, r#"enabled="true" extradata="3""#));
        assert_eq!(patch(&new, 20777), Patch::AlreadyOn);
    }

    #[test]
    fn adds_the_line_when_missing() {
        let Patch::Changed(new) = patch("<motion_platform>\r\n</motion_platform>", 20777) else { panic!() };
        assert_eq!(patch(&new, 20777), Patch::AlreadyOn);
        assert!(new.ends_with("\r\n</motion_platform>"));
    }

    #[test]
    fn leaves_unknown_files_alone() {
        assert_eq!(patch("<other/>", 20777), Patch::Unknown);
        assert_eq!(patch("<udp enabled=\"false\"></udp>", 20777), Patch::Unknown);
    }
}
