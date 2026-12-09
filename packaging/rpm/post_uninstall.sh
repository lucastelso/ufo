systemctl daemon-reload >/dev/null 2>&1 || :
# cargo-generate-rpm cannot own directories, so on the final removal ($1 = 0) the package
# directories are removed when empty; an edited safety.toml (saved as .rpmsave) keeps /etc/ufo.
if [ "$1" -eq 0 ]; then
    rmdir /etc/ufo /usr/share/doc/ufo /usr/share/licenses/ufo >/dev/null 2>&1 || :
fi
