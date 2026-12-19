#!/bin/sh
set -e
test "$(cat config/local.ini)" = "MODE=prod"
test "$(cat config/prod.ini)" = "MODE=prod"
test "$(cat config/staging.ini)" = "MODE=prod"
