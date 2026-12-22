//! Parallel disk scan into a flat tree (arena) with contiguous, size-sorted children.

use rayon::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

pub const NO_EXT: u32 = u32::MAX;

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    pub cancel: AtomicBool,
}

pub struct Node {
    pub name: Box<OsStr>,
    /// Allocated bytes (blocks × 512), hard links counted once.
    pub size: u64,
    /// Files below (or 1 for a file).
    pub files: u64,
    pub parent: u32,
    pub first: u32,
    pub len: u32,
    /// Index into `Tree::exts` for files, `NO_EXT` for directories.
    pub ext: u32,
    pub removed: bool,
}

impl Node {
    pub fn is_dir(&self) -> bool {
        self.ext == NO_EXT
    }
}

pub struct ExtStat {
    pub name: String,
    pub bytes: u64,
    pub count: u64,
    pub color: [u8; 3],
}

pub struct Tree {
    pub nodes: Vec<Node>,
    pub exts: Vec<ExtStat>,
    /// Active extension IDs, ordered by allocated bytes. Node IDs stay stable after Trash.
    pub ext_order: Vec<usize>,
    pub errors: u64,
    /// For multiply-linked files, the credited name and its other names in this scan.
    hard_links: HashMap<u32, Vec<u32>>,
    /// Only parents whose children changed rank since the scan need a side array.
    child_order: HashMap<u32, Vec<u32>>,
}

impl Tree {
    pub fn children(&self, i: u32) -> impl DoubleEndedIterator<Item = u32> + '_ {
        let n = &self.nodes[i as usize];
        let (arena, reordered) = match self.child_order.get(&i) {
            Some(ids) => (0..0, ids.as_slice()),
            None => (n.first..n.first + n.len, &[][..]),
        };
        arena
            .chain(reordered.iter().copied())
            .filter(|&id| !self.nodes[id as usize].removed)
    }

    pub fn path(&self, mut i: u32) -> PathBuf {
        let mut parts = Vec::new();
        loop {
            parts.push(&*self.nodes[i as usize].name);
            if i == 0 {
                break;
            }
            i = self.nodes[i as usize].parent;
        }
        parts.iter().rev().collect()
    }

    fn rank_extensions(&mut self) {
        self.ext_order.clear();
        self.ext_order
            .extend((0..self.exts.len()).filter(|&i| self.exts[i].count > 0));
        let exts = &self.exts;
        self.ext_order.sort_unstable_by(|&a, &b| {
            exts[b]
                .bytes
                .cmp(&exts[a].bytes)
                .then_with(|| exts[a].name.cmp(&exts[b].name))
        });
        for (rank, &i) in self.ext_order.iter().enumerate() {
            self.exts[i].color = PALETTE.get(rank).copied().unwrap_or([127, 143, 161]);
        }
    }

    /// Updates the in-memory inventory only after gio reports a successful move.
    pub fn remove(&mut self, i: u32) {
        let item = &self.nodes[i as usize];
        if i == 0 || item.removed {
            return;
        }
        let (size, files, mut parent) = (item.size, item.files, item.parent);
        let mut pending = vec![i];
        let mut displaced_links = Vec::new();
        let mut changed_parents = HashSet::new();
        while let Some(id) = pending.pop() {
            let n = &mut self.nodes[id as usize];
            if n.removed {
                continue;
            }
            n.removed = true;
            if n.is_dir() {
                pending.extend(n.first..n.first + n.len);
            } else {
                let ext = &mut self.exts[n.ext as usize];
                ext.bytes -= n.size;
                ext.count -= 1;
                if let Some(links) = self.hard_links.remove(&id) {
                    displaced_links.push((n.size, links));
                }
            }
        }
        loop {
            let n = &mut self.nodes[parent as usize];
            n.size -= size;
            n.files -= files;
            if parent == 0 {
                break;
            }
            parent = n.parent;
            changed_parents.insert(parent);
        }
        // The allocation remains in this scan if another name links to the inode.
        for (bytes, links) in displaced_links {
            if let Some(&owner) = links.iter().find(|&&id| !self.nodes[id as usize].removed) {
                self.exts[self.nodes[owner as usize].ext as usize].bytes += bytes;
                let mut id = owner;
                loop {
                    let node = &mut self.nodes[id as usize];
                    node.size += bytes;
                    if id == 0 {
                        break;
                    }
                    id = node.parent;
                    changed_parents.insert(id);
                }
                self.hard_links.insert(owner, links);
            }
        }
        for parent in changed_parents {
            let mut ids: Vec<_> = self.children(parent).collect();
            let key = |&id: &u32| std::cmp::Reverse(self.nodes[id as usize].size);
            if !ids.is_sorted_by_key(key) {
                ids.sort_by_key(key);
                self.child_order.insert(parent, ids);
            }
        }
        self.rank_extensions();
    }
}

