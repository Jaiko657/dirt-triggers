//! Racing one of the game's own ghosts instead of the fastest one.
//!
//! The game keeps one ghost per stage, conditions and car class, in encrypted files in its Steam
//! save. Online it prefers the faster of the saved ghost and the one from its servers, so another
//! ghost only shows while the game is offline. The page notes the chosen ghost in `race.txt`; the
//! next start from Steam puts it in with the game closed, keeps that one game offline
//! (`OFFLINE`), and puts the player's own ghosts back when the game closes.
//!
//! The key for the save is not part of this program. Without `ghost-key.txt` next to it none of
//! this is offered.
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::{decompress_slice_iter_to_slice, decompress_to_vec_zlib};

use crate::setup;

const KEY: &str = "ghost-key.txt";
const NEXT: &str = "race.txt";
const LAST: &str = "race-last.txt";
/// The player's own files while another ghost is in, and `UNDO_LIST`, written last.
const UNDO: &str = "race-undo";
const UNDO_LIST: &str = "list.txt";
const GHOST: &str = "savegame@ghosts#ENDFX-";
/// Size and checksum of every ghost file.
const TABLE: &str = "savegame@ghosts#QKRHMYXE";
const CRC_START: u32 = 0xaf6d_87d2;

/// Makes the game's web requests go to a port where nothing listens. The game uses libcurl, which
/// reads these. Only the game started with them is offline; Steam and everything else are not.
pub const OFFLINE: [(&str, &str); 4] =
    [("ALL_PROXY", "http://127.0.0.1:9"), ("HTTPS_PROXY", "http://127.0.0.1:9"), ("HTTP_PROXY", "http://127.0.0.1:9"), ("NO_PROXY", "")];

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn crc(start: u32, data: &[u8]) -> u32 {
    !data.iter().fold(!start, |mut c, b| {
        c ^= *b as u32;
        for _ in 0..8 {
            c = if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 };
        }
        c
    })
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// AES-256 in ECB mode, block by block as the game does it.
struct Cipher([u8; 32]);

impl Cipher {
    fn load(home: &Path) -> Option<Cipher> {
        let text = fs::read_to_string(home.join(KEY)).ok()?;
        let digits: Vec<u8> = text.trim().chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
        let key: Vec<u8> = digits.chunks(2).map(|d| d[0] << 4 | d.get(1).unwrap_or(&0)).collect();
        (digits.len() == 64).then(|| Cipher(key.try_into().unwrap()))
    }

    fn run(&self, data: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
        use windows_sys::Win32::Security::Cryptography::*;
        if data.is_empty() || data.len() % 16 != 0 {
            return Err(bad("not a save file"));
        }
        let (mut out, mut done) = (vec![0u8; data.len()], 0u32);
        // Status codes: negative is failure.
        let status = unsafe {
            let mut key: BCRYPT_KEY_HANDLE = std::ptr::null_mut();
            let mut s = BCryptGenerateSymmetricKey(BCRYPT_AES_ECB_ALG_HANDLE, &mut key, std::ptr::null_mut(), 0, self.0.as_ptr(), 32, 0);
            if s >= 0 {
                let f = if encrypt { BCryptEncrypt } else { BCryptDecrypt };
                s = f(key, data.as_ptr(), data.len() as u32, std::ptr::null(), std::ptr::null_mut(), 0, out.as_mut_ptr(), out.len() as u32, &mut done, 0);
                BCryptDestroyKey(key);
            }
            s
        };
        if status < 0 || done as usize != data.len() {
            return Err(io::Error::other(format!("cipher failed: {status:#x}")));
        }
        Ok(out)
    }
}

/// Which slot a ghost belongs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Slot {
    stage: u32,
    conditions: u32,
    class: u32,
}

/// Each value follows its name and a type byte, near the end.
const STAGE: [u8; 5] = [0x1e, 0x4e, 0xb8, 0x19, 8];
const CONDITIONS: [u8; 5] = [0xa5, 0xfd, 0x9d, 0xee, 8];
const CLASS: [u8; 5] = [0xd0, 0x6e, 0x92, 0x10, 8];

/// A decrypted, unpacked ghost.
#[derive(Clone, PartialEq, Debug)]
struct Ghost(Vec<u8>);

