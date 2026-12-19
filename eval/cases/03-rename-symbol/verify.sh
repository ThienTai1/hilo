#!/bin/sh
set -e
test "$(grep -ro old_name src | wc -l | tr -d ' ')" = "0"
test "$(grep -ro new_name src | wc -l | tr -d ' ')" = "4"
