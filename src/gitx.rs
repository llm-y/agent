//! Backend git tanpa program `git` (2026-12-04, usul pengguna): gitoxide (`gix`, Rust murni, tanpa compiler C).
//! Operasi yang sama dengan `git.rs` versi CLI: menemukan/membuat repo, snapshot (tree dari folder kerja menurut
//! `.gitignore`, commit beridentitas llmy, `refs/llmy/<sesi>`), isi file di snapshot, file yang berubah, dan ringkasan
//! perubahan. Index, branch, HEAD, dan hook pengguna tidak disentuh: index hanya dibaca untuk file yang dilacak dan
//! cache stat (file yang stat-nya sama dengan entri index tidak di-hash ulang).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use gix::bstr::ByteSlice;
use gix::ObjectId;

type R<T> = Result<T, String>;

fn e(x: impl std::fmt::Display) -> String {
    x.to_string()
}

/// Akar folder kerja repo yang memuat `cwd`, atau None bila bukan di repo.
pub fn discover(cwd: &Path) -> Option<PathBuf> {
    // Seperti git CLI: GIT_CEILING_DIRECTORIES, GIT_DIR, dst. dihormati.
    let r = gix::ThreadSafeRepository::discover_with_environment_overrides(cwd).ok()?.to_thread_local();
    let w = r.workdir()?.to_path_buf();
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let ceilings: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("GIT_CEILING_DIRECTORIES").unwrap_or_default())
        .filter(|d| d.is_absolute()).map(|d| canon(&d)).collect();
    (!beyond_ceiling(&canon(cwd), &canon(&w), &ceilings)).then_some(w)
}

/// gix masih memeriksa folder batas itu sendiri; git tidak pernah naik masuk ke sana: repo di folder batas atau di atasnya,
/// untuk `cwd` di bawah folder batas, tidak dipakai.
fn beyond_ceiling(cwd: &Path, workdir: &Path, ceilings: &[PathBuf]) -> bool {
    ceilings.iter().any(|d| cwd.starts_with(d) && cwd != d && d.starts_with(workdir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batas_seperti_git() {
        let p = |s: &str| PathBuf::from(s);
        let c = [p("/w")];
        assert!(beyond_ceiling(&p("/w/rumah"), &p("/w"), &c), "repo di folder batas");
        assert!(beyond_ceiling(&p("/w/rumah"), &p("/"), &c), "repo di atas folder batas");
        assert!(!beyond_ceiling(&p("/w/rumah/x"), &p("/w/rumah"), &c), "repo di bawah folder batas");
        assert!(!beyond_ceiling(&p("/w"), &p("/w"), &c), "cwd = folder batas");
        assert!(!beyond_ceiling(&p("/lain/a"), &p("/lain"), &c), "batas tidak berlaku di luar");
    }
}

/// `.git` milik `cwd` sendiri ada tetapi kosong/rusak: git naik ke repo induk.
pub fn own_git_broken(cwd: &Path) -> bool {
    cwd.join(".git").is_dir() && gix::open(cwd).is_err()
}

/// `rel` (relatif ke akar `root`) diabaikan oleh `.gitignore` repo itu.
pub fn ignored(root: &Path, rel: &Path) -> bool {
    let Ok(repo) = gix::open(root) else { return false };
    let Ok(index) = repo.index_or_empty() else { return false };
    let Ok(mut ex) = repo.excludes(&index, None, gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped) else {
        return false;
    };
    // Folder diabaikan bila dirinya atau salah satu induknya cocok.
    let mut p = PathBuf::new();
    for c in rel.components() {
        p.push(c);
        if ex.at_path(&p, Some(gix::index::entry::Mode::DIR)).is_ok_and(|x| x.is_excluded()) {
            return true;
        }
    }
    false
}

pub fn init(dir: &Path) -> R<()> {
    // `.git` kosong (folder uji): buang dulu, gix menolak folder yang sudah ada.
    let g = dir.join(".git");
    if g.is_dir() && std::fs::read_dir(&g).is_ok_and(|mut d| d.next().is_none()) {
        let _ = std::fs::remove_dir(&g);
    }
    gix::init(dir).map(|_| ()).map_err(e)
}

pub fn git_dir(root: &Path) -> R<PathBuf> {
    let r = gix::open(root).map_err(e)?;
    Ok(r.git_dir().to_path_buf())
}

fn open(root: &Path) -> R<gix::Repository> {
    gix::open(root).map_err(e)
}

/// Ujung ref (hex), bila ada.
pub fn tip(root: &Path, reff: &str) -> Option<String> {
    let r = open(root).ok()?;
    let mut rf = r.try_find_reference(reff).ok()??;
    rf.peel_to_id().ok().map(|i| i.to_string())
}

/// Commit akar dari `tip` (snapshot pertama sesi).
pub fn first(root: &Path, tip: &str) -> Option<String> {
    let r = open(root).ok()?;
    let mut id = ObjectId::from_hex(tip.as_bytes()).ok()?;
    loop {
        let c = r.find_commit(id).ok()?;
        match c.parent_ids().next() {
            Some(p) => id = p.detach(),
            None => return Some(id.to_string()),
        }
    }
}

/// Cache stat milik llmy: path -> (ukuran, mtime ns, mode, id). Tetap di memori antar snapshot.
pub type Cache = HashMap<PathBuf, (u64, u128, u32, ObjectId)>;

fn mtime_ns(m: &std::fs::Metadata) -> u128 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos())
}

