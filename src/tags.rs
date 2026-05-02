use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub struct TagDef {
    pub name: String,
    pub shortcut: char, // uppercase A-Z
    pub color: u32,     // 0x00RRGGBB
}

#[derive(Serialize, Deserialize)]
struct TagDefRaw {
    name: String,
    shortcut: String,
    color: String,
}

#[derive(Serialize, Deserialize)]
struct TagFile {
    tags: Vec<TagDefRaw>,
}

pub struct TagStore {
    pub defs: Vec<TagDef>,
    pub assignments: HashMap<PathBuf, Vec<String>>,
}

fn parse_color(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

fn format_color(c: u32) -> String {
    format!("#{:06X}", c & 0xFFFFFF)
}

fn canon_key(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

impl TagStore {
    pub fn load(exe_dir: &Path) -> Self {
        let defs = Self::load_defs(exe_dir);
        let assignments = Self::load_assignments(exe_dir);
        TagStore { defs, assignments }
    }

    fn load_defs(exe_dir: &Path) -> Vec<TagDef> {
        let path = exe_dir.join("tags.json");
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => return Vec::new(),
        };
        let parsed: TagFile = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => return Vec::new(),
        };
        parsed
            .tags
            .into_iter()
            .filter_map(|r| {
                let sc = r.shortcut.chars().next()?.to_ascii_uppercase();
                if !sc.is_ascii_alphabetic() {
                    return None;
                }
                let color = parse_color(&r.color)?;
                Some(TagDef {
                    name: r.name,
                    shortcut: sc,
                    color,
                })
            })
            .collect()
    }

    fn load_assignments(exe_dir: &Path) -> HashMap<PathBuf, Vec<String>> {
        let path = exe_dir.join("tags.txt");
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => return HashMap::new(),
        };
        let mut out = HashMap::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            let (p, tags) = match line.split_once('|') {
                Some(x) => x,
                None => continue,
            };
            let tag_list: Vec<String> = tags
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if tag_list.is_empty() {
                continue;
            }
            out.insert(canon_key(Path::new(p)), tag_list);
        }
        out
    }

    pub fn save_defs(&self, exe_dir: &Path) -> io::Result<()> {
        let raw = TagFile {
            tags: self
                .defs
                .iter()
                .map(|d| TagDefRaw {
                    name: d.name.clone(),
                    shortcut: d.shortcut.to_string(),
                    color: format_color(d.color),
                })
                .collect(),
        };
        let json = serde_json::to_string_pretty(&raw)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        atomic_write(&exe_dir.join("tags.json"), json.as_bytes())
    }

    pub fn save_assignments(&self, exe_dir: &Path) -> io::Result<()> {
        let mut lines: Vec<String> = self
            .assignments
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(p, v)| format!("{}|{}", p.display(), v.join(",")))
            .collect();
        lines.sort();
        let body = lines.join("\r\n");
        atomic_write(&exe_dir.join("tags.txt"), body.as_bytes())
    }

    pub fn toggle(&mut self, image: &Path, tag_name: &str) {
        let key = canon_key(image);
        let entry = self.assignments.entry(key).or_default();
        if let Some(pos) = entry.iter().position(|t| t == tag_name) {
            entry.remove(pos);
        } else {
            entry.push(tag_name.to_string());
        }
    }

    pub fn tags_for(&self, image: &Path) -> Vec<&TagDef> {
        let key = canon_key(image);
        let names = match self.assignments.get(&key) {
            Some(v) => v,
            None => return Vec::new(),
        };
        names
            .iter()
            .filter_map(|n| self.defs.iter().find(|d| &d.name == n))
            .collect()
    }

    pub fn def_by_shortcut(&self, key: char) -> Option<&TagDef> {
        let up = key.to_ascii_uppercase();
        self.defs.iter().find(|d| d.shortcut == up)
    }
}

fn atomic_write(target: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = target.with_extension(
        target
            .extension()
            .map(|e| format!("{}.tmp", e.to_string_lossy()))
            .unwrap_or_else(|| "tmp".to_string()),
    );
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    if target.exists() {
        let _ = fs::remove_file(target);
    }
    fs::rename(&tmp, target)
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}
