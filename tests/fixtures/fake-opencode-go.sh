#!/bin/sh
[ "$#" = 3 ] && [ "$1 $2 $3" = "api get /api/experimental/usage/limits" ] || exit 2
echo '{"workspace":{"name":"Fixture"},"go":{"monthly":{"limited":false,"percent":60,"resetsAt":1796000000123}}}'
