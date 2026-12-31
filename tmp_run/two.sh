cargo test --locked -p syn_parser --lib -- the_list_has_no_impl --ignored 2>&1 | grep -E "panicked|test result|left|right|^error" -A12 | cut -c1-900 | head -60
bash tmp_run/five.sh $1
