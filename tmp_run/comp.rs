use std::path::*;
pub fn plain(path: &Path) -> usize { let mut parts = Vec::new(); for part in path.components() { match (part, parts.last()) { (Component::ParentDir, Some(Component::Normal(_))) => { parts.pop(); } _ => parts.push(part), } } parts.len() }
---
pub fn plain() -> usize { let mut parts = Vec::new(); let a = parts.last(); parts.push(1u8); parts.len() }
---
pub fn plain() -> usize { let mut parts = Vec::new(); match parts.last() { Some(1u8) => {} _ => {} } parts.push(1u8); parts.len() }