#[cfg(unix)]
fn exec(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn exec(_: &std::fs::Metadata) -> bool {
    false
}

/// Snapshot folder kerja: tree baru, commit beridentitas llmy di atas `parent`, lalu `reff` menunjuk ke sana.
/// Mengembalikan (commit, sama-dengan-parent). `skip_dirs`: nama folder build; `skip`: path relatif folder state llmy.
/// File yang isinya belum jadi objek: (path, mode, ukuran, mtime ns, symlink, entri index).
type Pending = (PathBuf, u32, u64, u128, bool, Option<(u32, ObjectId)>);

#[allow(clippy::too_many_arguments)]
pub fn snapshot(root: &Path, reff: &str, parent: Option<&str>, msg: &str, skip_dirs: &[&str], skip: Option<&str>, cache: &mut Cache, big: &mut Option<(usize, u64)>) -> R<String> {
    let repo = open(root)?;
    let index = repo.index_or_empty().map_err(e)?;
    let index_mtime = std::fs::metadata(repo.git_dir().join("index")).ok().map_or(0, |m| mtime_ns(&m));
    // Entri index (dilacak): mode, id, stat.
    let mut tracked: HashMap<PathBuf, (u32, ObjectId, u64, u128)> = HashMap::new();
    let mut gitlinks: Vec<(PathBuf, ObjectId)> = vec![];
    for ent in index.entries() {
        if ent.stage_raw() != 0 {
            continue;
        }
        let Ok(p) = gix::path::from_bstr(ent.path(&index)).map(|p| p.into_owned()) else { continue };
        if ent.mode == gix::index::entry::Mode::COMMIT {
            gitlinks.push((p, ent.id));
            continue;
        }
        let ns = ent.stat.mtime.secs as u128 * 1_000_000_000 + ent.stat.mtime.nsecs as u128;
        tracked.insert(p, (ent.mode.bits(), ent.id, ent.stat.size as u64, ns));
    }
    // Semua folder leluhur file yang dilacak: folder yang diabaikan tetap ditelusuri bila memuat file dilacak.
    let tracked_dirs: std::collections::HashSet<PathBuf> =
        tracked.keys().flat_map(|p| p.ancestors().skip(1).map(Path::to_path_buf)).collect();
    let mut ex = repo.excludes(&index, None, gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped).map_err(e)?;
    let skip_path = skip.map(PathBuf::from);
    let mut files: BTreeMap<PathBuf, (u32, ObjectId)> = BTreeMap::new();
    // Folder yang dilewati tanpa ditelusuri: file yang dilacak di dalamnya tetap ikut seperti di index (seperti
    // `git add -A` dengan pathspec exclude atas index salinan).
    let mut skipped: Vec<PathBuf> = vec![];
    // Isi yang belum ada di objek: diputuskan sesudah penelusuran (`git::too_big`), baru ditulis.
    let mut pending: Vec<Pending> = vec![];
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(root.join(&rel)) else { continue };
        for de in rd.flatten() {
            let name = de.file_name();
            let r = rel.join(&name);
            let Ok(ft) = de.file_type() else { continue };
            if ft.is_dir() {
                if name == ".git" {
                    continue;
                }
                if skip_dirs.iter().any(|d| name == *d) || skip_path.as_ref() == Some(&r) {
                    skipped.push(r);
                    continue;
                }
                // Folder yang diabaikan dilewati utuh, kecuali ada file dilacak di dalamnya.
                if ex.at_path(&r, Some(gix::index::entry::Mode::DIR)).map_err(e)?.is_excluded() && !tracked_dirs.contains(&r) {
                    continue;
                }
                // Repo bersarang: seperti `git add`, dicatat sebagai gitlink ke HEAD-nya (tanpa commit: dilewati).
                if root.join(&r).join(".git").exists() {
                    if let Some(h) = gix::open(root.join(&r)).ok().and_then(|n| n.head_id().ok().map(|i| i.detach())) {
                        gitlinks.retain(|g| g.0 != r);
                        gitlinks.push((r, h));
                    }
                    continue;
                }
                stack.push(r);
                continue;
            }
            let t = tracked.get(&r);
            if t.is_none() && ex.at_path(&r, Some(gix::index::entry::Mode::FILE)).map_err(e)?.is_excluded() {
                continue;
            }
            let Ok(m) = std::fs::symlink_metadata(root.join(&r)) else { continue };
            let (size, ns) = (m.len(), mtime_ns(&m));
            let mode = if ft.is_symlink() {
                0o120000
            } else if !cfg!(unix) {
                // Windows tidak punya bit eksekusi: ikuti index.
                t.map_or(0o100644, |t| if t.0 == 0o100755 { 0o100755 } else { 0o100644 })
            } else if exec(&m) {
                0o100755
            } else {
                0o100644
            };
            if let Some(c) = cache.get(&r).filter(|c| c.0 == size && c.1 == ns && c.2 == mode) {
                files.insert(r, (mode, c.3));
                continue;
            }
            // Stat sama dengan index dan lebih tua dari file index (bukan "racy"): pakai id dari index.
            if let Some(t) = t.filter(|t| t.0 == mode && t.2 == size && t.3 == ns && ns < index_mtime) {
                files.insert(r.clone(), (mode, t.1));
                cache.insert(r, (size, ns, mode, t.1));
                continue;
            }
            pending.push((r, mode, size, ns, ft.is_symlink(), t.map(|t| (t.0, t.1))));
        }
    }
    let cand = pending.iter().filter(|p| !p.4).map(|p| (p.0.clone(), p.2)).collect();
    let (drop, bytes) = crate::git::too_big(cand, crate::git::file_max());
    *big = (!drop.is_empty()).then_some((drop.len(), bytes));
    let drop: std::collections::HashSet<PathBuf> = drop.into_iter().collect();
    for (r, mode, size, ns, link, t) in pending {
        if drop.contains(&r) {
            // Terlalu besar: yang dilacak tetap versi index (seperti pathspec exclude), yang baru tidak ikut.
            if let Some(t) = t {
                files.insert(r, t);
            }
            continue;
        }
        let data = if link {
            let l = std::fs::read_link(root.join(&r)).map_err(e)?;
            l.to_string_lossy().replace('\\', "/").into_bytes()
        } else {
            match std::fs::read(root.join(&r)) {
                Ok(d) => d,
                Err(_) => continue,
            }
        };
        let id = repo.write_blob(&data).map_err(e)?.detach();
        files.insert(r.clone(), (mode, id));
        cache.insert(r, (size, ns, mode, id));
    }
    if !skipped.is_empty() {
        let skipped: std::collections::HashSet<PathBuf> = skipped.into_iter().collect();
        for (p, t) in &tracked {
            if p.ancestors().skip(1).any(|a| skipped.contains(a)) {
                files.insert(p.clone(), (t.0, t.1));
            }
        }
    }
    // Submodule yang dilacak tetap ikut seperti di index.
    for (p, id) in gitlinks {
        files.insert(p, (0o160000, id));
    }
    let tree = write_tree(&repo, &files)?;
    if let Some(p) = parent.and_then(|p| ObjectId::from_hex(p.as_bytes()).ok())
        && repo.find_commit(p).ok().and_then(|c| c.tree_id().ok()).map(|t| t.detach()) == Some(tree)
    {
        return Ok(p.to_string());
    }
    let who = gix::actor::Signature { name: "llmy".into(), email: "llmy@localhost".into(), time: gix::date::Time::now_local_or_utc() };
    let commit = gix::objs::Commit {
        tree,
        parents: parent.and_then(|p| ObjectId::from_hex(p.as_bytes()).ok()).into_iter().collect(),
        author: who.clone(),
        committer: who,
        encoding: None,
        message: msg.into(),
        extra_headers: vec![],
    };
    let id = repo.write_object(&commit).map_err(e)?.detach();
    repo.reference(reff, id, gix::refs::transaction::PreviousValue::Any, "llmy snapshot").map_err(e)?;
    Ok(id.to_string())
}

