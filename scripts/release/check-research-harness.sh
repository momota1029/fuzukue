#!/usr/bin/env bash
set -euo pipefail

exe=$1
stage=$2
mkdir -p -- "$stage"

# The packaged binary embeds the templates and the comment layer. Test the
# installed command with a PATH that cannot supply an interpreter.
export PATH=
"$exe" research-harness export-skills "$stage/skills"
[[ -f "$stage/skills/writing-harness/SKILL.md" ]]
[[ -f "$stage/skills/method-harness/SKILL.md" ]]
[[ $(<"$stage/skills/writing-harness/secretaire-path.txt") -ef "$exe" ]]
[[ $(<"$stage/skills/method-harness/secretaire-path.txt") -ef "$exe" ]]
[[ -f "$stage/skills/writing-harness/scripts/external_tools.py" ]]
[[ -f "$stage/skills/writing-harness/scripts/cards.py" ]]
[[ -f "$stage/skills/method-harness/scripts/method.py" ]]
"$exe" research-harness method --root "$stage/method" init
"$exe" research-harness writing init "$stage/writing"
[[ -d "$stage/method/runs" && -f "$stage/writing/structure.yaml" ]]
"$exe" research-harness writing --root "$stage/writing" status
printf '%s\n' '<body>A synthetic reading page.</body>' > "$stage/page.html"
"$exe" research-harness comment-layer "$stage/page.html" --lang ja
[[ $(<"$stage/page.html") == *'<!-- comment-layer -->'* ]]
