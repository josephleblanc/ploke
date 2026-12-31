awk '/^---- .* stdout ----/{if(n&&!f)print n": "l; n=$2; f=0; l=""; next} /^failures:/{if(n&&!f)print n": "l; n=""} n&&/has data format 14/{f=1} n&&NF&&l==""&&!/panicked at/{l=$0}' ~/s-ploke-db.log | cut -c1-400
awk '/^---- .* stdout ----/{n=$2} n&&/has data format 14/{c[n]=1} END{for(i in c)k++; print k" tests with the old format"}' ~/s-ploke-db.log
ls -la --time-style=long-iso tests/backup_dbs/local | head -5
