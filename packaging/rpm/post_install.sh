# Enables ufod on first installation ($1 = 1) and restarts it on upgrades.
systemctl daemon-reload >/dev/null 2>&1 || :
systemctl reload dbus.service >/dev/null 2>&1 || :
# Gives the G key its code without a restart.
systemd-hwdb update >/dev/null 2>&1 || :
udevadm trigger --action=change --subsystem-match=input --sysname-match='event*' >/dev/null 2>&1 || :
if [ "$1" -eq 1 ]; then
    systemctl enable --now ufod.service >/dev/null 2>&1 || :
else
    systemctl try-restart ufod.service >/dev/null 2>&1 || :
fi
