pub fn go(names: Vec<String>, flag: Option<u8>, f: &mut std::fmt::Formatter) -> std::fmt::Result {
    for (i, name) in names.iter().enumerate() {
        if i > 0 || flag.is_some() {
            f.write_str("::")?;
        }
    }
    let mut n = 0;
    for i in 1..=n {
        names[i - 1].len();
        names[n].len();
        n += 1;
    }
    let x = !0 as *mut u8;
    Ok(())
}
