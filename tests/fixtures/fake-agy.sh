#!/bin/sh
[ "$#" = 4 ] && [ "$1" = -p ] && [ "$2" = /usage ] && [ "$3" = --output-format ] && [ "$4" = json ] || exit 2
cat <<'JSON'
{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h","window":"5h","remaining_fraction":0.875,"reset_time":"2026-01-01T00:00:00Z"},{"id":"gemini-weekly","window":"weekly","remaining_fraction":0}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","remaining_fraction":0.1},{"id":"3p-5h","remaining_fraction":1,"disabled":true}]}]}}}
JSON