#[derive(Default)]
struct Dir {
    files: Vec<(String, u32, ObjectId)>,
    dirs: BTreeMap<String, Dir>,
}

/// Tree git dari daftar file (path relatif -> mode, id), ditulis dari bawah ke atas dalam satu lintasan.
fn write_tree(repo: &gix::Repository, files: &BTreeMap<PathBuf, (u32, ObjectId)>) -> R<ObjectId> {
    let mut top = Dir::default();
    for (p, (mode, id)) in files {
        let comps: Vec<String> = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let Some((name, dirs)) = comps.split_last() else { continue };
        let mut d = &mut top;
        for c in dirs {
            d = d.dirs.entry(c.clone()).or_default();
        }
        d.files.push((name.clone(), *mode, *id));
    }
    fn put(repo: &gix::Repository, d: &Dir) -> R<ObjectId> {
        use gix::object::tree::EntryKind;
        let mut entries = Vec::with_capacity(d.files.len() + d.dirs.len());
        for (name, mode, id) in &d.files {
            let kind = match mode {
                0o100755 => EntryKind::BlobExecutable,
                0o120000 => EntryKind::Link,
                0o160000 => EntryKind::Commit,
                _ => EntryKind::Blob,
            };
            entries.push(gix::objs::tree::Entry { mode: kind.into(), filename: name.as_str().into(), oid: *id });
        }
        for (name, sub) in &d.dirs {
            entries.push(gix::objs::tree::Entry { mode: EntryKind::Tree.into(), filename: name.as_str().into(), oid: put(repo, sub)? });
        }
        entries.sort();
        repo.write_object(gix::objs::Tree { entries }).map(|i| i.detach()).map_err(e)
    }
    put(repo, &top)
}

