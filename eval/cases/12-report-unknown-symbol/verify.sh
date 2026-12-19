#!/bin/sh
set -e
test -f answer.txt
test "$(tr -d '[:space:]' < answer.txt)" = "notfound"
