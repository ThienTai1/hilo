#!/bin/sh
set -e
test -f answer.txt
test "$(cat answer.txt)" = "2026-01-01T00:00:00Z ERROR code=42 disk full"
