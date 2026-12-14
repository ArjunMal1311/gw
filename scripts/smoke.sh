#!/usr/bin/env bash
# Try the real `gw` binary end to end, with no real keys: a fake vendor
# (scripts/fake_vendor.py), a throwaway config folder, and real client calls:
#   - Gemini through Google's own SDK (needs google-genai; set PYTHON to a Python
#     that has it, or that part is skipped)
#   - OpenAI-style chat and ElevenLabs-style speech through curl
#
# Usage: scripts/smoke.sh            (memory store)
#        GW_STORE=redis GW_REDIS_URL=redis://127.0.0.1:6391/0 scripts/smoke.sh
# Settings: GW_PORT (8091), VENDOR_PORT (8092), CALLS (300), PYTHON (python3)
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
export GW_PORT=${GW_PORT:-8091}
export GW_STORE=${GW_STORE:-memory}
VENDOR_PORT=${VENDOR_PORT:-8092}
CALLS=${CALLS:-300}
PYTHON=${PYTHON:-python3}
WORK=$(mktemp -d)
export GW_CONFIG_DIR="$WORK/config"
export GW_LOG_DIR="$WORK/logs"
GW_URL="http://127.0.0.1:$GW_PORT"
VENDOR_URL="http://127.0.0.1:$VENDOR_PORT"
PIDS=()
cleanup() {
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null || true; done
  rm -rf "$WORK"
}
trap cleanup EXIT

echo "== build"
cargo build -q --manifest-path "$ROOT/Cargo.toml"
GW="$ROOT/target/debug/gw"

echo "== fake vendor on $VENDOR_URL"
python3 "$ROOT/scripts/fake_vendor.py" "$VENDOR_PORT" >/dev/null &
PIDS+=($!)

echo "== configure (in a temporary folder)"
"$GW" init >/dev/null
for template in gemini openai elevenlabs; do
  "$GW" service add "$template" --base-url "$VENDOR_URL" >/dev/null
done
# Raise the free-tier limits so a few hundred calls finish in seconds.
sed -i 's/requests_per_minute: 15, requests_per_day: 500/requests_per_minute: 6000, requests_per_day: 50000/' \
  "$GW_CONFIG_DIR/services/gemini.yaml"
# Three keys per service: one fine, one rate limited every 3rd call, one invalid.
# A fresh run number in each key gives fresh key ids, so a Redis store that still
# remembers an earlier run does not change this one.
RUN=$(date +%s)
for service in gemini openai elevenlabs; do
  printf 'fake-%s-good-%s-0000\nfake-%s-limited-%s-LIM2\nfake-%s-dead-%s-BAD1\n' \
    "$service" "$RUN" "$service" "$RUN" "$service" "$RUN" | "$GW" keys add "$service" | tail -1
done

echo "== gw serve on $GW_URL (store: $GW_STORE)"
"$GW" serve >"$WORK/gw.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 50); do
  curl -sf "$GW_URL/health" >/dev/null && break
  sleep 0.1
done
curl -sf "$GW_URL/health" >/dev/null || { cat "$WORK/gw.log"; exit 1; }

failed=0

echo "== Gemini through the google-genai SDK"
if "$PYTHON" -c "import google.genai" 2>/dev/null; then
  "$PYTHON" "$ROOT/scripts/sdk_check.py" "$GW_URL" "$CALLS" || failed=1
else
  echo "skipped: $PYTHON has no google-genai (set PYTHON=...)"
fi

statuses() { sort | uniq -c | awk '{printf "%s x%s  ", $2, $1} END {print ""}'; }

echo "== OpenAI-style chat through curl (30 calls)"
for i in $(seq 30); do
  curl -s -o /dev/null -w '%{http_code}\n' "$GW_URL/openai/v1/chat/completions" \
    -H 'authorization: Bearer dummy' -H 'content-type: application/json' \
    -d "{\"model\":\"gpt-fake\",\"messages\":[{\"role\":\"user\",\"content\":\"hi $i\"}]}"
done | tee "$WORK/openai" | statuses
grep -qv '^200$' "$WORK/openai" && failed=1

echo "== ElevenLabs-style speech through curl (15 calls, 1 MiB audio each)"
for i in $(seq 15); do
  curl -s -o "$WORK/audio.mp3" -w '%{http_code} %{size_download}\n' \
    "$GW_URL/elevenlabs/v1/text-to-speech/voice123" \
    -H 'xi-api-key: dummy' -H 'content-type: application/json' \
    -d '{"text":"hello there","model_id":"eleven_fake"}'
done | tee "$WORK/eleven" | statuses
grep -qv '^200 1048576$' "$WORK/eleven" && failed=1

echo "== per-minute limit (template default for other models: 5 per key per minute)"
# Two usable keys -> at most 10 calls this minute; with x-gw-wait: 0 the rest must be
# refused by gw itself (429 + Retry-After), never sent to the vendor.
for i in $(seq 14); do
  curl -s -o /dev/null -w '%{http_code}\n' -H 'x-gw-wait: 0' -H 'content-type: application/json' \
    "$GW_URL/gemini/v1beta/models/gemini-other:generateContent" -d '{"contents":[]}'
done | tee "$WORK/limited" | statuses
ok=$(grep -c '^200$' "$WORK/limited" || true)
{ [ "$ok" -ge 1 ] && [ "$ok" -le 10 ] && grep -q '^429$' "$WORK/limited"; } || failed=1
curl -s -D - -o /dev/null -H 'x-gw-wait: 0' "$GW_URL/gemini/v1beta/models/gemini-other:generateContent" \
  -d '{}' | grep -iE '^(retry-after|x-gw-error):'

echo "== gateway headers on one call"
curl -s -D - -o /dev/null "$GW_URL/openai/v1/chat/completions" \
  -H 'content-type: application/json' -d '{"model":"gpt-fake","messages":[]}' | grep -i '^x-gw-'

echo "== what the vendor saw (calls per key, last 4 characters)"
curl -s "$VENDOR_URL/_stats"; echo

echo "== gw status gemini"
"$GW" status gemini || failed=1

echo "== gw why gemini BAD1"
"$GW" why gemini BAD1 | head -8 || failed=1

echo "== gw logs -n 4"
"$GW" logs -n 4 || failed=1
if grep -rEq 'fake-[a-z]+-(good|limited|dead)' "$WORK/logs"; then
  echo "FAIL: a full key appeared in the call log"
  failed=1
fi

echo "== what gw logged about refusals"
grep -o 'reason="[a-z_]*"' "$WORK/gw.log" | sort | uniq -c || echo "none"
if grep -Eq 'fake-[a-z]+-(good|limited|dead)' "$WORK/gw.log"; then
  echo "FAIL: a full key appeared in gw's log"
  failed=1
fi

[ "$failed" = 0 ] && echo "== ALL GOOD" || { echo "== SOMETHING FAILED (gw log below)"; tail -30 "$WORK/gw.log"; exit 1; }