impl Ghost {
    /// `plain` is the decrypted file without its padding: a 24-byte header ending in the unpacked
    /// size, then zlib.
    fn unpack(plain: &[u8]) -> Option<Ghost> {
        let size = u64::from_le_bytes(plain.get(16..24)?.try_into().ok()?);
        let body = decompress_to_vec_zlib(&plain[24..]).ok()?;
        (body.len() as u64 == size).then_some(Ghost(body))
    }

    fn pack(&self, header: &[u8]) -> Vec<u8> {
        let mut out = header[..16].to_vec();
        out.extend_from_slice(&(self.0.len() as u64).to_le_bytes());
        out.extend(compress_to_vec_zlib(&self.0, 1));
        out
    }

    fn field(&self, name: [u8; 5]) -> Option<usize> {
        self.0.windows(5).rposition(|w| w == name).map(|i| i + 5).filter(|i| i + 4 <= self.0.len())
    }

    fn slot(&self) -> Option<Slot> {
        let get = |name| u32_at(&self.0, self.field(name)?);
        Some(Slot { stage: get(STAGE)?, conditions: get(CONDITIONS)?, class: get(CLASS)? })
    }

    /// The same drive, filed under another slot.
    fn moved(&self, to: Slot) -> Option<Ghost> {
        let mut g = self.clone();
        for (name, v) in [(STAGE, to.stage), (CONDITIONS, to.conditions), (CLASS, to.class)] {
            let at = self.field(name)?;
            g.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        Some(g)
    }

    /// Where the drive starts, a zlib stream with more data after it.
    fn drive_at(&self) -> Option<usize> {
        Some(self.0.windows(2).skip(0x60).position(|w| w == [0x78, 0x01])? + 0x60)
    }

    /// Stage time in milliseconds, from the drive's own header: tag, length, value.
    fn time(&self) -> Option<u32> {
        let at = self.drive_at()?;
        // Its beginning is enough.
        let mut drive = [0u8; 512];
        let _ = decompress_slice_iter_to_slice(&mut drive, std::iter::once(&self.0[at..]), true, false);
        if !drive.starts_with(b"GHST") {
            return None;
        }
        let mut o = 0x35;
        while o + 2 < drive.len() && drive[o] != 0x10 {
            if drive[o] == 4 && drive[o + 1] == 4 {
                return u32_at(&drive, o + 2);
            }
            o += 2 + drive[o + 1] as usize;
        }
        None
    }
}

struct Entry {
    file: String,
    row: usize,
    plain: Vec<u8>,
    slot: Slot,
    time: u32,
    ghost: Ghost,
}

/// The game's ghost files.
struct Save {
    dir: PathBuf,
    cipher: Cipher,
    table: Vec<u8>,
    entries: Vec<Entry>,
}

impl Save {
    fn open(dir: &Path, cipher: Cipher) -> io::Result<Save> {
        let table = cipher.run(&fs::read(dir.join(TABLE))?, false)?;
        let rows: Vec<(u32, u32)> = table_rows(&table).ok_or_else(|| bad("the save's list of files is not as expected"))?;
        let mut entries = Vec::new();
        for f in fs::read_dir(dir)?.flatten() {
            let file = f.file_name().to_string_lossy().into_owned();
            if !file.starts_with(GHOST) {
                continue;
            }
            let mut plain = cipher.run(&fs::read(f.path())?, false)?;
            let len = plain.len();
            let row = rows.iter().position(|(size, sum)| (len.saturating_sub(15)..=len).contains(&(*size as usize)) && crc(CRC_START, &plain[..*size as usize]) == *sum);
            let row = row.ok_or_else(|| bad("a ghost does not match the save's list"))?;
            plain.truncate(rows[row].0 as usize);
            // One we cannot read is left alone.
            let Some(ghost) = Ghost::unpack(&plain) else { continue };
            let (Some(slot), Some(time)) = (ghost.slot(), ghost.time()) else { continue };
            entries.push(Entry { file, row, plain, slot, time, ghost });
        }
        Ok(Save { dir: dir.into(), cipher, table, entries })
    }