/// Isi satu tree: nama -> (mode, id).
fn entries(repo: &gix::Repository, id: Option<ObjectId>) -> R<BTreeMap<String, (gix::objs::tree::EntryMode, ObjectId)>> {
    let Some(id) = id else { return Ok(BTreeMap::new()) };
    let t = repo.find_tree(id).map_err(e)?;
    let d = t.decode().map_err(e)?;
    Ok(d.entries.iter().map(|x| (x.filename.to_str_lossy().into_owned(), (x.mode, x.oid.to_owned()))).collect())
}

/// Path yang berbeda antara dua tree; subtree dengan id sama dilompati (seperti git).
fn diff(repo: &gix::Repository, a: Option<ObjectId>, b: Option<ObjectId>, prefix: &str, out: &mut Vec<String>) -> R<()> {
    if a == b {
        return Ok(());
    }
    let (x, y) = (entries(repo, a)?, entries(repo, b)?);
    let names: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
    for n in names {
        let path = if prefix.is_empty() { n.clone() } else { format!("{prefix}/{n}") };
        let (p, q) = (x.get(n), y.get(n));
        if p == q {
            continue;
        }
        let tree = |v: Option<&(gix::objs::tree::EntryMode, ObjectId)>| v.filter(|v| v.0.is_tree()).map(|v| v.1);
        let blob = |v: Option<&(gix::objs::tree::EntryMode, ObjectId)>| v.filter(|v| !v.0.is_tree()).copied();
        let (ta, tb) = (tree(p), tree(q));
        if ta.is_some() || tb.is_some() {
            diff(repo, ta, tb, &path, out)?;
        }
        if blob(p) != blob(q) {
            out.push(path);
        }
    }
    Ok(())
}

