#!/usr/bin/env bash
# Takes the screenshots of docs/images from the demo data: three pages, two languages, two
# themes. Needs Firefox, ImageMagick and optipng.
set -euo pipefail

cd "$(dirname "$0")"
out="$(cd ../.. && pwd)/docs/images"
work="$(mktemp -d)"
port=4180
npm run build >/dev/null

# Firefox takes the picture on the load event, before the page has its data. Each page is shown
# in a frame whose own load event waits for a slow image.
cat >"$work/server.mjs" <<'SERVER'
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, join } from "node:path";
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".png": "image/png", ".svg": "image/svg+xml" };
createServer(async (request, response) => {
  const { pathname } = new URL(request.url, "http://localhost");
  if (pathname === "/slow.svg") return setTimeout(() => response.end(), 2500);
  if (pathname.startsWith("/frame/")) {
    response.setHeader("content-type", "text/html");
    return response.end(`<style>*{margin:0;border:0}iframe{width:100vw;height:100vh;display:block}img{position:fixed}</style>
      <iframe src="/#${pathname.slice(7)}"></iframe><img src="/slow.svg?${Date.now()}">`);
  }
  const file = pathname === "/" ? "/index.html" : pathname;
  response.setHeader("content-type", types[extname(file)] ?? "application/octet-stream");
  response.end(await readFile(join(process.argv[2], file)).catch(() => ""));
}).listen(Number(process.argv[3]), "127.0.0.1");
SERVER
node "$work/server.mjs" "$PWD/dist" "$port" &
server=$!
trap 'kill "$server" 2>/dev/null || true; rm -rf "$work"' EXIT
sleep 1

shot() { # profile page height file
    timeout 60 firefox --headless --no-remote --profile "$1" --window-size="1400,$3" \
        --screenshot "$4" "http://127.0.0.1:$port/frame/$2" >/dev/null 2>&1
}

for lang in en pt-BR; do
    for theme in light dark; do
        profile="$work/$lang-$theme"
        mkdir -p "$profile/chrome"
        dark=0 override=1
        [[ "$theme" == dark ]] && dark=1 override=0
        cat >"$profile/user.js" <<PREFS
user_pref("intl.accept_languages", "$lang");
user_pref("intl.locale.requested", "$lang");
user_pref("ui.systemUsesDarkTheme", $dark);
user_pref("layout.css.prefers-color-scheme.content-override", $override);
user_pref("toolkit.legacyUserProfileCustomizations.stylesheets", true);
PREFS
        echo '.banner.info { display: none !important; }' >"$profile/chrome/userContent.css"
        for page in dashboard:1180 profiles:1120 diagnostics:780; do
            IFS=: read -r name height <<<"$page"
            file="$out/$name-$lang-$theme.png"
            shot "$profile" "$name" "$height" "$file"
            optipng -quiet "$file"
        done
        echo "$lang $theme"
    done
done