    /// The contents of the files to write so that these entries hold these ghosts, the list last.
    fn change(&self, new: &[(usize, Ghost)]) -> io::Result<Vec<(String, Vec<u8>)>> {
        let mut table = self.table.clone();
        let mut files = Vec::new();
        for (i, ghost) in new {
            let e = &self.entries[*i];
            let mut plain = ghost.pack(&e.plain);
            let at = 264 + 12 * e.row;
            table[at + 4..at + 8].copy_from_slice(&(plain.len() as u32).to_le_bytes());
            table[at + 8..at + 12].copy_from_slice(&crc(CRC_START, &plain).to_le_bytes());
            plain.resize(plain.len().next_multiple_of(16), 0);
            files.push((e.file.clone(), self.cipher.run(&plain, true)?));
        }
        let sum = table_sum(&table);
        table[256..260].copy_from_slice(&sum.to_le_bytes());
        files.push((TABLE.into(), self.cipher.run(&table, true)?));
        Ok(files)
    }

    fn write(&self, files: &[(String, Vec<u8>)]) -> io::Result<()> {
        files.iter().try_for_each(|(name, data)| fs::write(self.dir.join(name), data))
    }

    /// The entries that would show this ghost instead of a faster one of the player's own.
    ///
    /// Never a slower one: if the game were online after all it would keep the faster ghost, and
    /// a ghost faster than the player's own time must never be the one it sends to its servers.
    fn replaced_by(&self, ghost: &Entry) -> Vec<usize> {
        let same = |e: &Entry| e.slot.stage == ghost.slot.stage && e.time < ghost.time;
        (0..self.entries.len()).filter(|i| same(&self.entries[*i])).collect()
    }
}

fn table_sum(t: &[u8]) -> u32 {
    crc(crc(CRC_START, &t[..256]), &t[260..])
}

/// Size and checksum of each file. The rows are name, size, checksum, after 256 bytes, the list's
/// own checksum and the number of rows.
fn table_rows(t: &[u8]) -> Option<Vec<(u32, u32)>> {
    if u32_at(t, 256)? != table_sum(t) {
        return None;
    }
    (0..u32_at(t, 260)? as usize).map(|i| Some((u32_at(t, 268 + 12 * i)?, u32_at(t, 272 + 12 * i)?))).collect()
}

/// The local day of a file time, as YYYY-MM-DD.
pub fn day(written: u64) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let time = FILETIME { dwLowDateTime: written as u32, dwHighDateTime: (written >> 32) as u32 };
    let (mut utc, mut t): (SYSTEMTIME, SYSTEMTIME) = unsafe { std::mem::zeroed() };
    let ok = unsafe { FileTimeToSystemTime(&time, &mut utc) != 0 && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut t) != 0 };
    if ok { format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay) } else { String::new() }
}

/// The save folder of the Steam account that played last.
fn save_dir() -> Option<PathBuf> {
    let accounts = fs::read_dir(setup::steam_dir()?.join("userdata")).ok()?;
    let used = |d: &PathBuf| fs::metadata(d.join(TABLE)).and_then(|m| m.modified()).ok();
    accounts.flatten().map(|a| a.path().join(r"690790\remote")).filter(|d| used(d).is_some()).max_by_key(used)
}

/// `home` is the folder of this program.
pub struct Racer {
    home: PathBuf,
    save: PathBuf,
}

/// A ghost as the page knows it: `ghost-<file number>` and its time.
fn number(id: &str) -> Option<u32> {
    id.strip_prefix("ghost-")?.parse().ok()
}

fn is_number(e: &Entry, n: u32) -> bool {
    e.file[GHOST.len()..].split('.').next().is_some_and(|f| f.parse() == Ok(n))
}

impl Racer {
    pub fn new(home: &Path) -> Option<Racer> {
        Cipher::load(home)?;
        Some(Racer { home: home.into(), save: save_dir()? })
    }

    #[cfg(test)]
    fn at(home: &Path, save: &Path) -> Racer {
        Racer { home: home.into(), save: save.into() }
    }

    fn open(&self) -> io::Result<Save> {
        Save::open(&self.save, Cipher::load(&self.home).ok_or_else(|| bad("no key"))?)
    }

