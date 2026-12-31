cargo check --locked -p syn_parser 2>&1 | awk "/^error/{p=1} /^warning/{p= (\$0 !~ /workspace dep|unused dep|manifest/)} p" | head -${1:-200}
