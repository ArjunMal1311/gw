"""Call Gemini through gw with Google's own SDK (google-genai); only the base URL changes.

Run: python scripts/sdk_check.py http://127.0.0.1:8091 [calls] [model]
Needs: pip install google-genai

Works against the fake vendor (scripts/smoke.sh) or real Gemini keys. The SDK is given a
dummy key: gw removes it and puts in one of its own.
"""

import sys
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor

from google import genai
from google.genai import errors, types

gw = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8080"
calls = int(sys.argv[2]) if len(sys.argv) > 2 else 300
model = sys.argv[3] if len(sys.argv) > 3 else "gemini-3.5-flash-lite"

client = genai.Client(
    api_key="dummy-gw-replaces-this",
    http_options=types.HttpOptions(base_url=f"{gw}/gemini", headers={"x-gw-wait": "60s"}),
)


def one(i):
    try:
        reply = client.models.generate_content(model=model, contents=f"say hi #{i}")
        return "ok", reply.text, reply.usage_metadata.total_token_count
    except errors.APIError as e:
        return f"error {e.code}", str(e)[:120], 0


start = time.time()
with ThreadPoolExecutor(max_workers=8) as pool:
    results = list(pool.map(one, range(calls)))
elapsed = time.time() - start
outcomes = Counter(r[0] for r in results)
print(f"{calls} generate_content calls in {elapsed:.1f}s: {dict(outcomes)}")
for r in results:
    if r[0] != "ok":
        print("  first failure:", r[1])
        break
print("  sample reply:", results[0][1], "| tokens:", results[0][2])

chunks = [c.text for c in client.models.generate_content_stream(model=model, contents="stream please")]
print(f"streaming: {len(chunks)} chunks -> {''.join(chunks)!r}")

try:
    client.models.generate_content(model="broken-model", contents="x")
    print("broken-model: unexpectedly succeeded")
except errors.APIError as e:
    print(f"broken-model: vendor's own {e.code} passed through: {e.message}")

sys.exit(0 if outcomes.get("ok") == calls else 1)
