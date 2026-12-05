#!/bin/sh
# A synthetic Linux startup/static-files/permissions check; no QQ account is loaded.
set -eu
app_directory=$(realpath "${1:?Pass the Rust Linux release directory containing tong-server and wwwroot}")
test -x "$app_directory/tong-server"
test -f "$app_directory/wwwroot/index.html"
umask 077
test_directory=$(mktemp -d /tmp/tong-bot-startup.XXXXXX)
process_id=
cleanup() {
    if [ -n "$process_id" ]; then kill "$process_id" 2>/dev/null || true; wait "$process_id" 2>/dev/null || true; fi
    case "$test_directory" in /tmp/tong-bot-startup.*) rm -rf -- "$test_directory" ;; esac
}
trap cleanup EXIT HUP INT TERM
export TONG_BOT_DATA="$test_directory/data"
export TONG_BOT_HOST=127.0.0.1
export TONG_BOT_PORT=18085
export TONG_BOT_WEB_DIR="$app_directory/wwwroot"
export TONG_BOT_ADMIN_ORIGIN=http://127.0.0.1:18085
export TONG_BOT_ADMIN_USERNAME=linux-startup
TONG_BOT_ADMIN_PASSWORD=$(cat /proc/sys/kernel/random/uuid)
export TONG_BOT_ADMIN_PASSWORD
unset TONG_BOT_SIGN_TOKEN_FILE || true
# Intentionally unreachable: HTTP can start, external-sign readiness must fail.
export TONG_BOT_SIGN_URL=http://127.0.0.1:1
export TONG_BOT_SIGN_TOKEN=synthetic-startup-fixture
unset TONG_BOT_SIGN_PROTOCOL
cd "$app_directory"
./tong-server > "$test_directory/output" 2>&1 &
process_id=$!
attempt=0
until curl -fsS "$TONG_BOT_ADMIN_ORIGIN/healthz" -o "$test_directory/health" 2>/dev/null; do
    attempt=$((attempt + 1))
    if [ "$attempt" -ge 100 ] || ! kill -0 "$process_id" 2>/dev/null; then
        cat "$test_directory/output"
        exit 1
    fi
    sleep 0.1
done
test "$(curl -s -o /dev/null -w '%{http_code}' "$TONG_BOT_ADMIN_ORIGIN/readyz")" = 503
grep -q '"alive":true' "$test_directory/health"
curl -fsS "$TONG_BOT_ADMIN_ORIGIN/admin/" -o "$test_directory/index"
asset=$(sed -n 's/.*src="\([^"]*\.js\)".*/\1/p' "$test_directory/index")
test -n "$asset"
curl -fsS "$TONG_BOT_ADMIN_ORIGIN$asset" -o "$test_directory/script"
test -s "$test_directory/script"
test "$(curl -s -o /dev/null -w '%{http_code}' "$TONG_BOT_ADMIN_ORIGIN/admin/api/instances")" = 401
test "$(curl -s -o /dev/null -w '%{http_code}' "$TONG_BOT_ADMIN_ORIGIN/api/")" = 404
test "$(curl -s -X PATCH -o /dev/null -w '%{http_code}' "$TONG_BOT_ADMIN_ORIGIN/api/admin/users")" = 404
test "$(stat -c %a "$TONG_BOT_DATA")" = 700
test "$(stat -c %a "$TONG_BOT_DATA/.private/tong-client/admin.json")" = 600
printf '%s\n' 'PASS native Rust process, production JS, admin 401, removed API 404, private directory 0700 and credential 0600'
