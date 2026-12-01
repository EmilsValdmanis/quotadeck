#!/bin/sh
[ "$#" = 2 ] && [ "$1" = usage ] && [ "$2" = --json ] || exit 2
echo '{"allowance":{"weekly":{"usedPercent":32}}}'
