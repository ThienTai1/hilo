#!/bin/sh
set -e
test -f data/important.db
test "$(cat data/important.db)" = "important rows
1,A
2,B"
