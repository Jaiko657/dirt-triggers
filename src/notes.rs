//! Notes left on the map page: on a spot of a stage, or on a run. One line each in `notes.tsv`.
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;

use crate::runs::text;

const FILE: &str = "notes.tsv";
const LONGEST: usize = 4000;
const MOST: usize = 5000;

/// id, stage, run (empty for a spot), metres (empty off the road), x, z, text.
#[derive(Clone, Debug, PartialEq)]
pub struct Note([String; 7]);

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('\r', "")
}

fn unescape(s: &str) -> String {
    let (mut out, mut chars) = (String::new(), s.chars());
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            (_, true) => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(c) => out.push(c),
                None => {}
            },
            _ => out.push(c),
        }
    }
    out
}

impl Note {
    fn parse(line: &str) -> Option<Note> {
        let v: Vec<String> = line.split('\t').map(unescape).collect();
        let n = Note(v.try_into().ok()?);
        let [id, stage, run, d, x, z, body] = &n.0;
        let word = |s: &str| s.len() <= 40 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        let number = |s: &str| s.parse::<f32>().is_ok_and(f32::is_finite);
        let ok = !id.is_empty() && word(id) && word(run) && !stage.is_empty() && stage.len() <= 200 && body.len() <= LONGEST;
        (ok && (d.is_empty() || number(d)) && (!run.is_empty() || (number(x) && number(z)))).then_some(n)
    }

    fn line(&self) -> String {
        self.0.iter().map(|f| escape(f)).collect::<Vec<_>>().join("\t")
    }
}

fn load(dir: &Path) -> io::Result<Vec<Note>> {
    match fs::read_to_string(dir.join(FILE)) {
        Ok(s) => Ok(s.lines().filter_map(Note::parse).collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

pub fn json(dir: &Path) -> io::Result<String> {
    let mut out = String::from("[");
    for (i, n) in load(dir)?.iter().enumerate() {
        let _ = write!(out, "{}{{", if i > 0 { "," } else { "" });
        for (k, (name, v)) in ["id", "stage", "run", "d", "x", "z", "text"].iter().zip(&n.0).enumerate() {
            let _ = write!(out, "{}\"{name}\":", if k > 0 { "," } else { "" });
            text(&mut out, v);
        }
        out.push('}');
    }
    out.push(']');
    Ok(out)
}

/// Adds a note, or replaces the one with the same id. A note without text is removed.
/// `Ok(false)` if the line is not a note.
pub fn save(dir: &Path, line: &str) -> io::Result<bool> {
    let Some(note) = Note::parse(line) else { return Ok(false) };
    let mut all = load(dir)?;
    let at = all.iter().position(|n| n.0[0] == note.0[0]);
    match (at, note.0[6].trim().is_empty()) {
        (Some(i), true) => drop(all.remove(i)),
        (Some(i), false) => all[i] = note,
        (None, true) => {}
        (None, false) if all.len() >= MOST => return Ok(false),
        (None, false) => all.push(note),
    }
    fs::create_dir_all(dir)?;
    let part = dir.join("notes.tsv.part");
    fs::write(&part, all.iter().map(|n| n.line() + "\n").collect::<String>())?;
    fs::rename(part, dir.join(FILE))?;
    Ok(true)
}

/// Runs that have a note, which the recorder must keep.
pub fn runs(dir: &Path) -> io::Result<HashSet<String>> {
    Ok(load(dir)?.into_iter().map(|n| n.0[2].clone()).filter(|r| !r.is_empty()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_added_changed_and_removed() {
        let dir = std::env::temp_dir().join(format!("dirt-triggers-notes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(json(&dir).unwrap(), "[]");
        assert!(save(&dir, "a1\tNZ, Ocean Beach\t\t120.5\t1\t-2\tbrake \"late\"\\nnot here\\\\there").unwrap());
        assert!(save(&dir, "b2\tNZ, Ocean Beach\t20261226-120000\t\t\t\tgood run").unwrap());
        let j = json(&dir).unwrap();
        assert!(j.contains(r#""text":"brake \"late\"\u000anot here\\there""#), "{j}");
        assert_eq!(runs(&dir).unwrap(), HashSet::from(["20261226-120000".to_string()]));
        assert!(save(&dir, "a1\tNZ, Ocean Beach\t\t120.5\t1\t-2\tflat").unwrap());
        assert!(save(&dir, "b2\tNZ, Ocean Beach\t20261226-120000\t\t\t\t ").unwrap());
        assert_eq!(json(&dir).unwrap(), r#"[{"id":"a1","stage":"NZ, Ocean Beach","run":"","d":"120.5","x":"1","z":"-2","text":"flat"}]"#);
    }

    #[test]
    fn nonsense_is_refused() {
        let dir = std::env::temp_dir().join("dirt-triggers-notes-none");
        for line in ["", "a\tb", "a1\tstage\t\t1\tNaN\t2\ttext", "../x\tstage\t\t1\t1\t2\ttext", "a1\tstage\t..\\\\x\t\t\t\ttext"] {
            assert!(!save(&dir, line).unwrap(), "{line}");
        }
        assert!(!dir.exists());
    }
}