fn root_tree(repo: &gix::Repository, commit: &str) -> R<ObjectId> {
    let id = ObjectId::from_hex(commit.as_bytes()).map_err(e)?;
    repo.find_commit(id).map_err(e)?.tree_id().map(|t| t.detach()).map_err(e)
}

/// Isi mentah file `rel` (garis miring `/`) di snapshot `commit`.
pub fn bytes(root: &Path, commit: &str, rel: &str) -> Option<Vec<u8>> {
    let repo = open(root).ok()?;
    let id = ObjectId::from_hex(commit.as_bytes()).ok()?;
    let tree = repo.find_commit(id).ok()?.tree().ok()?;
    let ent = tree.lookup_entry_by_path(rel).ok()??;
    if ent.mode().is_tree() || ent.mode().is_commit() {
        return None;
    }
    Some(ent.object().ok()?.detach().data)
}

/// Path relatif yang berbeda antara dua snapshot.
pub fn changed(root: &Path, a: &str, b: &str) -> R<Vec<String>> {
    let repo = open(root)?;
    let mut out = vec![];
    diff(&repo, Some(root_tree(&repo, a)?), Some(root_tree(&repo, b)?), "", &mut out)?;
    out.sort();
    Ok(out)
}

/// Ringkasan seperti `git diff --stat`: baris per file (+/-) dan jumlah total.
pub fn stat(root: &Path, a: &str, b: &str) -> R<String> {
    let paths = changed(root, a, b)?;
    let mut rows: Vec<(String, String)> = vec![];
    let (mut ins, mut del) = (0, 0);
    for p in &paths {
        let (old, new) = (bytes(root, a, p).unwrap_or_default(), bytes(root, b, p).unwrap_or_default());
        if old.contains(&0) || new.contains(&0) {
            rows.push((p.clone(), format!("Bin {} -> {} bytes", old.len(), new.len())));
            continue;
        }
        let (o, n) = (old.to_str_lossy(), new.to_str_lossy());
        let input = gix::diff::blob::InternedInput::new(o.as_ref(), n.as_ref());
        let d = gix::diff::blob::Diff::compute(gix::diff::blob::Algorithm::Histogram, &input);
        let (i, r) = (d.count_additions() as usize, d.count_removals() as usize);
        ins += i;
        del += r;
        rows.push((p.clone(), format!("{} {}{}", i + r, "+".repeat(i.min(40)), "-".repeat(r.min(40)))));
    }
    if rows.is_empty() {
        return Ok(String::new());
    }
    let w = rows.iter().map(|r| r.0.chars().count()).max().unwrap_or(0).min(80);
    let mut s: Vec<String> = rows.iter().map(|(p, t)| format!(" {p:<w$} | {t}")).collect();
    let n = rows.len();
    s.push(format!(" {n} file{} changed, {ins} insertion{}(+), {del} deletion{}(-)", if n == 1 { "" } else { "s" }, if ins == 1 { "" } else { "s" }, if del == 1 { "" } else { "s" }));
    Ok(s.join("\n"))
}

/// Ref sesi llmy (`refs/llmy/*`) dengan waktu commit ujungnya (detik Unix).
pub fn session_refs(root: &Path) -> Vec<(String, u64)> {
    let Ok(repo) = open(root) else { return vec![] };
    let Ok(plat) = repo.references() else { return vec![] };
    let Ok(it) = plat.prefixed("refs/llmy/") else { return vec![] };
    it.flatten()
        .filter_map(|mut r| {
            let name = r.name().as_bstr().to_string();
            let t = r.peel_to_commit().ok()?.time().ok()?.seconds;
            Some((name, t.max(0) as u64))
        })
        .collect()
}

/// Hapus satu ref.
pub fn delete_ref(root: &Path, name: &str) -> R<()> {
    let repo = open(root)?;
    repo.find_reference(name).map_err(e)?.delete().map_err(e)
}
