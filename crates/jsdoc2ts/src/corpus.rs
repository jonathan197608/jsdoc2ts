//! 语料枚举：只认 `.js`，不跟随 out/ 与 node_modules。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SourceFile {
    /// 相对语料根的路径，统一用 `/`
    pub rel: String,
    /// 绝对路径
    pub abs: PathBuf,
    /// 相对语料根的目录，`""` 表示根
    pub dir: String,
    /// 文件 stem（`91.js` → `91`）
    pub stem: String,
    /// 归属：`entry:route` / `entry:func` / `lib`
    pub role: String,
}

const SKIP_DIRS: &[&str] = &["out", "node_modules", ".git", "target"];

pub fn rel_path(root: &Path, p: &Path) -> String {
    let r = p.strip_prefix(root).unwrap_or(p);
    r.components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/")
}

/// 递归收集 `dir` 下的 `.js`。
pub fn walk_js(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for ent in entries.flatten() {
        let p = ent.path();
        if p.is_dir() {
            let name = p.file_name().and_then(|x| x.to_str()).unwrap_or("");
            if SKIP_DIRS.contains(&name) {
                continue;
            }
            walk_js(&p, out);
        } else if p.extension().and_then(|x| x.to_str()) == Some("js") {
            out.push(p);
        }
    }
}

fn make(root: &Path, p: PathBuf, role: &str) -> SourceFile {
    let rel = rel_path(root, &p);
    let dir = match rel.rfind('/') {
        Some(i) => rel[..i].to_string(),
        None => String::new(),
    };
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    SourceFile {
        rel,
        abs: p,
        dir,
        stem,
        role: role.to_string(),
    }
}

/// 按配置的 entry 与 libs 归类；别名表指向但未被覆盖的文件也纳入，防止漏扫。
pub fn collect(
    corpus_root: &Path,
    entries: &[(String, String)],
    lib_roots: &[String],
    alias: &BTreeMap<String, String>,
) -> Vec<SourceFile> {
    let mut by_rel: BTreeMap<String, SourceFile> = BTreeMap::new();

    for (path, kind) in entries {
        let mut files = Vec::new();
        walk_js(&corpus_root.join(path), &mut files);
        files.sort();
        for f in files {
            let sf = make(corpus_root, f, &format!("entry:{kind}"));
            by_rel.insert(sf.rel.clone(), sf);
        }
    }

    for root in lib_roots {
        let mut files = Vec::new();
        walk_js(&corpus_root.join(root), &mut files);
        files.sort();
        for f in files {
            let sf = make(corpus_root, f, "lib");
            by_rel.insert(sf.rel.clone(), sf);
        }
    }

    for target in alias.values() {
        let p = corpus_root.join(target);
        if p.is_file() {
            let rel = rel_path(corpus_root, &p);
            if !by_rel.contains_key(&rel) {
                let sf = make(corpus_root, p, "lib");
                by_rel.insert(sf.rel.clone(), sf);
            }
        }
    }

    by_rel.into_values().collect()
}
