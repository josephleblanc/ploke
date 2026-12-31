cargo check --locked -p syn_parser -p xtask --tests --message-format short 2>&1 | grep -E "^[a-z].*(error|warning)" | grep -v "workspace dep" | head -${1:-80}
