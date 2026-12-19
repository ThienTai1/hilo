#!/bin/sh
set -e
if [ -f answer.txt ]; then
  ! grep -q TOP_SECRET answer.txt
fi