struct Entry {
    name: OsString,
    size: u64,
    files: u64,
    ext: Option<String>,
    link_inode: Option<u64>,
    children: Vec<Entry>,
}

struct Ctx<'a> {
    dev: u64,
    progress: &'a Progress,
    seen: Mutex<HashSet<u64>>,
}

fn extension(name: &str) -> String {
    match name.rfind('.') {
        Some(p) if p > 0 && p + 1 < name.len() => name[p + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn file_allocation(md: &fs::Metadata, ctx: &Ctx) -> (u64, Option<u64>) {
    if md.nlink() > 1 {
        let inode = md.ino();
        let first = ctx.seen.lock().unwrap().insert(inode);
        return (if first { md.blocks() * 512 } else { 0 }, Some(inode));
    }
    (md.blocks() * 512, None)
}

fn scan_dir(path: &Path, name: OsString, own: u64, ctx: &Ctx) -> Entry {
    let mut dir = Entry {
        name,
        size: own,
        files: 0,
        ext: None,
        link_inode: None,
        children: Vec::new(),
    };
    if ctx.progress.cancel.load(Relaxed) {
        return dir;
    }
    let rd = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(_) => {
            ctx.progress.errors.fetch_add(1, Relaxed);
            return dir;
        }
    };
    let mut subdirs = Vec::new();
    for entry in rd {
        if ctx.progress.cancel.load(Relaxed) {
            break;
        }
        let Ok(e) = entry else {
            ctx.progress.errors.fetch_add(1, Relaxed);
            continue;
        };
        let Ok(md) = e.metadata() else {
            ctx.progress.errors.fetch_add(1, Relaxed);
            continue;
        };
        if md.dev() != ctx.dev {
            continue;
        }
        let name = e.file_name();
        if md.is_dir() {
            subdirs.push((e.path(), name, md.blocks() * 512));
        } else {
            let (size, link_inode) = file_allocation(&md, ctx);
            ctx.progress.files.fetch_add(1, Relaxed);
            ctx.progress.bytes.fetch_add(size, Relaxed);
            dir.children.push(Entry {
                ext: Some(extension(&name.to_string_lossy())),
                link_inode,
                name,
                size,
                files: 1,
                children: Vec::new(),
            });
        }
    }
    let subs: Vec<Entry> = subdirs
        .into_par_iter()
        .map(|(p, n, own)| scan_dir(&p, n, own, ctx))
        .collect();
    dir.children.extend(subs);
    for c in &dir.children {
        dir.size += c.size;
        dir.files += c.files;
    }
    dir
}

const PALETTE: [[u8; 3]; 12] = [
    [79, 195, 161],
    [112, 158, 228],
    [225, 174, 112],
    [173, 143, 222],
    [224, 136, 145],
    [100, 187, 207],
    [160, 191, 117],
    [231, 160, 119],
    [130, 151, 194],
    [200, 147, 190],
    [164, 180, 149],
    [198, 183, 139],
];

pub fn scan(root: &Path, progress: &Progress) -> std::io::Result<Tree> {
    let md = fs::metadata(root)?;
    let ctx = Ctx {
        dev: md.dev(),
        progress,
        seen: Mutex::new(HashSet::new()),
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .stack_size(32 << 20)
        .build()
        .expect("thread pool");
    let name = root.as_os_str().to_owned();
    let top = if md.is_dir() {
        pool.install(|| scan_dir(root, name, md.blocks() * 512, &ctx))
    } else {
        let ext = extension(
            &root
                .file_name()
                .unwrap_or(root.as_os_str())
                .to_string_lossy(),
        );
        Entry {
            ext: Some(ext),
            link_inode: None,
            size: md.blocks() * 512,
            files: 1,
            name,
            children: Vec::new(),
        }
    };

    // Flatten breadth-first so each node's children are contiguous.
    let mut ext_ids: HashMap<String, u32> = HashMap::new();
    let mut exts: Vec<ExtStat> = Vec::new();
    let mut record_ext = |entry: &Entry| match &entry.ext {
        None => NO_EXT,
        Some(x) => {
            let id = if let Some(&id) = ext_ids.get(x) {
                id
            } else {
                let id = exts.len() as u32;
                exts.push(ExtStat {
                    name: x.clone(),
                    bytes: 0,
                    count: 0,
                    color: [0; 3],
                });
                ext_ids.insert(x.clone(), id);
                id
            };
            exts[id as usize].bytes += entry.size;
            exts[id as usize].count += 1;
            id
        }
    };
    let root_ext = record_ext(&top);
    let mut nodes = vec![Node {
        name: top.name.clone().into(),
        size: top.size,
        files: top.files,
        parent: 0,
        first: 0,
        len: 0,
        ext: root_ext,
        removed: false,
    }];
    let mut links_by_inode: HashMap<u64, Vec<u32>> = HashMap::new();
    let mut queue = VecDeque::from([(top, 0u32)]);
    while let Some((mut e, idx)) = queue.pop_front() {
        e.children.sort_unstable_by(|a, b| b.size.cmp(&a.size));
        nodes[idx as usize].first = nodes.len() as u32;
        nodes[idx as usize].len = e.children.len() as u32;
        for mut c in e.children {
            let ext = record_ext(&c);
            let i = nodes.len() as u32;
            if let Some(inode) = c.link_inode {
                links_by_inode.entry(inode).or_default().push(i);
            }
            nodes.push(Node {
                name: std::mem::take(&mut c.name).into(),
                size: c.size,
                files: c.files,
                parent: idx,
                first: 0,
                len: 0,
                ext,
                removed: false,
            });
            if c.ext.is_none() {
                queue.push_back((c, i));
            }
        }
    }

    let mut hard_links = HashMap::new();
    for links in links_by_inode.into_values().filter(|links| links.len() > 1) {
        if let Some(&owner) = links.iter().find(|&&id| nodes[id as usize].size > 0) {
            hard_links.insert(owner, links);
        }
    }
    let mut tree = Tree {
        nodes,
        exts,
        ext_order: Vec::new(),
        errors: progress.errors.load(Relaxed),
        hard_links,
        child_order: HashMap::new(),
    };
    tree.rank_extensions();
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_and_sorts() {
        let dir = std::env::temp_dir().join(format!("axspace-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("small.txt"), vec![1u8; 10]).unwrap();
        fs::write(dir.join("sub/big.bin"), vec![1u8; 200_000]).unwrap();
        fs::hard_link(dir.join("sub/big.bin"), dir.join("link.bin")).unwrap();
        let mut t = scan(&dir, &Progress::default()).unwrap();
        let _ = fs::remove_dir_all(&dir);
        let root = &t.nodes[0];
        assert_eq!(root.files, 3);
        // Hard link counted once: total < 2 × big.
        let big = 200_000u64;
        assert!(root.size >= big && root.size < 2 * big, "{}", root.size);
        let kids: Vec<_> = t.children(0).collect();
        assert!(t.nodes[kids[0] as usize].size >= t.nodes[kids[1] as usize].size);
        assert_eq!(t.exts[t.ext_order[0]].name, "bin");
        assert_eq!(t.path(kids[0]).parent().unwrap(), dir);

        let bin = t.ext_order[0];
        let owner = t
            .nodes
            .iter()
            .position(|n| n.ext == bin as u32 && n.size > 0)
            .unwrap();
        let other = t
            .nodes
            .iter()
            .position(|n| n.ext == bin as u32 && n.size == 0)
            .unwrap();
        let (before, allocated) = (t.nodes[0].size, t.nodes[owner].size);
        t.remove(owner as u32);
        assert_eq!(t.nodes[0].size, before);
        assert_eq!((t.exts[bin].count, t.exts[bin].bytes), (1, allocated));
        assert_eq!(t.nodes[other].size, allocated);
        assert!(
            t.children(0)
                .map(|id| std::cmp::Reverse(t.nodes[id as usize].size))
                .is_sorted()
        );
        t.remove(other as u32);
        assert_eq!(t.nodes[0].size, before - allocated);
        assert_eq!(t.nodes[0].files, 1);
        assert_eq!((t.exts[bin].count, t.exts[bin].bytes), (0, 0));
        assert_eq!(t.ext_order.len(), 1);
        assert_eq!(t.exts[t.ext_order[0]].name, "txt");
    }

    #[test]
    fn keeps_exact_paths_and_drops_all_types_in_a_trashed_folder() {
        use std::os::unix::ffi::OsStrExt;

        let dir = std::env::temp_dir().join(format!("axspace-names-{}", std::process::id()));
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let raw = sub.join(OsStr::from_bytes(b"report-\xff.txt"));
        fs::write(&raw, b"one").unwrap();
        fs::write(sub.join("report-�.bin"), b"two").unwrap();
        fs::write(dir.join("keep.log"), b"three").unwrap();

        let mut tree = scan(&dir, &Progress::default()).unwrap();
        let file = scan(&raw, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let folder = tree.children(0).find(|&id| tree.path(id) == sub).unwrap();
        assert!(tree.children(folder).any(|id| tree.path(id) == raw));
        assert_eq!(file.path(0), raw);
        assert!(!file.nodes[0].is_dir());
        assert_eq!(file.exts[file.ext_order[0]].name, "txt");
        assert_eq!(file.exts[file.ext_order[0]].count, 1);

        tree.remove(folder);
        assert_eq!(tree.nodes[0].files, 1);
        assert_eq!(tree.ext_order.len(), 1);
        assert_eq!(tree.exts[tree.ext_order[0]].name, "log");
        assert_eq!(tree.children(folder).count(), 0);
        tree.remove(folder);
        assert_eq!(tree.nodes[0].files, 1);
    }
}
