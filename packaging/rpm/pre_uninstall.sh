# On removal ($1 = 0), stopping ufod rolls back a running experiment first.
if [ "$1" -eq 0 ]; then
    systemctl disable --now ufod.service >/dev/null 2>&1 || :
fi
