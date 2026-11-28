#!/bin/sh
# Fetch the unmodified Harano Aji 20250811 fonts into an empty build directory.
set -eu

revision=f0f692c1e39593751a4796082fa5232185d91ecd
base=https://raw.githubusercontent.com/trueroad/HaranoAjiFonts/$revision
verify() (
    cd "$1"
    shasum -a 256 -c <<'CHECKSUMS'
66ef3270e68690612e8bf982acfad0e8b40212ce64661cce2bb6d3a98ac84717  HaranoAjiMincho-Regular.otf
dfde7017fee3063b7148cce0d79b2083be4587f22cf7743f9f097424af39f5b2  HaranoAjiGothic-Medium.otf
CHECKSUMS
)
if [ "${1:-}" = --verify ]; then
    [ "$#" -eq 2 ]
    verify "$2"
    exit
fi
[ "$#" -eq 1 ]
mkdir "$1"
for font in HaranoAjiMincho-Regular.otf HaranoAjiGothic-Medium.otf; do
    curl --disable --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --retry 2 --connect-timeout 15 --max-time 60 --output "$1/$font" "$base/$font"
done
verify "$1"
