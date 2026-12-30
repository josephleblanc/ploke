// Shared by the recording and the answering build script: what a build script is told by Cargo, as text.
#[allow(warnings)]
mod __gen_script {
    use std::{env, fs, path::Path, collections::hash_map::DefaultHasher, hash::{Hash, Hasher}};
    pub fn key() -> String {
        let mut all: Vec<String> = env::vars().filter(|&(ref k, _)| ["CARGO_FEATURE_", "CARGO_CFG_"].iter().any(|p| k.starts_with(p)) || ["CARGO_MANIFEST_DIR", "TARGET", "HOST", "PROFILE", "OPT_LEVEL"].contains(&k.as_str())).map(|(k, v)| format!("{}={}", k, v)).collect();
        all.sort();
        all.join("\n")
    }
    pub fn out() -> String { env::var("OUT_DIR").unwrap() }
    pub fn remember() { fs::write(Path::new(&out()).join(".gen-key"), format!("{}\n\n{}", key(), out())).unwrap(); }
    fn copy(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for e in fs::read_dir(from).unwrap() { let e = e.unwrap(); let t = to.join(e.file_name()); if e.path().is_dir() { copy(&e.path(), &t) } else { fs::copy(e.path(), t).unwrap(); } }
    }
    /// Runs nothing: prints the recorded lines and puts the recorded files in place, or fails.
    pub fn answer() {
        let mut h = DefaultHasher::new(); key().hash(&mut h);
        let dir = Path::new(&env::var("GEN_SCRIPTS").unwrap()).join(format!("{:016x}", h.finish()));
        let known = fs::read_to_string(dir.join("key")).unwrap_or_else(|_| panic!("no checked record of this build script"));
        let mut parts = known.split("\n\n");
        assert_eq!(parts.next().unwrap(), key());
        let old = parts.next().unwrap();
        print!("{}", fs::read_to_string(dir.join("stdout")).unwrap().replace(old, &out()));
        copy(&dir.join("out"), Path::new(&out()));
    }
}
