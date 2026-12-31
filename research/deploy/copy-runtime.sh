#!/usr/bin/env bash
# Use the same explicit list for a Linux archive and a fresh private deployment.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
dest="$(cd "${1:?pass the destination directory}" && pwd)/research"
mkdir "$dest"
mkdir "$dest/deploy" "$dest/web"
cd "$root/research"
for file in \
    {__init__,__main__,access,bridge,catalog,gateway,importer,issue}.py \
    {quotes,ranking,reports,rights,server,storage,top,watch}.py \
    {catalog,access,rights,import}.sql requirements.txt \
    deploy/{chime-research,copy-runtime.sh,live.conf} \
    deploy/chime-research{,-watch,-top}.service \
    web/{app.js,client.js,sw.js,index.html,style.css,manifest.webmanifest} \
    web/{icon.svg,icon-192.png,icon-512.png}; do
    test -f "$file" && test ! -L "$file" || exit 1
    cp "$file" "$dest/$file"
done
