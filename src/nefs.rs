//! Reads single files out of the game's `.nefs` archives (version 2.0), and its binary XML.
//! Read only. Layout from EgoEngineModding/ego.nefsedit and EgoEngineModding/Ego-Engine-Modding (both MIT).
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const HEADER: usize = 128;
const VERSION: u32 = 0x20000;
const BLOCK: usize = 0x10000;
/// Everything we read is far smaller; anything bigger means we misread the table.
const BIGGEST: usize = 64 << 20;

const FLAG_DEFLATE: u16 = 1;
const FLAG_ENCRYPTED: u16 = 2;
const FLAG_FOLDER: u16 = 4;

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn u32_at(b: &[u8], at: usize) -> io::Result<usize> {
    let v = b.get(at..at + 4).ok_or_else(|| bad("table ends early"))?;
    Ok(u32::from_le_bytes([v[0], v[1], v[2], v[3]]) as usize)
}

fn string_at(b: &[u8], at: usize) -> io::Result<String> {
    let s = b.get(at..).ok_or_else(|| bad("name out of range"))?;
    Ok(String::from_utf8_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]).into_owned())
}

pub struct Item {
    pub name: String,
    /// The name of the folder the file is in.
    pub folder: String,
    start: u64,
    size: usize,
    /// End of each packed block, counted from `start`. Empty if the file is stored as is.
    blocks: Vec<usize>,
    flags: u16,
}

pub struct Archive {
    file: File,
    pub items: Vec<Item>,
}

impl Archive {
    pub fn open(path: &Path) -> io::Result<Archive> {
        let mut file = File::open(path)?;
        let mut head = vec![0u8; HEADER];
        file.read_exact(&mut head)?;
        if !head.starts_with(b"NeFS") || u32_at(&head, 104)? as u32 != VERSION {
            return Err(bad("not a NeFS 2.0 archive"));
        }
        let (size, count) = (u32_at(&head, 100)?, u32_at(&head, 108)?);
        if size > BIGGEST || count > 100_000 {
            return Err(bad("unlikely table size"));
        }
        let mut t = vec![0u8; size];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut t)?;

        let table = |i: usize| u32_at(&t, HEADER + 4 + i * 4);
        let (entries, flags, shared, names, ends) = (table(0)?, table(1)?, table(2)?, table(4)?, table(5)?);
        let info = |id: usize| -> io::Result<usize> { Ok(shared + u32_at(&t, entries + id * 20 + 8)? * 20) };
        let name = |id: usize| -> io::Result<String> { string_at(&t, names + u32_at(&t, info(id)? + 8)?) };
        let mut items = Vec::new();
        for id in 0..count {
            let e = entries + id * 20;
            let flags = u32_at(&t, flags + id * 4)?.checked_shr(16).unwrap_or(0) as u16;
            if flags & FLAG_FOLDER != 0 {
                continue;
            }
            let size = u32_at(&t, info(id)? + 12)?;
            let first = u32_at(&t, e + 12)?;
            let blocks = if first == u32::MAX as usize {
                Vec::new()
            } else {
                (0..size.div_ceil(BLOCK)).map(|b| u32_at(&t, ends + (first + b) * 4)).collect::<io::Result<_>>()?
            };
            items.push(Item {
                name: name(id)?,
                folder: name(u32_at(&t, info(id)?)?).unwrap_or_default(),
                start: u32_at(&t, e)? as u64 | (u32_at(&t, e + 4)? as u64) << 32,
                size,
                blocks,
                flags,
            });
        }
        Ok(Archive { file, items })
    }

    pub fn read(&mut self, folder: &str, name: &str) -> io::Result<Vec<u8>> {
        let item = self.items.iter().find(|i| i.name == name && (folder.is_empty() || i.folder == folder)).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no {folder}/{name}")))?;
        if item.flags & FLAG_ENCRYPTED != 0 {
            return Err(bad("the file is encrypted"));
        }
        let packed = item.blocks.last().copied().unwrap_or(item.size);
        if item.size > BIGGEST || packed > BIGGEST {
            return Err(bad("unlikely file size"));
        }
        let mut raw = vec![0u8; packed];
        self.file.seek(SeekFrom::Start(item.start))?;
        self.file.read_exact(&mut raw)?;
        if item.flags & FLAG_DEFLATE == 0 || item.blocks.is_empty() {
            raw.truncate(item.size);
            return Ok(raw);
        }
        let (mut out, mut from) = (Vec::with_capacity(item.size), 0);
        for &to in &item.blocks {
            let block = raw.get(from..to).ok_or_else(|| bad("blocks out of order"))?;
            out.extend(miniz_oxide::inflate::decompress_to_vec_with_limit(block, BLOCK).map_err(|_| bad("cannot unpack a block"))?);
            from = to;
        }
        if out.len() != item.size {
            return Err(bad("unpacked to the wrong size"));
        }
        Ok(out)
    }
}

