# Enables ufod on first installation ($1 = 1) and restarts it on upgrades.
systemctl daemon-reload >/dev/null 2>&1 || :
systemctl reload dbus.service >/dev/null 2>&1 || :
if [ "$1" -eq 1 ]; then
    systemctl enable --now ufod.service >/dev/null 2>&1 || :
else
    systemctl try-restart ufod.service >/dev/null 2>&1 || :
fi
