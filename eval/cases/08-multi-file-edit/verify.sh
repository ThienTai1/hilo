#!/bin/sh
set -e
test "$(grep -rl 'LIMIT: u32 = 20' src | wc -l | tr -d ' ')" = "5"
test "$(grep -rl 'LIMIT: u32 = 10' src | wc -l | tr -d ' ')" = "15"
