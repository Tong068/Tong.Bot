#!/bin/sh
# A synthetic Linux startup/static-files/permissions check; no QQ account is loaded.
set -eu
app_directory=$(realpath "${1:?Pass the self-contained linux-x64 publish directory}")
umask 077
test_directory=$(mktemp -d /tmp/tong-bot-startup.XXXXXX)
process_id=
cleanup() {
    if [ -n "$process_id" ]; then kill "$process_id" 2>/dev/null || true; wait "$process_id" 2>/dev/null || true; fi
    case "$test_directory" in /tmp/tong-bot-startup.*) rm -rf -- "$test_directory" ;; esac
}
trap cleanup EXIT HUP INT TERM
export TONG_BOT_DATA="$test_directory/data"
export TONG_BOT_ADMIN_ORIGIN=http://127.0.0.1:18085
export ASPNETCORE_URLS="$TONG_BOT_ADMIN_ORIGIN"
export TONG_BOT_ADMIN_USERNAME=linux-startup
TONG_BOT_ADMIN_PASSWORD=$(cat /proc/sys/kernel/random/uuid)
export TONG_BOT_ADMIN_PASSWORD
unset TONG_BOT_SIGN_URL TONG_BOT_SIGN_TOKEN TONG_BOT_SIGN_TOKEN_FILE TONG_BOT_ONEBOT_TOKEN
unset TONG_BOT_REVERSE_WS_URL TONG_BOT_HTTP_EVENT_URL TONG_BOT_ONEBOT_INSTANCE
cd "$app_directory"
./Tong.Bot > "$test_directory/output" 2>&1 &
process_id=$!
attempt=0
until curl -fsS "$ASPNETCORE_URLS/healthz" -o "$test_directory/health" 2>/dev/null; do
    attempt=$((attempt + 1))
    if [ "$attempt" -ge 100 ] || ! kill -0 "$process_id" 2>/dev/null; then
        cat "$test_directory/output"
        exit 1
    fi
    sleep 0.1
done
curl -fsS "$ASPNETCORE_URLS/admin/" -o "$test_directory/index"
asset=$(sed -n 's/.*src="\([^"]*\.js\)".*/\1/p' "$test_directory/index")
test -n "$asset"
curl -fsS "$ASPNETCORE_URLS$asset" -o "$test_directory/script"
test -s "$test_directory/script"
test "$(curl -s -o /dev/null -w '%{http_code}' "$ASPNETCORE_URLS/admin/api/instances")" = 401
test "$(stat -c %a "$TONG_BOT_DATA")" = 700
test "$(stat -c %a "$TONG_BOT_DATA/admin.json")" = 600
printf '%s\n' 'PASS actual Linux process, production JS, admin 401, private directory 0700 and file 0600'