    fn undo(&self) -> PathBuf {
        self.home.join(UNDO)
    }

    /// Whether another ghost is in the save now.
    pub fn racing(&self) -> bool {
        self.undo().join(UNDO_LIST).exists()
    }

    /// When the game last wrote the save, unless another ghost is in: then it does not show the
    /// player's own.
    pub fn written(&self) -> Option<u64> {
        use std::os::windows::fs::MetadataExt;
        fs::metadata(self.save.join(TABLE)).ok().filter(|_| !self.racing()).map(|m| m.last_write_time())
    }

    /// The number and the unpacked drive of every ghost, by number.
    pub fn drives(&self) -> io::Result<Vec<(u32, Vec<u8>)>> {
        let drive = |e: &Entry| decompress_to_vec_zlib(&e.ghost.0[e.ghost.drive_at()?..]).ok();
        let number = |e: &Entry| e.file[GHOST.len()..].split('.').next()?.parse().ok();
        let mut all: Vec<_> = self.open()?.entries.iter().filter_map(|e| Some((number(e)?, drive(e)?))).collect();
        all.sort();
        Ok(all)
    }

    /// The ghosts that can be raced, with their times in seconds.
    pub fn choices(&self) -> HashMap<String, f32> {
        // While one is in, the save does not show the player's own.
        if self.racing() {
            return HashMap::new();
        }
        let Ok(save) = self.open() else { return HashMap::new() };
        let id = |e: &Entry| format!("ghost-{}", e.file[GHOST.len()..].split('.').next().unwrap_or(""));
        save.entries.iter().filter(|e| !save.replaced_by(e).is_empty()).map(|e| (id(e), e.time as f32 / 1000.0)).collect()
    }

    /// The ghost for the next start.
    pub fn next(&self) -> Option<String> {
        fs::read_to_string(self.home.join(NEXT)).ok().map(|s| s.trim().to_string()).filter(|s| number(s).is_some())
    }

    /// What happened at the last start: `id<tab>message`.
    pub fn last(&self) -> Option<(String, String)> {
        let s = fs::read_to_string(self.home.join(LAST)).ok()?;
        s.trim().split_once('\t').map(|(a, b)| (a.into(), b.into()))
    }

    /// Chooses a ghost for the next start; an empty id for none. False if it cannot be raced.
    pub fn choose(&self, id: &str) -> io::Result<bool> {
        let file = self.home.join(NEXT);
        if id.is_empty() {
            return if file.exists() { fs::remove_file(file).map(|_| true) } else { Ok(true) };
        }
        if !self.choices().contains_key(id) {
            return Ok(false);
        }
        fs::write(file, id).map(|_| true)
    }

    /// Before the game starts: puts the chosen ghost in. True if the game must be kept offline.
    pub fn before_game(&self) -> bool {
        // A crash or a power cut may have left another ghost in.
        let clean = self.restore();
        let Some(id) = self.next() else { return clean.is_err() };
        // Only for one start.
        let _ = fs::remove_file(self.home.join(NEXT));
        let done = clean.and_then(|_| self.put_in(&id));
        let message = match &done {
            Ok(_) => String::from("ok"),
            Err(e) => e.to_string(),
        };
        let _ = fs::write(self.home.join(LAST), format!("{id}\t{message}"));
        // If something went wrong halfway, offline is the safe side.
        done.is_ok() || self.racing()
    }

    /// After the game has closed.
    pub fn after_game(&self) {
        if let Err(e) = self.restore() {
            let _ = fs::write(self.home.join(LAST), format!("\tyour own ghosts are not back yet: {e}"));
        }
    }