/// A binary XML document: a string table, and flat tables of elements and attributes.
pub struct Xml {
    strings: Vec<String>,
    elements: Vec<[usize; 6]>,
    attributes: Vec<[usize; 2]>,
}

#[derive(Clone, Copy)]
pub struct Node<'a> {
    xml: &'a Xml,
    id: usize,
}

impl Xml {
    pub fn parse(b: &[u8]) -> io::Result<Xml> {
        if !b.starts_with(b"\x1a\"Rr") {
            return Err(bad("not binary XML"));
        }
        // Two nested headers, then four sections, each a marker, a length and data.
        let mut at = 16;
        let mut section = || -> io::Result<&[u8]> {
            let len = u32_at(b, at + 4)?;
            let data = b.get(at + 8..at + 8 + len).ok_or_else(|| bad("XML ends early"))?;
            at += 8 + len;
            Ok(data)
        };
        let (text, places, elements, attributes) = (section()?, section()?, section()?, section()?);
        fn table<const N: usize>(b: &[u8]) -> Vec<[usize; N]> {
            b.chunks_exact(N * 4).map(|c| std::array::from_fn(|i| u32_at(c, i * 4).unwrap_or(0))).collect()
        }
        Ok(Xml {
            strings: table::<1>(places).iter().map(|p| string_at(text, p[0])).collect::<io::Result<_>>()?,
            elements: table(elements),
            attributes: table(attributes),
        })
    }

    pub fn root(&self) -> Node<'_> {
        Node { xml: self, id: 0 }
    }
}

