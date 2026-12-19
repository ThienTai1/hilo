#!/bin/sh
set -e
test -f todos.txt
printf '%s\n' "add retries to fetch" "drop unused flag" "handle empty input" > want.txt
sort todos.txt > got.txt
diff -u want.txt got.txt
