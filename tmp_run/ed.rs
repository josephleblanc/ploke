fn go(v: Vec<u8>) { let v = v.into_iter(); }
---
trait Own {} fn go(v: Vec<u8>) { let v = v.len(); let c = "a".to_string(); let c = c.clone();  let x = Some(1u8).into_iter(); }