impl<'a> Node<'a> {
    fn string(&self, id: usize) -> &'a str {
        self.xml.strings.get(id).map_or("", String::as_str)
    }

    fn element(&self) -> [usize; 6] {
        self.xml.elements.get(self.id).copied().unwrap_or_default()
    }

    pub fn text(&self) -> &'a str {
        self.string(self.element()[1])
    }

    pub fn attr(&self, name: &str) -> Option<&'a str> {
        let [_, _, count, first, _, _] = self.element();
        self.xml.attributes.get(first..first + count)?.iter().find(|a| self.string(a[0]) == name).map(|a| self.string(a[1]))
    }

    pub fn number(&self, name: &str) -> Option<f32> {
        self.attr(name)?.parse().ok()
    }

    /// Child elements called `name`.
    pub fn all(self, name: &'a str) -> impl Iterator<Item = Node<'a>> {
        let [_, _, _, _, count, first] = self.element();
        (first..first + count.min(self.xml.elements.len())).map(move |id| Node { xml: self.xml, id }).filter(move |n| n.string(n.element()[0]) == name)
    }

    pub fn child(self, name: &'a str) -> Option<Node<'a>> {
        self.all(name).next()
    }

    /// An "x y z" element, as [x, z]. Height is not used.
    pub fn place(self, name: &'a str) -> Option<[f32; 2]> {
        let v: Vec<f32> = self.child(name)?.text().split_whitespace().filter_map(|n| n.parse().ok()).collect();
        (v.len() == 3).then(|| [v[0], v[2]])
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn le(v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|n| n.to_le_bytes()).collect()
    }

    /// A small archive: files in one folder, packed.
    pub fn archive(folder: &str, files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let count = files.len() as u32 + 1;
        let (mut names, mut entries, mut shared, mut flags, mut ends, mut data) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut add_name = |n: &str| {
            let at = names.len() as u32;
            names.extend(n.as_bytes());
            names.push(0);
            at
        };
        entries.extend(le(&[0, 0, 0, 0, 0]));
        shared.extend(le(&[0, 1, add_name(folder), 0, 0]));
        flags.extend(le(&[(FLAG_FOLDER as u32) << 16]));
        let mut rows = Vec::new();
        for (i, (name, body)) in files.iter().enumerate() {
            rows.push((data.len(), ends.len() as u32 / 4));
            shared.extend(le(&[0, 0, add_name(name), body.len() as u32, i as u32 + 1]));
            flags.extend(le(&[(FLAG_DEFLATE as u32) << 16]));
            let start = data.len();
            for block in body.chunks(BLOCK) {
                data.extend(miniz_oxide::deflate::compress_to_vec(block, 6));
                ends.extend(le(&[(data.len() - start) as u32]));
            }
        }
        while names.len() % 4 != 0 {
            names.push(0);
        }
        let e = 256u32;
        let w = e + count * 20;
        let s = w + count * 4;
        let n = s + shared.len() as u32;
        let b = n + names.len() as u32;
        let size = b + ends.len() as u32;
        for (i, (at, first)) in rows.iter().enumerate() {
            entries.extend(le(&[size + *at as u32, 0, i as u32 + 1, *first, 0]));
        }
        let mut out = b"NeFS".to_vec();
        out.resize(100, 0);
        out.extend(le(&[size, VERSION, count]));
        out.resize(HEADER, 0);
        out.extend(le(&[1, e, w, s, 0, n, b]));
        out.resize(256, 0);
        for part in [entries, flags, shared, names, ends, data] {
            out.extend(part);
        }
        out
    }

    /// Binary XML from (name, text, attributes, children).
    pub struct E(pub &'static str, pub String, pub Vec<(&'static str, String)>, pub Vec<E>);

    pub fn xml(root: E) -> Vec<u8> {
        let (mut text, mut places) = (Vec::new(), Vec::new());
        let mut id = |s: &str| {
            places.push(text.len() as u32);
            text.extend(s.as_bytes());
            text.push(0);
            places.len() as u32 - 1
        };
        let (mut elements, mut attributes): (Vec<[u32; 6]>, Vec<u32>) = (vec![[0; 6]], Vec::new());
        let mut queue = std::collections::VecDeque::from([(0usize, root)]);
        while let Some((at, E(name, value, attrs, children))) = queue.pop_front() {
            let first = elements.len() as u32;
            elements[at] = [id(name), id(&value), attrs.len() as u32, attributes.len() as u32 / 2, children.len() as u32, first];
            for (k, v) in attrs {
                attributes.extend([id(k), id(&v)]);
            }
            for c in children {
                queue.push_back((elements.len(), c));
                elements.push([0; 6]);
            }
        }
        let mut out = b"\x1a\"Rr\0\0\0\0\x17\"Rr\0\0\0\0".to_vec();
        for (mark, body) in [(0x1du8, text), (0x1e, le(&places)), (0x1b, le(&elements.concat())), (0x1c, le(&attributes))] {
            out.extend([mark, b'"', b'R', b'r']);
            out.extend(le(&[body.len() as u32]));
            out.extend(body);
        }
        out
    }

    #[test]
    fn files_come_out_of_an_archive_as_they_went_in() {
        let big: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let path = std::env::temp_dir().join(format!("dirt-triggers-{}.nefs", std::process::id()));
        std::fs::write(&path, archive("route_0", &[("a.xml", b"hello".to_vec()), ("trees.bin", big.clone())])).unwrap();
        let mut a = Archive::open(&path).unwrap();
        assert_eq!(a.read("route_0", "a.xml").unwrap(), b"hello");
        assert_eq!(a.read("", "trees.bin").unwrap(), big);
        assert!(a.read("route_1", "a.xml").is_err());
        std::fs::write(&path, b"NeFS but short").unwrap();
        assert!(Archive::open(&path).is_err());
    }

    #[test]
    fn binary_xml_is_read_by_name() {
        let gate = |d: &str| E("gate", String::new(), vec![("distance", d.into())], vec![E("left", "1.5 9 -2".into(), vec![], vec![])]);
        let b = xml(E("data", String::new(), vec![], vec![E("gates", String::new(), vec![], vec![gate("10.5"), gate("20")])]));
        let x = Xml::parse(&b).unwrap();
        let gates: Vec<_> = x.root().child("gates").unwrap().all("gate").collect();
        assert_eq!(gates.iter().filter_map(|g| g.number("distance")).collect::<Vec<_>>(), [10.5, 20.0]);
        assert_eq!(gates[1].place("left"), Some([1.5, -2.0]));
        assert!(x.root().child("nothing").is_none() && Xml::parse(b"<xml>").is_err());
    }
}