    fn put_in(&self, id: &str) -> io::Result<()> {
        let save = self.open()?;
        let n = number(id).ok_or_else(|| bad("not a ghost"))?;
        let chosen = save.entries.iter().find(|e| is_number(e, n)).ok_or_else(|| bad("this ghost is no longer in the save"))?;
        let replaced = save.replaced_by(chosen);
        if replaced.is_empty() {
            return Err(bad("this ghost is already the fastest on its stage"));
        }
        let new: Vec<(usize, Ghost)> = replaced.iter().filter_map(|i| Some((*i, chosen.ghost.moved(save.entries[*i].slot)?))).collect();
        let files = save.change(&new)?;
        // The way back first: the originals, then the list that makes them count.
        let undo = self.undo();
        fs::create_dir_all(&undo)?;
        for (name, _) in &files {
            fs::copy(save.dir.join(name), undo.join(name))?;
        }
        let list: String = new.iter().map(|(i, _)| format!("{}\t{}\n", save.entries[*i].file, chosen.time)).collect();
        fs::write(undo.join(UNDO_LIST), list)?;
        save.write(&files)?;
        // Read it all back: every file must still match the list.
        if let Err(e) = self.open() {
            self.put_back_as_it_was(&files)?;
            return Err(e);
        }
        Ok(())
    }

    fn put_back_as_it_was(&self, files: &[(String, Vec<u8>)]) -> io::Result<()> {
        for (name, _) in files {
            fs::copy(self.undo().join(name), self.save.join(name))?;
        }
        fs::remove_dir_all(self.undo())
    }

    /// Puts the player's own ghosts back, except where they have just driven a faster one.
    fn restore(&self) -> io::Result<()> {
        let undo = self.undo();
        let Ok(list) = fs::read_to_string(undo.join(UNDO_LIST)) else { return Ok(()) };
        let cipher = Cipher::load(&self.home).ok_or_else(|| bad("no key"))?;
        let save = match self.open() {
            Ok(s) => s,
            // The save was cut off halfway: the files kept aside belong together.
            Err(e) => return self.repair(&list).map_err(|_| e),
        };
        let (mut new, mut lost) = (Vec::new(), false);
        for line in list.lines() {
            let (file, guest) = line.split_once('\t').ok_or_else(|| bad("the list of ghosts to put back is damaged"))?;
            let guest: u32 = guest.parse().map_err(|_| bad("the list of ghosts to put back is damaged"))?;
            let plain = cipher.run(&fs::read(undo.join(file))?, false)?;
            let own = Ghost::unpack(&plain).ok_or_else(|| bad("a ghost to put back is damaged"))?;
            let (slot, time) = (own.slot().ok_or_else(|| bad("no slot"))?, own.time().ok_or_else(|| bad("no time"))?);
            // The game may have given it another number.
            let Some(i) = save.entries.iter().position(|e| e.slot == slot) else {
                lost = true;
                continue;
            };
            if save.entries[i].time >= time || save.entries[i].time == guest {
                new.push((i, own));
            }
        }
        save.write(&save.change(&new)?)?;
        self.open()?;
        if lost {
            // The game removed a slot: keep what was in it, out of the way.
            fs::remove_file(undo.join(UNDO_LIST))?;
            return fs::rename(&undo, self.home.join(format!("race-lost-{}", std::process::id())));
        }
        fs::remove_dir_all(undo)
    }

    fn repair(&self, list: &str) -> io::Result<()> {
        let undo = self.undo();
        for name in list.lines().filter_map(|l| l.split('\t').next()).chain([TABLE]) {
            fs::copy(undo.join(name), self.save.join(name))?;
        }
        self.open()?;
        fs::remove_dir_all(undo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    fn ghost(slot: Slot, time: u32) -> Ghost {
        let mut drive = b"GHST".to_vec();
        drive.resize(0x35, 0);
        drive.extend([2, 4, 0, 0, 0, 0, 3, 8]);
        drive.extend([4; 8]);
        drive.extend([4, 4]);
        drive.extend(time.to_le_bytes());
        drive.extend([5, 4, 1, 0, 0, 0, 0x10, 8]);
        drive.extend((0..4000u32).flat_map(|i| (i * i).to_le_bytes()));
        let mut body = vec![0u8; 137];
        body.extend(compress_to_vec_zlib(&drive, 1));
        for (name, v) in [(STAGE, slot.stage), (CONDITIONS, slot.conditions), (CLASS, slot.class)] {
            body.extend(name);
            body.extend(v.to_le_bytes());
        }
        body.extend([0; 40]);
        Ghost(body)
    }

    fn encrypted(g: &Ghost) -> (Vec<u8>, u32, u32) {
        let mut plain = g.pack(&[7; 24]);
        let (size, sum) = (plain.len() as u32, crc(CRC_START, &plain));
        plain.resize(plain.len().next_multiple_of(16), 9);
        (cipher().run(&plain, true).unwrap(), size, sum)
    }

    fn cipher() -> Cipher {
        Cipher(std::array::from_fn(|i| i as u8))
    }

    /// A save with these ghosts, numbered in order.
    fn made_up(name: &str, ghosts: &[(Slot, u32)]) -> Racer {
        let root = std::env::temp_dir().join(format!("dirt-triggers-swap-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (home, save) = (root.join("home"), root.join("save"));
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&save).unwrap();
        fs::write(home.join(KEY), format!("{TEST_KEY}\r\n")).unwrap();
        fill(&save, ghosts);
        Racer::at(&home, &save)
    }

    fn fill(save: &Path, ghosts: &[(Slot, u32)]) {
        let mut table = vec![3u8; 256];
        table.extend([0; 4]);
        table.extend((ghosts.len() as u32).to_le_bytes());
        for (i, (slot, time)) in ghosts.iter().enumerate() {
            let (data, size, sum) = encrypted(&ghost(*slot, *time));
            fs::write(save.join(format!("{GHOST}{i}.KYK")), data).unwrap();
            for v in [i as u32, size, sum] {
                table.extend(v.to_le_bytes());
            }
        }
        table.resize(table.len().next_multiple_of(16), 0);
        let sum = table_sum(&table);
        table[256..260].copy_from_slice(&sum.to_le_bytes());
        fs::write(save.join(TABLE), cipher().run(&table, true).unwrap()).unwrap();
    }

    fn times(r: &Racer) -> Vec<u32> {
        let save = r.open().unwrap();
        (0..save.entries.len() as u32).map(|n| save.entries.iter().find(|e| is_number(e, n)).unwrap().time).collect()
    }

    const A: Slot = Slot { stage: 583, conditions: 1, class: 93 };
    const B: Slot = Slot { conditions: 11, ..A };
    const C: Slot = Slot { class: 73, ..A };
    const D: Slot = Slot { stage: 580, ..A };
    const ALL: [(Slot, u32); 4] = [(A, 124_745), (B, 141_368), (C, 116_752), (D, 90_000)];

    #[test]
    fn the_cipher_and_the_checksum_are_the_standard_ones() {
        // FIPS 197, C.3.
        let plain: Vec<u8> = (0..16).map(|i| i * 0x11).collect();
        let sealed = cipher().run(&plain, true).unwrap();
        assert_eq!(sealed, [0x8e, 0xa2, 0xb7, 0xca, 0x51, 0x67, 0x45, 0xbf, 0xea, 0xfc, 0x49, 0x90, 0x4b, 0x49, 0x60, 0x89]);
        assert_eq!(cipher().run(&sealed, false).unwrap(), plain);
        assert_eq!(crc(0, b"123456789"), 0xcbf4_3926);
        assert_eq!(crc(crc(0, b"1234"), b"56789"), 0xcbf4_3926);
    }

    #[test]
    fn a_chosen_ghost_is_raced_once_and_the_own_ones_come_back() {
        let r = made_up("once", &ALL);
        assert_eq!(times(&r), [124_745, 141_368, 116_752, 90_000]);
        assert!(!r.before_game(), "nothing chosen: stay online");
        // Only the slower ones: 116.752 is the fastest here, and stage 580 has one ghost.
        let mut can: Vec<String> = r.choices().into_keys().collect();
        can.sort();
        assert_eq!(can, ["ghost-0", "ghost-1"]);
        assert!(!r.choose("ghost-2").unwrap() && !r.choose("../x").unwrap() && r.next().is_none());
        assert!(r.choose("ghost-1").unwrap());
        assert_eq!(r.next().as_deref(), Some("ghost-1"));

        assert!(r.before_game() && r.racing());
        assert_eq!(times(&r), [141_368, 141_368, 141_368, 90_000]);
        let slots: Vec<Slot> = (0..3).map(|n| r.open().unwrap().entries.iter().find(|e| is_number(e, n)).unwrap().slot).collect();
        assert_eq!(slots, [A, B, C]);
        assert_eq!((r.next(), r.last()), (None, Some(("ghost-1".into(), "ok".into()))));

        r.after_game();
        assert!(!r.racing());
        assert_eq!(times(&r), [124_745, 141_368, 116_752, 90_000]);
        assert!(!r.before_game(), "the next start is online");
    }

    #[test]
    fn a_new_best_is_kept_and_a_slower_run_is_not() {
        let r = made_up("best", &ALL);
        r.choose("ghost-1").unwrap();
        assert!(r.before_game());
        // The game saved a better time than ever in A, and in C one that only beat the guest. It
        // also numbered its files differently.
        fill(&r.save, &[(C, 130_000), (A, 120_000), (B, 141_368), (D, 90_000)]);
        r.after_game();
        assert_eq!(times(&r), [116_752, 120_000, 141_368, 90_000]);
    }

    #[test]
    fn a_crash_is_cleaned_up_at_the_next_start() {
        let r = made_up("crash", &ALL);
        r.choose("ghost-1").unwrap();
        assert!(r.before_game());
        // No after_game. The next start is a normal one.
        assert!(!r.before_game() && !r.racing());
        assert_eq!(times(&r), [124_745, 141_368, 116_752, 90_000]);
        // Cut off while writing: one file no longer matches the list.
        r.choose("ghost-1").unwrap();
        assert!(r.before_game());
        fs::write(r.save.join(format!("{GHOST}0.KYK")), [5u8; 64]).unwrap();
        assert!(!r.before_game());
        assert_eq!(times(&r), [124_745, 141_368, 116_752, 90_000]);
    }

    #[test]
    fn without_a_key_or_with_a_wrong_one_nothing_is_touched() {
        let r = made_up("key", &ALL);
        let before = fs::read(r.save.join(TABLE)).unwrap();
        fs::write(r.home.join(KEY), TEST_KEY.replace('1', "2")).unwrap();
        fs::write(r.home.join(NEXT), "ghost-1").unwrap();
        assert!(r.choices().is_empty() && !r.before_game() && !r.racing());
        assert_ne!(r.last().unwrap().1, "ok");
        assert_eq!(fs::read(r.save.join(TABLE)).unwrap(), before);
        fs::write(r.home.join(KEY), "zz").unwrap();
        assert!(Racer::new(&r.home).is_none());
    }

    /// Against a copy of a real save, which cannot be in the repository:
    /// `DIRT_SAVE=<folder with the files and ghost-key.txt> cargo test real_save -- --ignored`
    #[test]
    #[ignore]
    fn real_save() {
        let from = PathBuf::from(std::env::var_os("DIRT_SAVE").unwrap());
        let root = std::env::temp_dir().join(format!("dirt-triggers-swap-real-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for f in fs::read_dir(&from).unwrap().flatten() {
            fs::copy(f.path(), root.join(f.file_name())).unwrap();
        }
        let r = Racer::at(&root, &root);
        let contents = |r: &Racer| {
            let mut v: Vec<_> = r.open().unwrap().entries.into_iter().map(|e| (e.file, e.time, e.ghost.0)).collect();
            v.sort();
            v
        };
        let before = contents(&r);
        let mut can: Vec<_> = r.choices().into_iter().collect();
        can.sort_by(|a, b| a.0.cmp(&b.0));
        println!("{} ghosts, can be raced: {can:?}", before.len());
        for (id, _) in can {
            assert!(r.choose(&id).unwrap() && r.before_game() && r.racing(), "{id}: {:?}", r.last());
            let changed = contents(&r).iter().zip(&before).filter(|(a, b)| a != b).map(|(a, b)| format!("{} {} -> {}", a.0, b.1, a.1)).collect::<Vec<_>>();
            println!("{id}: {changed:?}");
            if id == std::env::var("DIRT_KEEP").unwrap_or_default() {
                let out = from.with_extension("swapped");
                fs::create_dir_all(&out).unwrap();
                fs::read_dir(&root).unwrap().flatten().filter(|f| f.path().is_file()).for_each(|f| assert!(fs::copy(f.path(), out.join(f.file_name())).is_ok()));
            }
            r.after_game();
            assert_eq!(contents(&r), before);
        }
        // It holds the key.
        fs::remove_dir_all(&root).unwrap();
    }
}
